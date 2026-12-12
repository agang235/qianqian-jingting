//! Integration tests for the audio engine and playlist collection.
//! These require an audio output device (present on this host).

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

// The engine lives in the binary crate; include it as a module for testing.
#[path = "../src/audio.rs"]
mod audio;

use audio::{collect_audio, is_audio, AudioEngine};

fn sample_files() -> Vec<PathBuf> {
    let base = PathBuf::from(r"C:\Users\Administrator\WorkBuddy\2026-12-07-05-18-30\.workbuddy");
    vec![
        base.join("narration_s1.mp3"),
        base.join("narration_s2.mp3"),
        base.join("narration_s3.mp3"),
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
    let dir = PathBuf::from(r"C:\Users\Administrator\WorkBuddy\2026-12-07-05-18-30\.workbuddy");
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
    assert!(engine.current_title().to_lowercase().contains("narration"));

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
