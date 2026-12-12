//! Integration tests for the audio engine and playlist collection.
//!
//! The tests are self-contained: they synthesise small WAV files into a
//! temporary directory at run time. No checked-in audio assets and no
//! host-specific paths are required, so the suite passes on any machine.
//! The playback test additionally needs an audio output device — without one
//! it reports the reason and skips instead of failing.

use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

// The engine lives in the binary crate; include it as a module for testing.
#[path = "../src/audio.rs"]
mod audio;

use audio::{collect_audio, is_audio, AudioEngine};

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
fn sample_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("tta-player-test-samples");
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
    let mut engine = match AudioEngine::new() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("audio device unavailable, skipping: {e}");
            return;
        }
    };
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

    // Seek is non-fatal.
    let _ = engine.seek(Duration::from_secs(1));
    engine.stop();
}
