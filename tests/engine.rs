//! Integration tests for the audio engine and playlist collection.
//!
//! The tests are self-contained: they synthesise small WAV files into a
//! temporary directory at run time. No checked-in audio assets and no
//! host-specific paths are required, so the suite passes on any machine.
//! The playback test additionally needs an audio output device — without one
//! it reports the reason and skips instead of failing.

// The engine modules are shared with the binary crate; the integration tests
// only exercise part of their API, so unused methods are expected here.
#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

// The engine lives in the binary crate; include it as a module for testing.
#[path = "../src/eq.rs"]
mod eq;
#[path = "../src/meta.rs"]
mod meta;

#[path = "../src/audio.rs"]
mod audio;

use audio::{collect_audio, is_audio, AudioEngine, PlayMode};

/// Write a one-second 16-bit mono PCM WAV file holding a soft sine wave.
fn write_wav(path: &Path, freq: f32) {
    const SAMPLE_RATE: u32 = 44_100;
    let samples: Vec<i16> = (0..SAMPLE_RATE)
        .map(|i| {
            let t = i as f32 / SAMPLE_RATE as f32;
            (10_000.0 * (2.0 * std::f32::consts::PI * freq * t).sin()) as i16
        })
        .collect();

    let data_len = (samples.len() * 2) as u32;
    let mut buf: Vec<u8> = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_len).to_le_bytes());
    buf.extend_from_slice(b"WAVEfmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    buf.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for s in &samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    fs::write(path, buf).expect("write wav sample");
}

/// A scratch directory holding the generated sample tracks.
///
/// Every call gets its own directory: the tests run in parallel, and sharing
/// one would let a test overwrite the samples another test is still reading.
fn sample_dir() -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("tta-player-test-samples-{n}"));
    fs::create_dir_all(&dir).expect("create temp sample dir");
    write_wav(&dir.join("sample1.wav"), 440.0);
    write_wav(&dir.join("sample2.wav"), 660.0);
    write_wav(&dir.join("sample3.wav"), 880.0);
    dir
}

fn sample_files() -> Vec<PathBuf> {
    let dir = sample_dir();
    vec![
        dir.join("sample1.wav"),
        dir.join("sample2.wav"),
        dir.join("sample3.wav"),
    ]
}

#[test]
fn extension_filter_recognizes_audio() {
    assert!(is_audio(&PathBuf::from("a.mp3")));
    assert!(is_audio(&PathBuf::from("a.MP3")));
    assert!(is_audio(&PathBuf::from("a.flac")));
    assert!(!is_audio(&PathBuf::from("a.txt")));
    assert!(!is_audio(&PathBuf::from("a.skn")));
}

#[test]
fn collect_audio_from_directory() {
    let dir = sample_dir();
    let files = collect_audio(&[dir]);
    assert!(!files.is_empty(), "expected to find audio files");
    assert!(files.iter().all(|p| p.is_file() && is_audio(p)));
    assert!(files.windows(2).all(|w| w[0] <= w[1]), "playlist should be sorted");
}

#[test]
fn engine_loads_playlist_and_probes_duration() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    let files: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.is_file()).collect();
    assert!(!files.is_empty(), "no sample audio files present");
    engine.set_playlist(files.clone());

    assert_eq!(engine.playlist().len(), files.len());
    assert_eq!(engine.current_index(), Some(0));
    assert!(engine.current_title().to_lowercase().contains("sample1"));

    engine.play_at(0).expect("play_at(0) should succeed");
    assert!(engine.duration().is_some(), "duration should be probed");
    assert!(engine.duration().unwrap() > Duration::from_millis(500));

    // Let it actually play for a moment and confirm the position advances.
    thread::sleep(Duration::from_millis(400));
    let pos = engine.position();
    assert!(pos > Duration::from_millis(100), "position should advance while playing: {pos:?}");

    // Pause freezes the position.
    engine.pause();
    assert!(engine.is_paused());
    let paused_at = engine.position();
    thread::sleep(Duration::from_millis(200));
    let still = engine.position();
    assert_eq!(paused_at, still, "position must not advance while paused");

    // Resume and switch tracks.
    engine.play();
    assert!(!engine.is_paused());
    engine.next().expect("next should succeed");
    assert_eq!(engine.current_index(), Some(1));
    engine.prev().expect("prev should succeed");
    assert_eq!(engine.current_index(), Some(0));

    // Volume clamps.
    engine.set_volume(2.0);
    assert_eq!(engine.volume(), 1.0);
    engine.set_volume(-1.0);
    assert_eq!(engine.volume(), 0.0);

    // Seek moves the play head and keeps the position in sync with it.
    engine.seek(Duration::from_millis(500)).expect("seek should succeed");
    let after_seek = engine.position();
    assert!(
        after_seek >= Duration::from_millis(450) && after_seek < Duration::from_millis(900),
        "position after seek is wrong: {after_seek:?}"
    );

    // Seeking past the end of the track clamps to its duration.
    engine.seek(Duration::from_secs(60)).expect("seek should succeed");
    assert!(
        engine.position() <= engine.duration().unwrap(),
        "seek must not pass the end of the track"
    );

    engine.stop();
}

// ---------------------------------------------------------------- play modes

/// Serialises every test that touches the audio device.
///
/// Opening an output stream is not free, and a machine may only have one
/// usable audio endpoint — CI runners usually expose a virtual one. Creating
/// a dozen streams at once is a good way to make the Windows audio stack
/// unhappy, so the tests take turns: the lock guarantees that at most one
/// engine (and therefore one output stream) exists at any moment. It also
/// keeps the stream on the thread that created it, which cpal requires.
fn audio_slot() -> MutexGuard<'static, ()> {
    static SLOT: Mutex<()> = Mutex::new(());
    SLOT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Create an engine, or report why the test has to be skipped.
