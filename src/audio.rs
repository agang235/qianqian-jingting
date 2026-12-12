//! Playback engine built on rodio. Handles local audio files, a playlist,
//! play/pause/stop, next/previous, seeking and volume.
//!
//! The sample chain is `decoder → equalizer → spectrum tap → speakers`, so the
//! visualiser reacts to exactly what is heard. Position comes from rodio's own
//! sink clock (`Sink::get_pos`), not a wall clock, so it never drifts and it
//! freezes correctly while paused.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};

use crate::eq::{EqConfig, EqShared, EqSource};
use crate::meta::{self, TrackMeta};

/// Shared mono tap of the samples going to the speakers, used to drive the
/// spectrum visualisation. The audio thread pushes, the UI thread snapshots.
#[derive(Clone)]
pub struct SpectrumTap {
    buf: Arc<Mutex<VecDeque<f32>>>,
}

impl SpectrumTap {
    fn new() -> Self {
        Self {
            buf: Arc::new(Mutex::new(VecDeque::with_capacity(4096))),
        }
    }

    fn push(&self, sample: f32) {
        if let Ok(mut b) = self.buf.lock() {
            if b.len() >= 4096 {
                b.pop_front();
            }
            b.push_back(sample);
        }
    }

    /// Latest up-to-`n` mono samples (oldest → newest).
    pub fn snapshot(&self, n: usize) -> Vec<f32> {
        let Ok(b) = self.buf.lock() else { return Vec::new() };
        let start = b.len().saturating_sub(n);
        b.iter().skip(start).copied().collect()
    }
}

/// Wraps a decoder so every played sample is also fed into a [`SpectrumTap`],
/// down-mixing to mono frames.
struct TapSource<S> {
    inner: S,
    tap: SpectrumTap,
    channels: u16,
    acc: f32,
    acc_n: u16,
}

impl<S> Iterator for TapSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let s = self.inner.next()?;
        self.acc += s;
        self.acc_n += 1;
        if self.acc_n >= self.channels.max(1) {
            self.tap.push(self.acc / self.channels.max(1) as f32);
            self.acc = 0.0;
            self.acc_n = 0;
        }
        Some(s)
    }
}

impl<S> Source for TapSource<S>
where
    S: Source<Item = f32>,
{
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.inner.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    fn try_seek(&mut self, to: Duration) -> Result<(), rodio::source::SeekError> {
        self.inner.try_seek(to)
    }
}

/// How the player advances when a track ends.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlayMode {
    /// Play through the list once, then stop.
    Sequential,
    /// Repeat the current track forever.
    LoopOne,
    /// Wrap around to the first track at the end of the list.
    LoopAll,
    /// Pick tracks at random.
    Shuffle,
}

impl PlayMode {
    pub const ALL: [PlayMode; 4] = [
        PlayMode::Sequential,
        PlayMode::LoopOne,
        PlayMode::LoopAll,
        PlayMode::Shuffle,
    ];

    /// Short label for the UI button.
    pub fn label(self) -> &'static str {
        match self {
            PlayMode::Sequential => "顺序",
            PlayMode::LoopOne => "单曲",
            PlayMode::LoopAll => "列表",
            PlayMode::Shuffle => "随机",
        }
    }

    /// Longer description, used as a tooltip.
    pub fn hint(self) -> &'static str {
        match self {
            PlayMode::Sequential => "顺序播放：播完最后一首停止",
            PlayMode::LoopOne => "单曲循环：重复当前这首",
            PlayMode::LoopAll => "列表循环：播完最后一首回到第一首",
            PlayMode::Shuffle => "随机播放：随机挑选下一首",
        }
    }

    /// The next mode in the cycle (the UI button steps through them).
    pub fn next(self) -> PlayMode {
        let i = PlayMode::ALL.iter().position(|m| *m == self).unwrap_or(0);
        PlayMode::ALL[(i + 1) % PlayMode::ALL.len()]
    }
}

