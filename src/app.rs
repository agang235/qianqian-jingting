//! Application state and the actions that change it.
//!
//! The UI itself lives in [`crate::ui`]; this module owns the data and the
//! business rules (loading skins and lyrics, persisting the layout, adding
//! files to the playlist).

use std::collections::HashMap;
use std::sync::Arc;
use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use egui::viewport::{ViewportCommand, ViewportId};
use egui::{Rect, TextureHandle, Vec2};

use crate::audio::{collect_audio, AudioEngine, PlayMode};
use crate::dock::{self, DockManager};
use crate::eq::EqConfig;
use crate::lyric::{self, Lyric};
use crate::meta::MetaLoader;
use crate::skin;
use crate::skin::Skin;
use crate::ui::install_chinese_font;
use crate::ui::rowclick;
use crate::ui::spectrum::{SpecParticle, SpectrumStyle};
use crate::ui::theme::SPECTRUM_BARS;

#[cfg(target_os = "windows")]
use crate::install;
#[cfg(target_os = "windows")]
use crate::win32;


/// What closing the main window (`×`, taskbar "关闭窗口", `Alt+F4`) should do.
///
/// `Ask` shows the QQ-style prompt — minimize to the taskbar or quit for real —
/// and is what a fresh install starts with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CloseAction {
    Ask,
    Minimize,
    Exit,
}

impl CloseAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ask => "询问",
            Self::Minimize => "最小化",
            Self::Exit => "退出",
        }
    }

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        [Self::Ask, Self::Minimize, Self::Exit]
            .into_iter()
            .find(|a| a.label() == label)
    }
}


/// What the first-run "安装千千静听" card ended up doing. Persisted in the
/// layout file so the question is asked exactly once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum InstallChoice {
    /// Never answered: ask again next launch.
    Ask,
    /// "直接使用便携版" — do not bring the card up again.
    Portable,
    /// The program was installed by us.
    Installed,
}

impl InstallChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Ask => "询问",
            Self::Portable => "便携",
            Self::Installed => "已安装",
        }
    }

    pub(crate) fn from_label(label: &str) -> Option<Self> {
        [Self::Ask, Self::Portable, Self::Installed]
            .into_iter()
            .find(|c| c.label() == label)
    }
}


/// Stage the install card is in.
pub(crate) enum InstallPhase {
    /// Waiting for the user's answer.
    Ask,
    /// Copying files / writing shortcuts on a background thread.
    Busy,
    Done,
    Failed(String),
}


pub struct LoadedSkin {
    pub(crate) skin: Skin,
    pub(crate) background: Option<TextureHandle>,
    /// Control tag -> list of (rect, texture) so repeated tags (play/pause) both render.
    pub(crate) controls: Vec<(String, Rect, Option<TextureHandle>)>,
    pub(crate) bg_size: Vec2,
    pub(crate) scale: f32,
}


