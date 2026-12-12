//! Playback engine built on rodio. Handles local audio files, a playlist,
//! play/pause/stop, next/previous, seeking and volume. Duration is probed
//! offline with symphonia so the progress bar has a known length.

use std::collections::VecDeque;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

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
}

pub struct AudioEngine {
    /// Kept alive for the lifetime of the stream.
    _stream: OutputStream,
    sink: Sink,
    playlist: Vec<PathBuf>,
    current: Option<usize>,
    volume: f32,
    /// Wall-clock anchor for the current track's playback position.
    position_base: Duration,
    position_anchor: Option<std::time::Instant>,
    paused: bool,
    duration: Option<Duration>,
    /// Mono sample tap for the spectrum display.
    spectrum: SpectrumTap,
    /// Sample rate of the currently loaded track (for FFT bin mapping).
    sample_rate: u32,
}

/// Extensions we attempt to open. rodio/symphonia decide what is actually supported.
pub const AUDIO_EXTS: &[&str] = &["mp3", "wav", "flac", "ogg", "oga", "m4a", "aac", "wma", "opus"];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|s| AUDIO_EXTS.iter().any(|e| s.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

impl AudioEngine {
    pub fn new() -> Result<Self, String> {
        let (stream, handle) = OutputStream::try_default()
            .map_err(|e| format!("no audio output device: {e}"))?;
        let sink = Sink::try_new(&handle).map_err(|e| format!("create sink: {e}"))?;
        Ok(Self {
            _stream: stream,
            sink,
            playlist: Vec::new(),
            current: None,
            volume: 1.0,
            position_base: Duration::ZERO,
            position_anchor: None,
            paused: false,
            duration: None,
            spectrum: SpectrumTap::new(),
            sample_rate: 44100,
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
        }
    }

    pub fn playlist(&self) -> &[PathBuf] {
        &self.playlist
    }

    pub fn current_index(&self) -> Option<usize> {
        self.current
    }

    pub fn current_title(&self) -> String {
        self.current
            .and_then(|i| self.playlist.get(i))
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "(no track)".into())
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn is_finished(&self) -> bool {
        self.sink.empty() && self.duration.is_some()
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
        self.sink.set_volume(self.volume);
    }

    /// Current playback position, derived from wall clock so it is cheap to poll.
    pub fn position(&self) -> Duration {
        if self.paused || self.position_anchor.is_none() {
            self.position_base
        } else {
            self.position_base + self.position_anchor.unwrap().elapsed()
        }
    }

    /// Start playing the track at `index` from the beginning.
    pub fn play_at(&mut self, index: usize) -> Result<(), String> {
        if index >= self.playlist.len() {
            self.sink.clear();
            self.current = None;
            self.duration = None;
            return Ok(());
        }
        let path = self.playlist[index].clone();
        let file = File::open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
        let decoder = Decoder::new(BufReader::new(file))
            .map_err(|e| format!("decode {}: {e}", path.display()))?;
        self.sample_rate = decoder.sample_rate();
        let channels = decoder.channels();
        let tapped = TapSource {
            inner: decoder.convert_samples::<f32>(),
            tap: self.spectrum.clone(),
            channels,
            acc: 0.0,
            acc_n: 0,
        };
        self.duration = probe_duration(&path);
        self.sink.clear();
        self.sink.append(tapped);
        self.sink.play();
        self.current = Some(index);
        self.position_base = Duration::ZERO;
        self.position_anchor = Some(std::time::Instant::now());
        self.paused = false;
        Ok(())
    }

    pub fn play(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        if self.sink.empty() {
            let idx = self.current.unwrap_or(0);
            let _ = self.play_at(idx);
            return;
        }
        if self.paused {
            self.sink.play();
            self.paused = false;
            // Resume the wall-clock anchor.
            self.position_anchor = Some(std::time::Instant::now());
        }
    }

    pub fn pause(&mut self) {
        if !self.paused && self.position_anchor.is_some() {
            self.position_base = self.position();
            self.position_anchor = None;
            self.paused = true;
            self.sink.pause();
        }
    }

    pub fn toggle(&mut self) {
        if self.paused || self.sink.empty() { self.play(); } else { self.pause(); }
    }

    pub fn stop(&mut self) {
        self.sink.clear();
        self.position_base = Duration::ZERO;
        self.position_anchor = None;
        self.paused = false;
    }

    /// Seek by rebuilding the decoder and jumping ahead. Accurate enough for a
    /// UI scrubber. Formats that do not support seeking fall back to full start.
    pub fn seek(&mut self, target: Duration) -> Result<(), String> {
        let Some(idx) = self.current else { return Ok(()); };
        let path = self.playlist[idx].clone();
        let file = File::open(&path).map_err(|e| format!("open: {e}"))?;
        let mut decoder = Decoder::new(BufReader::new(file)).map_err(|e| format!("decode: {e}"))?;
        let mut applied = Duration::ZERO;
        if target > Duration::ZERO {
            match decoder.try_seek(target) {
                Ok(()) => applied = target,
                Err(_) => self.status_note("此格式不支持拖动定位"),
            }
        }
        self.sink.clear();
        let sr = decoder.sample_rate();
        let channels = decoder.channels();
        self.sample_rate = sr;
        let tapped = TapSource {
            inner: decoder.convert_samples::<f32>(),
            tap: self.spectrum.clone(),
            channels,
            acc: 0.0,
            acc_n: 0,
        };
        self.sink.append(tapped);
        self.sink.play();
        self.position_base = applied;
        self.position_anchor = Some(std::time::Instant::now());
        self.paused = false;
        Ok(())
    }

    fn status_note(&self, _s: &str) {
        // Engine has no UI channel; seeking failures are non-fatal and reported
        // through the returned playback state. Kept as a hook for future logging.
    }

    pub fn next(&mut self) -> Result<(), String> {
        if self.playlist.is_empty() { return Ok(()); }
        let idx = match self.current {
            Some(i) => (i + 1) % self.playlist.len(),
            None => 0,
        };
        self.play_at(idx)
    }

    pub fn prev(&mut self) -> Result<(), String> {
        if self.playlist.is_empty() { return Ok(()); }
        let idx = match self.current {
            Some(0) => self.playlist.len() - 1,
            Some(i) => i - 1,
            None => 0,
        };
        self.play_at(idx)
    }
}

/// Read container metadata for the track duration without decoding audio.
fn probe_duration(path: &Path) -> Option<Duration> {
    let file = File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|s| s.to_str()) {
        hint.with_extension(ext);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .ok()?;
    let format = probed.format;
    let track = format.default_track()?;
    let time_base = track.codec_params.time_base?;
    let n_frames = track.codec_params.n_frames?;
    let ts = time_base.calc_time(n_frames);
    Some(Duration::from_secs_f64(ts.seconds as f64 + ts.frac))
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
    out
}

// Silence an unused-import lint if OutputStreamHandle is not directly named.
#[allow(dead_code)]
fn _handle_type(_h: &OutputStreamHandle) {}