pub struct AudioEngine {
    /// The mixer queue of the shared output device.
    ///
    /// The device itself lives on the audio thread (see [`device_handle`]),
    /// so it is opened exactly once per process.
    sink: Sink,
    playlist: Vec<PathBuf>,
    current: Option<usize>,
    volume: f32,
    paused: bool,
    /// Position captured at the moment of pausing.
    ///
    /// rodio applies a pause on its next 5 ms tick, so the sink clock keeps
    /// ticking for a few milliseconds after `pause()` returns. Freezing the
    /// value here keeps the displayed position perfectly still while paused.
    paused_at: Option<Duration>,
    /// Offset of the current track within the sink clock.
    ///
    /// After a seek the sink is fed with a freshly decoded source, so its own
    /// clock restarts at zero. The offset is added back when reporting the
    /// position.
    offset: Duration,
    /// True after an explicit stop — distinguishes "user stopped" from
    /// "the track ended", which look identical to the sink.
    stopped: bool,
    duration: Option<Duration>,
    /// Tags of the current track.
    current_meta: TrackMeta,
    /// Mono sample tap for the spectrum display.
    spectrum: SpectrumTap,
    /// Sample rate of the currently loaded track (for FFT bin mapping).
    sample_rate: u32,
    /// Shared equalizer settings (written by the UI, read by the audio thread).
    eq: Arc<EqShared>,
    /// How to advance when a track ends.
    mode: PlayMode,
    /// xorshift64* state for shuffle mode.
    rng: u64,
    /// Messages the engine wants to show the user (drained by the UI).
    notices: Vec<String>,
}

/// Extensions we attempt to open. rodio/symphonia decide what is actually supported.
pub const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "flac", "ogg", "oga", "m4a", "aac", "wma", "opus", "aiff", "aif", "webm",
];