pub struct PlayerApp {
    pub(crate) engine: Option<AudioEngine>,
    pub(crate) engine_error: String,
    pub(crate) playlist: Vec<PathBuf>,
    pub(crate) status: String,
    pub(crate) loaded: Option<LoadedSkin>,
    pub(crate) skin_error: String,
    /// egui texture cache for ad-hoc images (playlist icons etc.).
    pub(crate) _tex_cache: HashMap<String, TextureHandle>,
    pub(crate) show_playlist: bool,
    pub(crate) show_lyric: bool,
    pub(crate) show_equalizer: bool,
    /// Lyrics for the current track (auto-loaded sidecar or manual file).
    pub(crate) lyric: Option<Lyric>,
    pub(crate) lyric_status: String,
    pub(crate) volume: f32,
    pub(crate) last_current: Option<usize>,
    /// Movable/snapable panel positions.
    pub(crate) dock: DockManager,
    /// Simple equalizer state. Mirrors what the audio engine is running.
    pub(crate) eq_enabled: bool,
    pub(crate) eq_bands: [f32; 10],
    pub(crate) eq_preamp: f32,
    /// Background scanner for the tags/duration of every playlist track.
    pub(crate) meta: MetaLoader,
    /// The playlist row the user picked with a single click. It is only
    /// highlighted — playback follows the *double* click, like the original
    /// 千千静听. Stored as a path so sorting, moving or removing rows does
    /// not move the selection onto a different track.
    pub(crate) playlist_sel: Option<PathBuf>,
    /// Remembers the last click in the playlist so the next one can be
    /// recognised as a double click (see [`crate::ui::rowclick`]).
    pub(crate) playlist_click: rowclick::ClickMemory,
    /// When the current status message expires.
    pub(crate) status_until: Option<std::time::Instant>,
    /// Draw the loaded .skn skin instead of the hand-painted window.
    pub(crate) skin_mode: bool,
    /// Programmatic viewport moves queued by dock buttons / frame sync.
    pub(crate) pending_cmds: Vec<(ViewportId, egui::Pos2)>,
    /// TTPlayer round logo shown at the left of the main window title bar.
    pub(crate) logo: Option<TextureHandle>,
    /// Playlist window "always on top" (pin) toggle.
    pub(crate) playlist_on_top: bool,
    /// True while the whole docked group is being dragged as one unit.
    pub(crate) group_drag: bool,
    /// Last global pointer position during a group drag (for per-frame delta).
    pub(crate) drag_prev_ptr: Option<egui::Pos2>,
    /// Cached (hwnd, width, height) per panel so a window's rounded region is
    /// only rebuilt when its handle or size changes.
    pub(crate) win_rgn_cache: [(isize, i32, i32); 4],
    /// Handle of eframe's invisible root window, once located. Used to keep it
    /// out of Alt+Tab / the taskbar.
    pub(crate) host_hwnd: isize,
    /// True while the child panels are hidden because the main window is
    /// minimized — they reappear when the main window is restored.
    pub(crate) panels_hidden_for_min: bool,
    /// Whether each panel's current OS window was already created with its
    /// position. eframe re-applies the viewport builder every frame, so a
    /// builder carrying `.with_position` would continuously reposition the
    /// window (visible 1-4px jitter on the panels).
    pub(crate) panel_created: [bool; 4],
    /// Last time the layout was persisted (periodic autosave).
    pub(crate) last_layout_save: std::time::Instant,
    /// Smoothed spectrum magnitudes for the visualizer (0..1 per bar).
    pub(crate) spec_smooth: [f32; SPECTRUM_BARS],
    /// Falling peak-hold caps for the `Peaks` style.
    pub(crate) spec_peaks: [f32; SPECTRUM_BARS],
    /// Rising embers for the `Particles` style.
    pub(crate) spec_particles: Vec<SpecParticle>,
    /// Cheap LCG state for per-frame pseudo-randomness (no rand crate).
    pub(crate) spec_seed: u32,
    /// Which spectrum drawing style is active.
    pub(crate) spec_style: SpectrumStyle,
    /// Window/taskbar icon (the TTPlayer round logo, 32×32 RGBA).
    pub(crate) icon: egui::IconData,
    /// Which panels already received an explicit `ViewportCommand::Icon`
    /// (the builder icon gets dropped when glutin re-creates the window).
    pub(crate) icon_sent: [bool; 4],
    /// hwnd that already got a 32×32 `ICON_BIG` (re-applied if it changes).
    pub(crate) icon_big_hwnd: [isize; 4],
    /// True while the whole panel group is already raised to the top of the
    /// Z-order (set when one of our windows gains the foreground, cleared as
    /// soon as another app owns it).
    pub(crate) group_in_front: bool,
    /// Remembered answer to "close or minimize?".
    pub(crate) close_action: CloseAction,
    /// Whether the close prompt is on screen right now.
    pub(crate) close_ask: bool,
    /// State of the prompt's "记住我的选择" tick box (not persisted: it is the
    /// answer for the *next* close, and only matters when it is ticked).
    pub(crate) close_ask_remember: bool,
    /// True while the player lives only in the notification area: every window
    /// is hidden and the tray icon is the only way back.
    pub(crate) in_tray: bool,
    /// Panel positions captured when the app went into the tray, so the group
    /// reappears exactly where it was instead of at the default stack.
    pub(crate) tray_layout: Option<([Option<egui::Pos2>; dock::N_PANELS], [bool; dock::N_PANELS])>,
    /// Remembered answer to the first-run "install this?" card.
    pub(crate) install_choice: InstallChoice,
    /// Whether the install card is on screen.
    pub(crate) install_ask: bool,
    /// "创建桌面快捷方式" / "添加到开始菜单" ticks.
    pub(crate) install_desktop: bool,
    pub(crate) install_startmenu: bool,
    /// "以后不再提示" tick (portable answer for the next launch).
    pub(crate) install_portable_tick: bool,
    /// Stage of the card and the step text the installer thread reports.
    pub(crate) install_phase: InstallPhase,
    pub(crate) install_step: &'static str,
}


impl PlayerApp {
    pub(crate) fn new(
        cc: &eframe::CreationContext<'_>,
        audio_inputs: Vec<PathBuf>,
        skin_path: Option<PathBuf>,
    ) -> Self {
        install_chinese_font(&cc.egui_ctx);
        // egui's default double-click window is 300 ms, which is tight when
        // the pointer has to travel across a list. A bit more slack makes
        // "double-click a row to play it" feel reliable.
        cc.egui_ctx.options_mut(|o| o.input_options.max_double_click_delay = 0.45);

        let (engine, engine_error) = match AudioEngine::new() {
            Ok(e) => (Some(e), String::new()),
            Err(e) => (None, e),
        };
        let playlist = collect_audio(&audio_inputs);
        // Files named on the command line are an explicit "play this now"
        // request; they win over the playlist restored from the last session.
        let play_from_cli = !playlist.is_empty();
        let mut volume = 1.0;
        if let Some(e) = engine.as_ref() {
            volume = e.volume();
        }

        let mut app = Self {
            engine,
            engine_error,
            playlist,
            status: String::new(),
            loaded: None,
            skin_error: String::new(),
            _tex_cache: HashMap::new(),
            show_playlist: true,
            show_lyric: true,
            show_equalizer: true,
            lyric: None,
            lyric_status: String::new(),
            volume,
            last_current: None,
            dock: DockManager::default(),
            eq_enabled: false,
            eq_bands: [0.0; 10],
            eq_preamp: 0.0,
            meta: MetaLoader::new(),
            playlist_sel: None,
            playlist_click: rowclick::ClickMemory::new(),
            status_until: None,
            skin_mode: false,
            pending_cmds: Vec::new(),
            logo: None,
            playlist_on_top: false,
            group_drag: false,
            drag_prev_ptr: None,
            win_rgn_cache: [(0, 0, 0); 4],
            host_hwnd: 0,
            panels_hidden_for_min: false,
            panel_created: [false; 4],
            last_layout_save: std::time::Instant::now(),
            spec_smooth: [0.0; SPECTRUM_BARS],
            spec_peaks: [0.0; SPECTRUM_BARS],
            spec_particles: Vec::new(),
            spec_seed: 0x1234_5678,
            spec_style: SpectrumStyle::Bars,
            icon: egui::IconData {
                rgba: vec![0u8; 4 * 4 * 4],
                width: 4,
                height: 4,
            },
            icon_sent: [false; 4],
            icon_big_hwnd: [0; 4],
            group_in_front: false,
            close_action: CloseAction::Ask,
            close_ask: false,
            close_ask_remember: false,
            in_tray: false,
            tray_layout: None,
            install_choice: InstallChoice::Ask,
            install_ask: false,
            install_desktop: true,
            install_startmenu: true,
            install_portable_tick: false,
            install_phase: InstallPhase::Ask,
            install_step: "",
        };
        // HD icon set: `logo.png` is the 256×256 master (title-bar texture),
        // `logo_32.png` the dedicated 32×32 render used for the window icon.
        let logo_img = image::load_from_memory(include_bytes!("../assets/logo.png"))
            .ok()
            .map(|im| im.to_rgba8());
        if let Some(im) = logo_img {
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [im.width() as usize, im.height() as usize],
                im.as_raw(),
            );
            app.logo = Some(cc.egui_ctx.load_texture(
                "ttp_logo",
                color,
                egui::TextureOptions::LINEAR,
            ));
        }
        // 32×32 window/taskbar icon — taken from the native 32×32 HD render
        // instead of downscaling the master, so it stays pixel-exact.
        let small = image::load_from_memory(include_bytes!("../assets/logo_32.png"))
            .ok()
            .map(|i| i.resize_exact(32, 32, image::imageops::FilterType::Lanczos3).to_rgba8());
        if let Some(s) = small {
            app.icon = egui::IconData {
                rgba: s.as_raw().clone(),
                width: 32,
                height: 32,
            };
        }
        // Initial layout: four panels stacked vertically, like TTPlayer.
        app.dock.set_pos(dock::MAIN, egui::pos2(40.0, 40.0));
        app.dock.set_pos(dock::PLAYLIST, egui::pos2(40.0, 300.0));
        app.dock.set_pos(dock::LYRIC, egui::pos2(40.0, 620.0));
        app.dock.set_pos(dock::EQUALIZER, egui::pos2(40.0, 800.0));
        app.set_playlist();
        // Restore the previous run's window layout (positions / docked state /
        // which panels are visible / volume) and its playlist when present.
        app.load_layout();
        // First launch outside the install folder: offer the real install.
        #[cfg(target_os = "windows")]
        if install::should_prompt(app.install_choice == InstallChoice::Portable) {
            app.install_ask = true;
            app.install_phase = InstallPhase::Ask;
        }
        app.last_current = app.engine.as_ref().and_then(|e| e.current_index());
        app.auto_load_lyric();
        // Auto-start the first track so the spectrum/position are live right
        // away (the CLI files are an explicit "play this" request). A playlist
        // restored from disk waits on its last track instead of starting by
        // itself every launch.
        if play_from_cli && !app.playlist.is_empty() {
            if let Some(e) = app.engine.as_mut() {
                let _ = e.play_at(0);
            }
        }