fn new_engine() -> Option<AudioEngine> {
    match AudioEngine::new() {
        Ok(engine) => Some(engine),
        Err(e) => {
            eprintln!("audio device unavailable, skipping: {e}");
            None
        }
    }
}

#[test]
fn play_mode_cycles_through_all_modes() {
    let mut mode = PlayMode::Sequential;
    let mut seen = vec![mode];
    for _ in 0..3 {
        mode = mode.next();
        seen.push(mode);
    }
    assert_eq!(
        seen,
        vec![
            PlayMode::Sequential,
            PlayMode::LoopOne,
            PlayMode::LoopAll,
            PlayMode::Shuffle,
        ]
    );
    // The cycle wraps around.
    assert_eq!(mode.next(), PlayMode::Sequential);
}

#[test]
fn engine_reports_the_play_mode() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    assert_eq!(engine.mode(), PlayMode::Sequential);
    engine.set_mode(PlayMode::Shuffle);
    assert_eq!(engine.mode(), PlayMode::Shuffle);
    assert_eq!(engine.cycle_mode(), PlayMode::Sequential);
}

#[test]
fn sequential_mode_stops_after_the_last_track() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    let files: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.is_file()).collect();
    let last = files.len() - 1;
    engine.set_playlist(files);
    engine.play_at(last).expect("play_at should succeed");
    engine.set_mode(PlayMode::Sequential);

    engine.on_track_finished().expect("advance should succeed");
    // Still on the last track, but playback stopped — the list does not wrap.
    assert_eq!(engine.current_index(), Some(last));
    assert!(!engine.is_finished(), "a stopped player is not 'finished'");
}

#[test]
fn loop_all_mode_wraps_around() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    let files: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.is_file()).collect();
    let last = files.len() - 1;
    engine.set_playlist(files);
    engine.play_at(last).expect("play_at should succeed");
    engine.set_mode(PlayMode::LoopAll);

    engine.on_track_finished().expect("advance should succeed");
    assert_eq!(engine.current_index(), Some(0));
}

#[test]
fn loop_one_mode_repeats_the_same_track() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    let files: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.is_file()).collect();
    engine.set_playlist(files);
    engine.play_at(1).expect("play_at should succeed");
    engine.set_mode(PlayMode::LoopOne);

    engine.on_track_finished().expect("advance should succeed");
    assert_eq!(engine.current_index(), Some(1));
}

#[test]
fn shuffle_mode_picks_another_track() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    let files: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.is_file()).collect();
    if files.len() < 2 {
        return;
    }
    engine.set_playlist(files);
    engine.play_at(0).expect("play_at should succeed");
    engine.set_mode(PlayMode::Shuffle);

    for _ in 0..8 {
        let before = engine.current_index();
        engine.on_track_finished().expect("advance should succeed");
        assert_ne!(
            engine.current_index(),
            before,
            "shuffle must not repeat the current track"
        );
    }
}

#[test]
fn a_stopped_track_is_not_a_finished_one() {
    let _slot = audio_slot();
    let Some(mut engine) = new_engine() else { return };
    let files: Vec<PathBuf> = sample_files().into_iter().filter(|p| p.is_file()).collect();
    engine.set_playlist(files);
    engine.play_at(0).expect("play_at should succeed");
    engine.stop();
    assert!(!engine.is_finished(), "stop() must not look like the end");
}

// ------------------------------------------------------------ equalizer wiring

#[test]
fn engine_passes_the_equalizer_settings_through() {
    let _slot = audio_slot();
    let Some(engine) = new_engine() else { return };
    let cfg = eq::EqConfig {
        enabled: true,
        bands: [3.0; eq::EQ_BANDS],
        preamp: -2.0,
    };
    engine.set_eq_config(cfg);
    let got = engine.eq_config();
    assert!(got.enabled);
    assert_eq!(got.bands[0], 3.0);
    assert_eq!(got.preamp, -2.0);
}

#[test]
fn engine_clamps_out_of_range_equalizer_gains() {
    let _slot = audio_slot();
    let Some(engine) = new_engine() else { return };
    engine.set_eq_config(eq::EqConfig {
        enabled: true,
        bands: [40.0; eq::EQ_BANDS],
        preamp: -30.0,
    });
    let got = engine.eq_config();
    assert_eq!(got.bands[0], eq::EQ_MAX_DB);
    assert_eq!(got.preamp, -eq::EQ_MAX_DB);
}

// ------------------------------------------------------------------ metadata

#[test]
fn metadata_probe_reads_the_duration_of_a_wav() {
    let files = sample_files();
    let path = &files[0];
    let m = meta::probe(path);
    assert!(
        m.duration.is_some(),
        "the WAV duration should be readable"
    );
    let d = m.duration.unwrap();
    assert!(
        d > Duration::from_millis(800) && d < Duration::from_millis(1200),
        "unexpected duration: {d:?}"
    );
    // A plain WAV carries no tags, so the title falls back to the file name.
    assert!(m.title.is_none());
    assert_eq!(m.display_title(path), "sample1");
}

#[test]
fn background_scanner_fills_the_cache() {
    let mut loader = meta::MetaLoader::new();
    let files = sample_files();
    loader.request(&files);
    // The scan runs on a worker thread — give it a moment.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        loader.poll();
        if loader.get(&files[0]).is_some() {
            break;
        }
        if std::time::Instant::now() > deadline {
            panic!("the background scanner did not finish in time");
        }
        thread::sleep(Duration::from_millis(20));
    }
    let m = loader.get(&files[0]).expect("metadata should be cached");
    assert!(m.duration.is_some());
    assert!(!loader.is_pending(&files[0]));
}