/// Open the audio output device — once per process.
///
/// cpal keeps the WASAPI device enumerator in a process-wide `static`, while
/// COM itself is initialised per thread. Looking the device up on a thread
/// that later exits leaves the enumerator bound to a dead COM apartment, and
/// the *next* lookup from another thread then dies with an access violation
/// (`0xc0000005`) instead of returning an error.
///
/// The device is therefore opened on one long-lived thread that stays alive
/// for the rest of the process, and the resulting handle is cached. Two
/// things fall out of that: the sound card is opened exactly once no matter
/// how many engines are created, and the enumerator never outlives the
/// apartment it was created in.
fn device_handle() -> Result<OutputStreamHandle, String> {
    static HANDLE: OnceLock<Result<OutputStreamHandle, String>> = OnceLock::new();
    HANDLE
        .get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new()
                .name("audio-device".into())
                .spawn(move || {
                    // The stream has to outlive this scope — dropping it would
                    // close the sound card and kill the mixer, which leaves
                    // every sink waiting for a sound that never ends.
                    let stream = match OutputStream::try_default() {
                        Ok((stream, handle)) => {
                            let _ = tx.send(Ok(handle));
                            Some(stream)
                        }
                        Err(e) => {
                            let _ = tx.send(Err(format!("no audio output device: {e}")));
                            None
                        }
                    };
                    let _stream = stream;
                    loop {
                        std::thread::sleep(Duration::from_secs(3600));
                    }
                });
            match spawned {
                Ok(_) => rx.recv().unwrap_or_else(|_| Err("音频设备探测线程意外退出".into())),
                Err(e) => Err(format!("无法启动音频设备线程: {e}")),
            }
        })
        .clone()
}

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| AUDIO_EXTS.iter().any(|e| s.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

impl AudioEngine {
    pub fn new() -> Result<Self, String> {
        let handle = device_handle()?;
        let sink = Sink::try_new(&handle).map_err(|e| format!("create sink: {e}"))?;
        Ok(Self {
            sink,
            playlist: Vec::new(),
            current: None,
            volume: 1.0,
            paused: false,
            paused_at: None,
            offset: Duration::ZERO,
            stopped: false,
            duration: None,
            current_meta: TrackMeta::default(),
            spectrum: SpectrumTap::new(),
            sample_rate: 44100,
            eq: Arc::new(EqShared::new(EqConfig::default())),
            mode: PlayMode::Sequential,
            rng: seed_rng(),
            notices: Vec::new(),
        })
    }

    /// Mono sample snapshot for the spectrum display.
    pub fn spectrum_samples(&self, n: usize) -> Vec<f32> {
        self.spectrum.snapshot(n)
    }

    /// Sample rate of the loaded track (44000/48000…), used for FFT labels.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn set_playlist(&mut self, files: Vec<PathBuf>) {
        self.playlist = files
            .into_iter()
            .filter(|p| p.is_file() && is_audio(p))
            .collect();
        if self.current.map(|i| i >= self.playlist.len()).unwrap_or(true) {
            self.current = if self.playlist.is_empty() { None } else { Some(0) };
            self.sink.clear();
            self.duration = None;
            self.current_meta = TrackMeta::default();
            self.stopped = true;
        }
    }

    #[allow(dead_code)] // used by the integration tests
    pub fn playlist(&self) -> &[PathBuf] {
        &self.playlist
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    /// Title of the current track (tag title, else the file name).
    #[allow(dead_code)] // used by the integration tests
    pub fn current_title(&self) -> String {
        match self.current.and_then(|i| self.playlist.get(i)) {
            Some(path) => self.current_meta.display_title(path),
            None => "(no track)".into(),
        }
    }

    /// "Artist — Title" of the current track.
    pub fn current_line(&self) -> String {
        match self.current.and_then(|i| self.playlist.get(i)) {
            Some(path) => self.current_meta.display_line(path),
            None => "(no track)".into(),
        }
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// True once the current track played to its end. A user-initiated stop is
    /// *not* a finished track, which is why the `stopped` flag exists.
    pub fn is_finished(&self) -> bool {
        !self.stopped && self.duration.is_some() && self.sink.empty()
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        self.sink.set_volume(self.volume);
    }

    /// Playback position, taken from rodio's own sink clock. It advances with
    /// the audio and freezes while paused — no wall-clock drift.
    pub fn position(&self) -> Duration {
        let base = if self.paused {
            self.paused_at.unwrap_or(Duration::ZERO)
        } else {
            self.sink.get_pos()
        };
        self.offset + base
    }

    /// The current play mode.
    pub fn mode(&self) -> PlayMode {
        self.mode
    }

    /// Switch the play mode.
    pub fn set_mode(&mut self, mode: PlayMode) {
        self.mode = mode;
    }

    /// Cycle to the next play mode.
    pub fn cycle_mode(&mut self) -> PlayMode {
        self.mode = self.mode.next();
        self.mode
    }

    /// Apply new equalizer settings (takes effect immediately, even while
    /// a track is playing).
    pub fn set_eq_config(&self, cfg: EqConfig) {
        self.eq.set(cfg);
    }

    /// The equalizer settings the engine is currently running.
    #[allow(dead_code)] // used by the integration tests
    pub fn eq_config(&self) -> EqConfig {
        self.eq.config()
    }

    /// Take the messages the engine wants to show the user.
    pub fn take_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notices)
    }

    fn notice(&mut self, msg: impl Into<String>) {
        self.notices.push(msg.into());
    }

    /// Start playing the track at `index` from the beginning.
    pub fn play_at(&mut self, index: usize) -> Result<(), String> {
        if index >= self.playlist.len() {
            self.sink.clear();
            self.current = None;
            self.duration = None;
            self.current_meta = TrackMeta::default();
            self.stopped = true;
            self.offset = Duration::ZERO;
            return Ok(());
        }
        let path = self.playlist[index].clone();
        let file = File::open(&path).map_err(|e| format!("打开 {} 失败: {e}", path.display()))?;
        let decoder = Decoder::new(BufReader::new(file))
            .map_err(|e| format!("解码 {} 失败: {e}", path.display()))?;
        self.sample_rate = decoder.sample_rate();
        let channels = decoder.channels();
        let converted = decoder.convert_samples::<f32>();
        let equalised = EqSource::new(converted, self.eq.clone());
        let tapped = TapSource {
            inner: equalised,
            tap: self.spectrum.clone(),
            channels,
            acc: 0.0,
            acc_n: 0,
        };
        // One pass over the file gives both the tags and the duration.
        let meta = meta::probe(&path);
        self.duration = meta.duration;
        self.current_meta = meta;
        self.sink.clear();
        self.sink.append(tapped);
        self.sink.play();
        self.current = Some(index);
        self.paused = false;
        self.paused_at = None;
        self.stopped = false;
        self.offset = Duration::ZERO;
        Ok(())
    }

    pub fn play(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        if self.sink.empty() {
            let idx = self.current.unwrap_or(0);
            if let Err(e) = self.play_at(idx) {
                self.notice(e);
            }
            return;
        }
        if self.paused {
            self.sink.play();
            self.paused = false;
            self.paused_at = None;
        }
    }

    pub fn pause(&mut self) {
        if !self.paused {
            self.paused = true;
            self.paused_at = Some(self.sink.get_pos());
            self.sink.pause();
        }
    }

    pub fn toggle(&mut self) {
        if self.paused || self.sink.empty() {
            self.play();
        } else {
            self.pause();
        }
    }

    pub fn stop(&mut self) {
        self.sink.clear();
        self.paused = false;
        self.paused_at = None;
        self.offset = Duration::ZERO;
        // Remember that the user stopped: the sink looks empty either way.
        self.stopped = true;
    }

    /// Seek to `target`.
    ///
    /// The decoder is reopened and positioned **on the calling thread**, then
    /// handed to the sink. rodio's own `Sink::try_seek` runs the seek on the
    /// audio thread instead, where a decoder that misbehaves can only panic —
    /// and a panic inside the audio callback takes the whole process with it.
    /// Seeking here keeps the failure local and reportable.
    pub fn seek(&mut self, target: Duration) -> Result<(), String> {
        let Some(index) = self.current else {
            return Ok(());
        };
        let Some(path) = self.playlist.get(index).cloned() else {
            return Ok(());
        };
        let max = self.duration.unwrap_or(Duration::MAX);
        let target = target.min(max);

        let file = File::open(&path).map_err(|e| format!("打开 {} 失败: {e}", path.display()))?;
        let mut decoder = Decoder::new(BufReader::new(file))
            .map_err(|e| format!("解码 {} 失败: {e}", path.display()))?;

        // A few decoders compute `required_ts - actual_ts` on unsigned
        // numbers; when the seek overshoots, that subtraction panics. Catch it
        // and turn it into an ordinary error instead of a dead process.
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decoder.try_seek(target)
        }))
        .unwrap_or_else(|_| {
            Err(rodio::source::SeekError::NotSupported {
                underlying_source: "decoder",
            })
        });

        if let Err(e) = outcome {
            let msg = match e {
                rodio::source::SeekError::NotSupported { .. } => "此格式不支持拖动定位".to_string(),
                rodio::source::SeekError::Other(m) => format!("定位失败: {m}"),
                _ => "定位失败".to_string(),
            };
            self.notice(msg.clone());
            return Err(msg);
        }

        let sample_rate = decoder.sample_rate();
        let channels = decoder.channels();
        let converted = decoder.convert_samples::<f32>();
        let equalised = EqSource::new(converted, self.eq.clone());
        let tapped = TapSource {
            inner: equalised,
            tap: self.spectrum.clone(),
            channels,
            acc: 0.0,
            acc_n: 0,
        };

        self.sample_rate = sample_rate;
        self.sink.clear();
        self.sink.append(tapped);
        if !self.paused {
            self.sink.play();
        }
        self.paused_at = None;
        self.stopped = false;
        self.offset = target;
        Ok(())
    }

    /// Jump forward/backward by `delta_secs` (negative = backwards).
    pub fn nudge(&mut self, delta_secs: f32) -> Result<(), String> {
        let delta = Duration::from_secs_f64(delta_secs.abs() as f64);
        let target = if delta_secs < 0.0 {
            self.position().saturating_sub(delta)
        } else {
            self.position() + delta
        };
        self.seek(target)
    }

    /// Advance to the next track (user action — always moves on, even in
    /// single-track loop mode).
    pub fn next(&mut self) -> Result<(), String> {
        if self.playlist.is_empty() {
            return Ok(());
        }
        let idx = match self.current {
            Some(i) => (i + 1) % self.playlist.len(),
            None => 0,
        };
        self.play_at(idx)
    }

    /// Jump to the previous track.
    pub fn prev(&mut self) -> Result<(), String> {
        if self.playlist.is_empty() {
            return Ok(());
        }
        let idx = match self.current {
            Some(0) => self.playlist.len() - 1,
            Some(i) => i - 1,
            None => 0,
        };
        self.play_at(idx)
    }

    /// Called when the current track reached its end. Honours the play mode.
    pub fn on_track_finished(&mut self) -> Result<(), String> {
        if self.playlist.is_empty() {
            return Ok(());
        }
        let Some(cur) = self.current else { return Ok(()) };
        match self.mode {
            PlayMode::LoopOne => self.play_at(cur),
            PlayMode::Sequential => {
                if cur + 1 >= self.playlist.len() {
                    self.stop();
                    Ok(())
                } else {
                    self.play_at(cur + 1)
                }
            }
            PlayMode::LoopAll => self.play_at((cur + 1) % self.playlist.len()),
            PlayMode::Shuffle => {
                let idx = self.random_other_than(cur);
                self.play_at(idx)
            }
        }
    }

    /// Pick a random index that is not `current` (unless the list has one
    /// track only).
    fn random_other_than(&mut self, current: usize) -> usize {
        let len = self.playlist.len();
        if len <= 1 {
            return current;
        }
        for _ in 0..16 {
            let r = (self.next_random() % len as u64) as usize;
            if r != current {
                return r;
            }
        }
        (current + 1) % len
    }

    fn next_random(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Seed the shuffle generator from the wall clock.
fn seed_rng() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    nanos | 1
}

/// Recursively collect audio files from a list of files and/or directories.
pub fn collect_audio(inputs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for input in inputs {
        if input.is_file() && is_audio(input) {
            out.push(input.clone());
        } else if input.is_dir() {
            for entry in walkdir::WalkDir::new(input).into_iter().flatten() {
                if entry.file_type().is_file() && is_audio(entry.path()) {
                    out.push(entry.path().to_path_buf());
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}