        if let Some(path) = skin_path {
            if let Err(e) = app.load_skin(&path, &cc.egui_ctx) {
                app.skin_error = e;
            }
        }
        app
    }


    /// Auto-load a sidecar .lrc next to the current track (TTPlayer behavior).
    pub(crate) fn auto_load_lyric(&mut self) {
        let path = self
            .engine
            .as_ref()
            .and_then(|e| e.current_index())
            .and_then(|i| self.playlist.get(i))
            .and_then(|p| lyric::find_sidecar(p));
        match path {
            Some(p) => match lyric::load(&p) {
                Ok(l) => {
                    self.lyric_status = format!(
                        "歌词: {} ({} 行)",
                        p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                        l.lines.len()
                    );
                    self.lyric = Some(l);
                }
                Err(e) => self.lyric_status = format!("歌词加载失败: {e}"),
            },
            None => {
                self.lyric = None;
                self.lyric_status = "未找到同名 .lrc 歌词".into();
            }
        }
    }


    pub(crate) fn pick_lyric(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("LRC lyric", &["lrc"])
            .pick_file()
        {
            match lyric::load(&path) {
                Ok(l) => {
                    self.lyric_status = format!("歌词: {} ({} 行)",
                        path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
                        l.lines.len());
                    self.lyric = Some(l);
                }
                Err(e) => self.lyric_status = format!("歌词加载失败: {e}"),
            }
        }
    }


    pub(crate) fn set_playlist(&mut self) {
        if let Some(e) = self.engine.as_mut() {
            e.set_playlist(self.playlist.clone());
        }
        // Read the tags/duration of the new tracks in the background.
        self.meta.request(&self.playlist);
    }

    /// Show a short-lived message in the main window.
    pub(crate) fn notify(&mut self, msg: impl Into<String>) {
        self.status = msg.into();
        self.status_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
    }

    /// The status message, if it has not expired yet.
    pub(crate) fn status_text(&self) -> Option<&str> {
        match self.status_until {
            Some(until) if std::time::Instant::now() < until => Some(&self.status),
            _ => None,
        }
    }

    /// Push the equalizer settings into the audio engine.
    ///
    /// The engine keeps them in a shared handle, so the change is audible
    /// immediately — even in the middle of a track.
    pub(crate) fn apply_eq(&mut self) {
        let cfg = EqConfig {
            enabled: self.eq_enabled,
            bands: self.eq_bands,
            preamp: self.eq_preamp,
        };
        if let Some(e) = self.engine.as_ref() {
            e.set_eq_config(cfg);
        }
    }

    /// Cycle through the play modes (sequential / one / all / shuffle).
    pub(crate) fn cycle_play_mode(&mut self) -> PlayMode {
        let mode = self.engine.as_mut().map(|e| e.cycle_mode());
        let mode = mode.unwrap_or(PlayMode::Sequential);
        self.notify(format!("播放模式: {}", mode.label()));
        mode
    }

    /// Remove one track from the playlist.
    pub(crate) fn remove_track(&mut self, index: usize) {
        if index >= self.playlist.len() {
            return;
        }
        let Some(path) = self.playlist.get(index).cloned() else {
            return;
        };
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.playlist.remove(index);
        self.set_playlist();
        // The selected row is gone — drop the selection with it.
        if self.playlist_sel.as_deref() == Some(path.as_path()) {
            self.playlist_sel = None;
        }
        self.notify(format!("已移除: {name}"));
    }

    /// Move a track up (delta = -1) or down (delta = +1).
    pub(crate) fn move_track(&mut self, index: usize, delta: isize) {
        let len = self.playlist.len() as isize;
        let target = index as isize + delta;
        if target < 0 || target >= len || index >= self.playlist.len() {
            return;
        }
        self.playlist.swap(index, target as usize);
        self.set_playlist();
    }

    /// Total duration of the playlist (only counts tracks already probed).
    pub(crate) fn playlist_duration(&self) -> Option<Duration> {
        let mut total = Duration::ZERO;
        let mut known = false;
        for p in &self.playlist {
            if let Some(m) = self.meta.get(p) {
                if let Some(d) = m.duration {
                    total += d;
                    known = true;
                }
            }
        }
        known.then_some(total)
    }



    pub(crate) fn load_skin(&mut self, path: &PathBuf, ctx: &egui::Context) -> Result<(), String> {
        let skin = skin::load(path)?;
        // Decode the player background.
        let bg_bytes = skin.player.image.as_deref().and_then(|n| skin.asset(n));
        let (background, bg_size) = match bg_bytes {
            Some(bytes) => match image::load_from_memory(bytes).map(|im| im.to_rgba8()) {
                Ok(im) => {
                    let size = Vec2::new(im.width() as f32, im.height() as f32);
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [im.width() as usize, im.height() as usize],
                        im.as_raw(),
                    );
                    let tex = ctx.load_texture(
                        format!("skin_bg_{}", skin.name),
                        color,
                        egui::TextureOptions::NEAREST,
                    );
                    (Some(tex), size)
                }
                Err(_e) => (None, Vec2::new(310.0, 180.0)),
            },
            None => (None, Vec2::new(310.0, 180.0)),
        };

        // Preload control images referenced by the player window.
        let mut controls = Vec::new();
        for c in &skin.player.controls {
            let asset_name = c.image.as_deref().or(c.thumb_image.as_deref());
            let tex = asset_name
                .and_then(|n| skin.asset(n))
                .and_then(|bytes| image::load_from_memory(bytes).ok())
                .map(|im| {
                    let im = im.to_rgba8();
                    let color = egui::ColorImage::from_rgba_unmultiplied(
                        [im.width() as usize, im.height() as usize],
                        im.as_raw(),
                    );
                    ctx.load_texture(
                        format!("ctl_{}_{}", c.tag, controls.len()),
                        color,
                        egui::TextureOptions::NEAREST,
                    )
                });
            if let Some(r) = &c.rect {
                let rect = Rect::from_min_max(
                    egui::pos2(r.left as f32, r.top as f32),
                    egui::pos2(r.right as f32, r.bottom as f32),
                );
                controls.push((c.tag.clone(), rect, tex));
            }
        }

        self.notify(format!("皮肤已加载: {} (作者 {})", skin.name, skin.author));
        // Show the skin right away — otherwise the loaded skin stays invisible.
        self.skin_mode = true;
        self.loaded = Some(LoadedSkin {
            skin,
            background,
            controls,
            bg_size,
            scale: 1.0,
        });
        Ok(())
    }


    pub(crate) fn pick_skin(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("TTPlayer skin", &["skn"])
            .pick_file()
        {
            match self.load_skin(&path, ctx) {
                Ok(()) => self.skin_error.clear(),
                Err(e) => self.skin_error = e,
            }
        }
    }


    pub(crate) fn add_files(&mut self, ctx: &egui::Context) {
        let picked = rfd::FileDialog::new()
            .add_filter("Audio", &["mp3", "wav", "flac", "ogg", "m4a", "aac"])
            .pick_files();
        if let Some(files) = picked {
            let mut added = collect_audio(&files);
            self.playlist.append(&mut added);
            self.playlist.sort();
            self.playlist.dedup();
            self.set_playlist();
            let _ = ctx;
        }
    }


    /// Files dropped onto a panel: append them (audio files or folders), and
    /// start playing if nothing is loaded yet.
    pub(crate) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        let mut added = collect_audio(&dropped);
        if added.is_empty() {
            self.notify("拖入的文件中没有可识别的音频");
            return;
        }
        let start = self.playlist.len();
        let idle = self
            .engine
            .as_ref()
            .and_then(|e| e.current_index())
            .is_none();
        self.playlist.append(&mut added);
        self.set_playlist();
        if idle {
            if let Some(e) = self.engine.as_mut() {
                let _ = e.play_at(start);
            }
            self.last_current = self.engine.as_ref().and_then(|e| e.current_index());
            self.auto_load_lyric();
        }
    }


    /// Handle a click on a skinned control tag.
    pub(crate) fn control_action(&mut self, tag: &str) {
        let Some(e) = self.engine.as_mut() else { return; };
        match tag.to_ascii_lowercase().as_str() {
            "play" => e.play(),
            "pause" => e.pause(),
            "stop" => e.stop(),
            "prev" | "previous" => {
                if let Err(err) = e.prev() { self.notify(err); }
            }
            "next" => {
                if let Err(err) = e.next() { self.notify(err); }
            }
            "mute" => {
                let v = if e.volume() > 0.0 { 0.0 } else { 1.0 };
                e.set_volume(v);
                self.volume = v;
            }
            _ => {}
        }
    }


    pub(crate) fn reset_layout(&mut self) {
        self.pending_cmds.extend(self.dock.reset());
    }


    /// Path of the persisted layout file, next to the executable.
    pub(crate) fn layout_path() -> Option<std::path::PathBuf> {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("tta-player-layout.json")))
    }


    /// Persist the current window layout so the next launch reopens exactly
    /// where the user left things.
    pub(crate) fn save_layout(&self) {
        let Some(path) = Self::layout_path() else { return };
        let (pos, docked) = self.dock.snapshot();
        let data = serde_json::json!({
            "pos": pos.map(|p| p.map(|c| [c.x, c.y])),
            "docked": docked,
            "show_playlist": self.show_playlist,
            "show_lyric": self.show_lyric,
            "show_equalizer": self.show_equalizer,
            "volume": self.volume,
            "spec_style": self.spec_style.label(),
            "eq_enabled": self.eq_enabled,
            "eq_bands": self.eq_bands,
            "eq_preamp": self.eq_preamp,
            "play_mode": self.engine.as_ref().map(|e| e.mode().label()).unwrap_or("顺序"),
            // The playlist itself, in the user's own order (so ↑/↓ and manual
            // additions survive a restart), plus the track that was current.
            "playlist": self
                .playlist
                .iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            "current": self.engine.as_ref().and_then(|e| e.current_index()),
            // What the × / taskbar close does next time.
            "close_action": self.close_action.label(),
            // Whether the "install this?" card should come back.
            "install_choice": self.install_choice.label(),
        });
        if let Ok(text) = serde_json::to_string(&data) {
            let _ = std::fs::write(path, text);
        }
    }


    /// Restore a layout saved by a previous run (no-op if absent/corrupt).
    pub(crate) fn load_layout(&mut self) {
        let Some(path) = Self::layout_path() else { return };
        let Ok(text) = std::fs::read_to_string(path) else { return };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
        let mut pos: [Option<egui::Pos2>; dock::N_PANELS] = [None; dock::N_PANELS];
        let mut docked = [true; dock::N_PANELS];
        if let Some(list) = v.get("pos").and_then(|p| p.as_array()) {
            for (i, item) in list.iter().enumerate() {
                if i >= dock::N_PANELS {
                    break;
                }
                if let Some(pair) = item.as_array() {
                    let (Some(x), Some(y)) = (
                        pair.first().and_then(|c| c.as_f64()),
                        pair.get(1).and_then(|c| c.as_f64()),
                    ) else {
                        continue;
                    };
                    pos[i] = Some(egui::pos2(
                        // Clamp restored positions into a sane on-screen range:
                        // a stale file (or two instances fighting over the
                        // same title-based window maintenance) can otherwise
                        // park a window thousands of points off-screen.
                        (x as f32).clamp(0.0, 1800.0),
                        (y as f32).clamp(0.0, 1000.0),
                    ));
                }
            }
        }
        if let Some(list) = v.get("docked").and_then(|p| p.as_array()) {
            for (i, item) in list.iter().enumerate() {
                if i < dock::N_PANELS {
                    docked[i] = item.as_bool().unwrap_or(true);
                }
            }
        }
        self.show_playlist = v
            .get("show_playlist")
            .and_then(|b| b.as_bool())
            .unwrap_or(self.show_playlist);
        self.show_lyric = v
            .get("show_lyric")
            .and_then(|b| b.as_bool())
            .unwrap_or(self.show_lyric);
        self.show_equalizer = v
            .get("show_equalizer")
            .and_then(|b| b.as_bool())
            .unwrap_or(self.show_equalizer);
        self.volume = v.get("volume").and_then(|n| n.as_f64()).unwrap_or(1.0) as f32;
        if let Some(label) = v.get("spec_style").and_then(|s| s.as_str()) {
            if let Some(s) = SpectrumStyle::from_label(label) {
                self.spec_style = s;
            }
        }
        self.eq_enabled = v
            .get("eq_enabled")
            .and_then(|b| b.as_bool())
            .unwrap_or(self.eq_enabled);
        if let Some(list) = v.get("eq_bands").and_then(|b| b.as_array()) {
            for (i, item) in list.iter().enumerate() {
                if i >= self.eq_bands.len() {
                    break;
                }
                if let Some(g) = item.as_f64() {
                    self.eq_bands[i] = (g as f32).clamp(-12.0, 12.0);
                }
            }
        }
        if let Some(g) = v.get("eq_preamp").and_then(|n| n.as_f64()) {
            self.eq_preamp = (g as f32).clamp(-12.0, 12.0);
        }
        if let Some(label) = v.get("close_action").and_then(|s| s.as_str()) {
            if let Some(a) = CloseAction::from_label(label) {
                self.close_action = a;
            }
        }
        if let Some(label) = v.get("install_choice").and_then(|s| s.as_str()) {
            if let Some(c) = InstallChoice::from_label(label) {
                self.install_choice = c;
            }
        }
        self.dock.restore(&pos, &docked);
        if let Some(e) = self.engine.as_mut() {
            e.set_volume(self.volume);
            if let Some(label) = v.get("play_mode").and_then(|s| s.as_str()) {
                if let Some(m) = PlayMode::ALL.iter().copied().find(|m| m.label() == label) {
                    e.set_mode(m);
                }
            }
        }
        // The restored curve must reach the audio engine.
        self.apply_eq();
        self.status = String::new();
        // Bring back the playlist of the previous session, unless this run was
        // handed explicit files on the command line.
        if self.playlist.is_empty() {
            self.restore_playlist(&v);
        }
    }


    /// Rebuild the playlist from a saved layout (`playlist` + `current`).
    ///
    /// Entries whose file has moved or been deleted are dropped instead of
    /// left as dead rows, and the user is told how many were skipped.
    fn restore_playlist(&mut self, v: &serde_json::Value) {
        let Some(list) = v.get("playlist").and_then(|p| p.as_array()) else { return };
        let mut restored: Vec<PathBuf> = Vec::with_capacity(list.len());
        let mut missing = 0usize;
        for item in list {
            let Some(s) = item.as_str() else { continue };
            if s.is_empty() {
                continue;
            }
            let path = PathBuf::from(s);
            if path.is_file() {
                if !restored.contains(&path) {
                    restored.push(path);
                }
            } else {
                missing += 1;
            }
        }
        if restored.is_empty() {
            if missing > 0 {
                self.notify(format!("上次的播放列表中 {missing} 首文件已找不到"));
            }
            return;
        }
        self.playlist = restored;
        self.set_playlist();
        // Load — but do not start — the track that was current last time, so
        // the title bar and the highlight pick up where the user left off.
        let current = v.get("current").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
        let index = current.min(self.playlist.len() - 1);
        if let Some(e) = self.engine.as_mut() {
            if e.play_at(index).is_ok() {
                e.pause();
            }
        }
        self.notify(if missing == 0 {
            format!("已恢复上次的播放列表 ({} 首)", self.playlist.len())
        } else {
            format!("已恢复 {} 首, {missing} 首文件已不存在", self.playlist.len())
        });
    }


    #[cfg(target_os = "windows")]
    pub(crate) fn apply_rounded_regions(&mut self, ctx: &egui::Context) {
        // 1) Collect handles + rects for all panels.
        let mut win: [(win32::HWND, i32, i32, i32, i32); 4] =
            [(std::ptr::null_mut(), 0, 0, 0, 0); 4];
        for (i, title) in dock::PANEL_TITLES.iter().enumerate() {
            let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let hwnd = unsafe { win32::FindWindowW(std::ptr::null(), wide.as_ptr()) };
            if hwnd.is_null() {
                continue;
            }
            let mut rc = win32::RECT { left: 0, top: 0, right: 0, bottom: 0 };
            if unsafe { win32::GetWindowRect(hwnd, &mut rc) } != 0 {
                win[i] = (hwnd, rc.left, rc.top, rc.right, rc.bottom);
            }
        }

        let radius = (8.0 * ctx.pixels_per_point()).round() as i32;
        for i in 0..4 {
            let (hwnd, x0, y0, x1, y1) = win[i];
            if hwnd.is_null() {
                continue;
            }
            let (w, h) = (x1 - x0, y1 - y0);
            if w <= 0 || h <= 0 {
                continue;
            }
            // One-time 32×32 taskbar big icon for the MAIN window only (and
            // re-apply if the hwnd changed). Child panels stay icon-less.
            if i == dock::MAIN && self.icon_big_hwnd[i] != hwnd as isize {
                win32::install_big_icon(hwnd);
                self.icon_big_hwnd[i] = hwnd as isize;
            }
            // Kill the native caption bit so Windows never draws its own
            // light-blue title bar over ours (see `strip_native_caption`).
            // Cheap to check every frame, and it re-applies if winit/eframe
            // ever restores the style.
            if win32::strip_native_caption(hwnd) {
                self.win_rgn_cache[i] = (0, 0, 0);
            }
            // Child panels are part of the one app: keep them out of the
            // taskbar / Alt+Tab so only the main window shows up there.
            if i != dock::MAIN {
                win32::make_tool_window(hwnd);
            }
            let key = (hwnd as isize, w, h);
            if self.win_rgn_cache[i] == key {
                continue;
            }
            unsafe {
                let rgn = win32::CreateRoundRectRgn(0, 0, w + 1, h + 1, 2 * radius, 2 * radius);
                if !rgn.is_null() && win32::SetWindowRgn(hwnd, rgn, 1) != 0 {
                    self.win_rgn_cache[i] = key;
                }
            }
        }

        // eframe's root viewport is a 1×1 invisible host that just keeps the
        // event loop alive — hide it from Alt+Tab / the taskbar as well, so the
        // switcher shows exactly one app window.
        if self.host_hwnd == 0 {
            let title: Vec<u16> = "TT Player — Rust (host)"
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let h = unsafe { win32::FindWindowW(std::ptr::null(), title.as_ptr()) };
            if !h.is_null() {
                self.host_hwnd = h as isize;
            }
        }
        if self.host_hwnd != 0 {
            win32::make_tool_window(self.host_hwnd as win32::HWND);
        }
    }

    #[cfg(not(target_os = "windows"))]
    pub(crate) fn apply_rounded_regions(&mut self, _ctx: &egui::Context) {}


}


