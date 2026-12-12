//! Regression test for the audio device lookup.
//!
//! cpal keeps the WASAPI device enumerator in a process-wide `static`, while
//! COM is initialised per thread. Looking the device up on a thread that
//! later exits leaves the enumerator bound to a dead COM apartment — the next
//! lookup from another thread then dies with an access violation
//! (`0xc0000005`) instead of returning an error. On a machine without an
//! audio device (a CI runner, for instance) that killed the whole test
//! binary.
//!
//! The player therefore opens the device exactly once, on a thread that
//! stays alive for the rest of the process. This test makes sure that
//! creating engines from several threads keeps working.

#![allow(dead_code)]

#[path = "../src/eq.rs"]
mod eq;
#[path = "../src/meta.rs"]
mod meta;
#[path = "../src/audio.rs"]
mod audio;

use audio::AudioEngine;

/// Opening the device from a handful of threads must not take the process
/// down — neither with nor without a sound card.
#[test]
fn opening_the_device_from_several_threads_is_safe() {
    let mut handles = Vec::new();
    for _ in 0..4 {
        handles.push(std::thread::spawn(|| {
            // The result does not matter: a machine without an audio device
            // simply reports the error. What matters is that asking twice
            // does not crash the process.
            let _ = AudioEngine::new();
        }));
    }
    for h in handles {
        h.join().expect("the engine thread must not panic");
    }
}

/// A second engine must still work after the first one was dropped.
#[test]
fn a_second_engine_can_be_created_after_the_first_was_dropped() {
    {
        let _engine = AudioEngine::new();
    }
    let _engine = AudioEngine::new();
}
