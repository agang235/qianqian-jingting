//! tta-player — a minimal TTPlayer-style music player with .skn skin support.
//!
//! Usage:
//!   tta-player [AUDIO_FILE_OR_DIR ...] [--skin PATH.skn]
//!   tta-player --install      # show the "install to this PC" card
//!   tta-player --uninstall    # remove shortcuts + "Apps & features" entry
//!
//! Left/top coordinates come from the reverse-engineered Skin.xml and are
//! drawn at the scale of the player background bitmap.
//!
//! Layout of the crate:
//!   * [`app`]   — application state and the actions that change it
//!   * [`audio`] — the rodio playback engine
//!   * [`eq`]    — the 10-band equalizer DSP
//!   * [`install`] — the per-user install / uninstall flow
//!   * [`meta`]  — track tags and duration
//!   * [`ui`]    — everything that draws
//!   * [`dock`], [`lyric`], [`skin`] — window docking, LRC lyrics, .skn skins

// Hide the console window in release builds (GUI subsystem); keep it in debug
// builds so eprintln! logging stays visible during development.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod dock;
mod eq;
#[cfg(target_os = "windows")]
mod install;
mod lyric;
mod meta;
mod skin;
#[cfg(target_os = "windows")]
mod tray;
mod ui;

#[cfg(target_os = "windows")]
mod win32;

use std::path::PathBuf;

use eframe::egui;

use app::PlayerApp;


fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();

    // Uninstall runs before anything else: it needs no window, and it must
    // not fight the single-instance lock of a player that is still open.
    #[cfg(target_os = "windows")]
    if args.iter().any(|a| a == "--uninstall") {
        install::uninstall_flow();
        return Ok(());
    }

    // Silent variants, for scripted deployment (no dialogs, exit code says it).
    #[cfg(target_os = "windows")]
    if args.iter().any(|a| a == "--install-quiet") {
        return match install::install(true, true, true, |_| {}) {
            Ok(()) => {
                eprintln!("installed to {}", install::install_dir().unwrap_or_default().display());
                Ok(())
            }
            Err(e) => {
                eprintln!("install failed: {e}");
                std::process::exit(1);
            }
        };
    }
    #[cfg(target_os = "windows")]
    if args.iter().any(|a| a == "--uninstall-quiet") {
        return match install::uninstall() {
            Ok(()) => Ok(()),
            Err(e) => {
                eprintln!("uninstall failed: {e}");
                std::process::exit(1);
            }
        };
    }

    let mut skin_path: Option<PathBuf> = None;
    let mut audio_inputs: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--skin" && i + 1 < args.len() {
            skin_path = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else if args[i].starts_with("--") {
            // `--install` is read straight from `args` by the install module;
            // skip it (and any other switch) rather than treating it as a path.
            i += 1;
        } else {
            audio_inputs.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

    // One player per session: a second launch just brings the running window
    // forward. Without this, every start opened another full set of four
    // windows — and the copies fought over the same layout file on exit.
    #[cfg(target_os = "windows")]
    let _instance = match win32::claim_single_instance() {
        Some(guard) => guard,
        None => return Ok(()),
    };

    // Notification-area icon: "最小化到托盘" needs somewhere to come back from.
    #[cfg(target_os = "windows")]
    tray::spawn();

    let options = eframe::NativeOptions {
        // The root viewport is only an invisible host that keeps the app alive.
        // The four real panels are independent immediate viewports below.
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1.0, 1.0])
            .with_position([-100.0, -100.0])
            .with_title("TT Player — Rust (host)")
            .with_transparent(true)
            .with_decorations(false)
            .with_visible(false),
        ..Default::default()
    };
    eframe::run_native(
        "TT Player — Rust",
        options,
        Box::new(move |cc| {
            Ok(Box::new(PlayerApp::new(cc, audio_inputs, skin_path)))
        }),
    )
}