impl eframe::App for PlayerApp {
    /// Fully transparent host so only the four floating panels are visible —
    /// there is no outer container rectangle, matching the original player.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // OS close on the hidden host viewport (e.g. the taskbar button when
        // the main window is hidden) must quit the whole player, not just
        // tear down that one viewport and leave the panels orphaned.
        if ctx.input(|i| i.viewport().close_requested()) {
            self.save_layout();
            std::process::exit(0);
        }

        // Notification-area icon: serve its commands and keep its menu label
        // in step with the transport. While the player lives only in the tray
        // nothing is on screen to generate frames, so a slow repaint timer has
        // to be kept alive or clicks would sit unserviced.
        #[cfg(target_os = "windows")]
        {
            use crate::tray;
            if let Some(e) = self.engine.as_ref() {
                tray::set_playing(!e.is_paused());
            }
            match tray::take_cmd() {
                tray::CMD_SHOW => self.leave_tray(ctx),
                tray::CMD_TOGGLE => {
                    if let Some(e) = self.engine.as_mut() {
                        if e.is_paused() {
                            e.play();
                        } else {
                            e.pause();
                        }
                    }
                }
                tray::CMD_PREV => {
                    if let Some(e) = self.engine.as_mut() {
                        if let Err(err) = e.prev() {
                            self.notify(err);
                        }
                    }
                }
                tray::CMD_NEXT => {
                    if let Some(e) = self.engine.as_mut() {
                        if let Err(err) = e.next() {
                            self.notify(err);
                        }
                    }
                }
                tray::CMD_EXIT => {
                    self.save_layout();
                    std::process::exit(0);
                }
                _ => {}
            }
            if self.in_tray {
                ctx.request_repaint_after(std::time::Duration::from_millis(250));
            }
        }

        // Pick up the tags/duration the background scanner found.
        self.meta.poll();

        // Progress / completion of the install thread (copies ~15 MB, so it
        // runs off the UI thread and reports here).
        #[cfg(target_os = "windows")]
        if matches!(self.install_phase, InstallPhase::Busy) {
            while let Some(ev) = install::next_event() {
                match ev {
                    install::Event::Step(step) => self.install_step = step,
                    install::Event::Done(Ok(())) => {
                        self.install_phase = InstallPhase::Done;
                        self.install_choice = InstallChoice::Installed;
                        self.save_layout();
                    }
                    install::Event::Done(Err(err)) => {
                        self.install_phase = InstallPhase::Failed(err);
                    }
                }
            }
        }

        // Auto-advance when the current track finishes (honours the play mode).
        if let Some(e) = self.engine.as_mut() {
            if e.is_finished() {
                let _ = e.on_track_finished();
            }
            // Messages the engine wants to show (e.g. a failed seek).
            let notices = e.take_notices();
            if !notices.is_empty() {
                let first = notices[0].clone();
                self.notify(first);
            }
        }

        // Sync panel positions (returns OuterPosition commands), plus any
        // commands queued by dock buttons since last frame. Apply BEFORE the
        // viewports are shown so the OS moves them this frame.
        let mut cmds = self.dock.begin_frame(ctx, self.group_drag);
        cmds.append(&mut self.pending_cmds);
        dock::DockManager::apply_commands(ctx, &cmds);

        // Only the MAIN window carries the app icon — the child panels are
        // meant to be plain, logo-less panels like the original.
        {
            let vp = dock::viewport_id(dock::MAIN);
            let exists = ctx.input(|inp| {
                inp.raw.viewports.get(&vp).and_then(|v| v.outer_rect).is_some()
            });
            if !exists {
                self.icon_sent[dock::MAIN] = false;
            } else if !self.icon_sent[dock::MAIN] {
                ctx.send_viewport_cmd_to(
                    vp,
                    ViewportCommand::Icon(Some(Arc::new(self.icon.clone()))),
                );
                self.icon_sent[dock::MAIN] = true;
            }
        }

        // Group minimize: while the main window is minimized (from its own —
        // button or the taskbar) keep the visible child panels hidden; when it
        // is back, keep them shown. Idempotent every frame — cheap, and it
        // self-heals if anything re-shows a panel.
        //
        // Done with raw ShowWindow instead of `ViewportCommand::Visible`,
        // which did not stick for the immediate viewports.
        {
            let main_min = ctx.input(|i| {
                i.raw
                    .viewports
                    .get(&dock::viewport_id(dock::MAIN))
                    .and_then(|v| v.minimized)
                    .unwrap_or(false)
            });
            // Living in the tray hides the panels just like minimizing does.
            let hide_panels = main_min || self.in_tray;
            if hide_panels != self.panels_hidden_for_min || hide_panels {
                let titles: [(usize, &str, bool); 3] = [
                    (dock::PLAYLIST, "播放列表", self.show_playlist),
                    (dock::LYRIC, "歌词秀", self.show_lyric),
                    (dock::EQUALIZER, "均衡器", self.show_equalizer),
                ];
                for (_, title, show) in titles {
                    if !show {
                        continue;
                    }
                    let hwnd = win32::find_panel(title);
                    if !hwnd.is_null() {
                        win32::set_window_shown(hwnd, !hide_panels);
                    }
                }
                self.panels_hidden_for_min = hide_panels;
            }
        }

        // ---- Panel 1: main player (independent native window) ----
        // Restore the saved position on (re)creation, like the child panels —
        // `initial_pos` is only the fallback when nothing was restored.
        let main_init = self
            .dock
            .last_pos(dock::MAIN)
            .unwrap_or_else(|| self.dock.initial_pos(dock::MAIN));
        self.show_main_viewport(ctx, main_init);

        // Panels that are currently hidden have no OS window: the next time
        // they are shown it is a fresh window, which needs its position again
        // (at the dock's remembered spot).
        if !self.show_playlist {
            self.panel_created[dock::PLAYLIST] = false;
        }
        if !self.show_lyric {
            self.panel_created[dock::LYRIC] = false;
        }
        if !self.show_equalizer {
            self.panel_created[dock::EQUALIZER] = false;
        }

        // ---- Panels 2-4 ----
        // Re-opened panels appear where the user last moved them (the dock
        // keeps the last known on-screen position while a panel is hidden),
        // falling back to the default stacked spot only if never shown.
        let panel_init = |dock: &DockManager, index: usize| {
            dock.last_pos(index).unwrap_or_else(|| dock.initial_pos(index))
        };
        if self.show_playlist {
            let init = panel_init(&self.dock, dock::PLAYLIST);
            self.show_playlist_viewport(ctx, init);
        }

        if self.show_lyric {
            let init = panel_init(&self.dock, dock::LYRIC);
            self.show_lyric_viewport(ctx, init);
        }

        if self.show_equalizer {
            let init = panel_init(&self.dock, dock::EQUALIZER);
            self.show_equalizer_viewport(ctx, init);
        }

        // Track changes: auto-load the new track's sidecar lyrics.
        let cur = self.engine.as_ref().and_then(|e| e.current_index());
        if cur != self.last_current {
            self.last_current = cur;
            self.auto_load_lyric();
            // The selection follows the playing track, so the highlighted row
            // is always the one you hear (unless you pick another one).
            self.playlist_sel = cur
                .and_then(|i| self.playlist.get(i))
                .cloned();
        }

        // Round the OS windows (corners become truly see-through).
        self.apply_rounded_regions(ctx);

        // Keep the four windows in one Z-order group. Bringing the app back
        // from behind another program activates only the window the user
        // touched, so the docked panels used to stay buried until clicked one
        // by one; on the foreground transition we re-raise them above the
        // window we just came from (without stealing activation).
        #[cfg(target_os = "windows")]
        {
            let fg = win32::foreground_hwnd();
            let mut ours = false;
            if !fg.is_null() {
                for title in dock::PANEL_TITLES {
                    let h = win32::find_panel(title);
                    if !h.is_null() && h == fg {
                        ours = true;
                        break;
                    }
                }
            }
            if ours {
                let main_min = ctx.input(|i| {
                    i.raw
                        .viewports
                        .get(&dock::viewport_id(dock::MAIN))
                        .and_then(|v| v.minimized)
                        .unwrap_or(false)
                });
                // While the main window sits minimized the panels are hidden,
                // so keep the latch open: the raise happens once it is
                // restored, on the next frame.
                if !main_min {
                    if !self.group_in_front {
                        // Children first, MAIN last: the main window ends up
                        // on top of its own panels where they overlap.
                        for i in 0..dock::N_PANELS {
                            if i == dock::MAIN {
                                continue;
                            }
                            let shown = match i {
                                dock::PLAYLIST => self.show_playlist,
                                dock::LYRIC => self.show_lyric,
                                _ => self.show_equalizer,
                            };
                            if !shown {
                                continue;
                            }
                            let h = win32::find_panel(dock::PANEL_TITLES[i]);
                            if !h.is_null() {
                                win32::raise_window(h);
                            }
                        }
                        let h = win32::find_panel(dock::PANEL_TITLES[dock::MAIN]);
                        if !h.is_null() {
                            win32::raise_window(h);
                        }
                    }
                    self.group_in_front = true;
                }
            } else {
                self.group_in_front = false;
            }
        }

        // Periodic layout autosave (also saved on main-window close), so a
        // hard kill still resumes roughly where the user left things.
        if self.last_layout_save.elapsed() >= std::time::Duration::from_secs(5) {
            self.last_layout_save = std::time::Instant::now();
            self.save_layout();
        }

        // Keep the app ticking at ~30fps. The event loop otherwise goes
        // dormant when nothing happens, and then the group-minimize sync (and
        // the moving clock / spectrum) would only wake on mouse events.
        ctx.request_repaint_after(std::time::Duration::from_millis(33));
    }
}


impl PlayerApp {
    /// Hide all four windows and live in the notification area instead: the
    /// player keeps running and playing, the taskbar button disappears, and
    /// the tray icon is the way back.
    pub(crate) fn enter_tray(&mut self, ctx: &egui::Context) {
        if self.in_tray {
            return;
        }
        self.in_tray = true;
        self.close_ask = false;
        // Remember where everything sits while the handles are still valid.
        self.save_layout();
        self.tray_layout = Some(self.dock.snapshot());
        // `Visible(false)` (not a bare `ShowWindow`) keeps egui in the loop:
        // it knows the views are hidden on purpose instead of treating the
        // disappearing windows as closed ones.
        for i in 0..dock::N_PANELS {
            if i != dock::MAIN {
                let shown = match i {
                    dock::PLAYLIST => self.show_playlist,
                    dock::LYRIC => self.show_lyric,
                    _ => self.show_equalizer,
                };
                if !shown {
                    continue;
                }
            }
            ctx.send_viewport_cmd_to(dock::viewport_id(i), ViewportCommand::Visible(false));
        }
        #[cfg(target_os = "windows")]
        crate::tray::balloon("仍在后台播放，点击托盘图标回到主界面");
        ctx.request_repaint();
    }

    /// Come back from the notification area with the whole group.
    pub(crate) fn leave_tray(&mut self, ctx: &egui::Context) {
        if !self.in_tray {
            return;
        }
        self.in_tray = false;
        // Windows may have been re-created while hidden: re-apply their saved
        // positions and icons, and pretend the panels were hidden so the
        // per-frame sync shows them again.
        for i in 0..dock::N_PANELS {
            self.panel_created[i] = false;
            self.icon_sent[i] = false;
        }
        self.panels_hidden_for_min = true;
        self.group_in_front = false;
        // Put the group back exactly where it was before it went into the
        // tray: hiding the windows costs them their position bookkeeping, and
        // without this the panels would reappear stacked on the main window.
        let saved = self.tray_layout.take();
        if let Some((pos, docked)) = &saved {
            self.dock.restore(pos, docked);
        }

        ctx.send_viewport_cmd_to(dock::viewport_id(dock::MAIN), ViewportCommand::Minimized(false));
        for i in 0..dock::N_PANELS {
            if i != dock::MAIN {
                let shown = match i {
                    dock::PLAYLIST => self.show_playlist,
                    dock::LYRIC => self.show_lyric,
                    _ => self.show_equalizer,
                };
                if !shown {
                    continue;
                }
            }
            ctx.send_viewport_cmd_to(dock::viewport_id(i), ViewportCommand::Visible(true));
        }
        #[cfg(target_os = "windows")]
        {
            // Place the windows before they become visible again, so nothing
            // flashes at a stale spot.
            if let Some((pos, _)) = &saved {
                let ppp = ctx.pixels_per_point();
                let cmds: Vec<(egui::viewport::ViewportId, egui::Pos2)> = (0..dock::N_PANELS)
                    .filter_map(|i| pos[i].map(|p| (dock::viewport_id(i), p)))
                    .collect();
                win32::move_panels_win32(&cmds, ppp);
            }
            let main = win32::find_panel(dock::PANEL_TITLES[dock::MAIN]);
            if !main.is_null() {
                win32::show_and_focus(main);
            }
        }
        ctx.request_repaint();
    }
}