//! tta-player — a minimal TTPlayer-style music player with .skn skin support.
//!
//! Usage:
//!   tta-player [AUDIO_FILE_OR_DIR ...] [--skin PATH.skn]
//!
//! Left/top coordinates come from the reverse-engineered Skin.xml and are
//! drawn at the scale of the player background bitmap.

// Hide the console window in release builds (GUI subsystem); keep it in debug
// builds so eprintln! logging stays visible during development.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod dock;
mod lyric;
mod skin;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use eframe::egui;
use egui::viewport::{ViewportCommand, ViewportId};
use egui::{Color32, Rect, TextureHandle, Vec2};
use rustfft::{num_complex::Complex, FftPlanner};

use audio::{collect_audio, AudioEngine};
use dock::DockManager;
use lyric::Lyric;
use skin::{is_action_tag, Skin};

/// Win32 FFI for true rounded windows on Windows.
///
/// The four panels are separate OS windows, but glow's GL config does not
/// support an alpha channel here, so `with_transparent` is silently ignored and
/// each window paints an opaque black rectangle. `SetWindowRgn` clips the
/// window shape to a rounded rectangle at the OS level — the clipped corners
/// are then genuinely see-through (desktop shows), no GL alpha needed.
#[cfg(target_os = "windows")]
mod win32 {
    use std::ffi::c_void;

    pub type HWND = *mut c_void;

    #[repr(C)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    /// `GetWindowLongPtrW` index for the window style bits.
    pub const GWL_STYLE: i32 = -16;
    /// `GetWindowLongPtrW` index for the extended style bits.
    pub const GWL_EXSTYLE: i32 = -20;
    /// `WS_EX_TOOLWINDOW`: keeps a window out of the taskbar and Alt+Tab.
    pub const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    /// `WS_EX_APPWINDOW`: forces a window *into* the taskbar/Alt+Tab, and it
    /// wins over `WS_EX_TOOLWINDOW`.
    pub const WS_EX_APPWINDOW: isize = 0x0004_0000;
    /// `WS_CAPTION` = `WS_BORDER | WS_DLGFRAME`.
    pub const WS_CAPTION: isize = 0x00C0_0000;
    /// `SetWindowPos` flags: frame changed, no move / no size / no z-order.
    pub const SWP_FRAME_ONLY: u32 = 0x0020 | 0x0001 | 0x0002 | 0x0004;

    #[link(name = "user32")]
    extern "system" {
        pub fn FindWindowW(class_name: *const u16, window_name: *const u16) -> HWND;
        pub fn SetWindowRgn(hwnd: HWND, hrgn: *mut c_void, redraw: i32) -> i32;
        pub fn GetWindowRect(hwnd: HWND, rect: *mut RECT) -> i32;
        pub fn GetWindowLongPtrW(hwnd: HWND, index: i32) -> isize;
        pub fn SetWindowLongPtrW(hwnd: HWND, index: i32, value: isize) -> isize;
        pub fn ShowWindow(hwnd: HWND, command: i32) -> i32;
        pub fn SetWindowPos(
            hwnd: HWND,
            after: HWND,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> i32;
        pub fn CreateIconFromResourceEx(
            res_bits: *const u8,
            res_size: u32,
            is_icon: i32,
            version: u32,
            cx: i32,
            cy: i32,
            flags: u32,
        ) -> *mut c_void;
        pub fn SendMessageW(hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    /// Set a 32×32 `ICON_BIG` from the embedded .ico so the taskbar shows a
    /// crisp logo (winit only fills in the 16px `ICON_SMALL`).
    ///
    /// `CreateIconFromResourceEx` expects a raw **DIB** icon resource
    /// (BITMAPINFOHEADER + XOR mask + AND mask), *not* a PNG-compressed
    /// `.ico` entry — so `assets/logo.ico` must keep its DIB payloads.
    pub fn install_big_icon(hwnd: HWND) {
        const ICO: &[u8] = include_bytes!("../assets/logo.ico");
        if ICO.len() < 6 {
            return;
        }
        let count = u16::from_le_bytes([ICO[4], ICO[5]]) as usize;
        let mut chosen: Option<(usize, usize)> = None;
        for i in 0..count {
            let e = 6 + i * 16;
            if e + 16 > ICO.len() {
                break;
            }
            let w = ICO[e] as u32;
            let bytes =
                u32::from_le_bytes([ICO[e + 8], ICO[e + 9], ICO[e + 10], ICO[e + 11]]) as usize;
            let off =
                u32::from_le_bytes([ICO[e + 12], ICO[e + 13], ICO[e + 14], ICO[e + 15]]) as usize;
            if bytes == 0 || off + bytes > ICO.len() {
                continue;
            }
            if w == 32 {
                chosen = Some((off, bytes));
                break;
            }
            if chosen.is_none() {
                chosen = Some((off, bytes));
            }
        }
        let Some((off, bytes)) = chosen else { return };
        unsafe {
            let hicon = CreateIconFromResourceEx(
                ICO[off..].as_ptr(),
                bytes as u32,
                1,          // fIcon
                0x0003_0000, // version 3
                32,
                32,
                0,
            );
            if !hicon.is_null() {
                // WM_SETICON, ICON_BIG. Ownership of the HICON stays with us,
                // which is fine — it lives for the whole process.
                SendMessageW(hwnd, 0x0080, 1, hicon as isize);
            }
        }
    }

    /// winit keeps `WS_CAPTION` on undecorated-but-resizable windows (it is how
    /// it keeps the drop shadow / edge resizing). With that bit set Windows
    /// sometimes paints *its own* caption — a light-blue bar with the window
    /// title — over our self-drawn title bar, which is exactly the "flicker at
    /// the top of the main window". Clearing the bit stops it. Returns true when
    /// the style actually changed (the caller must then redo the rounded
    /// region, because a frame change rebuilds the non-client area).
    pub fn strip_native_caption(hwnd: HWND) -> bool {
        unsafe {
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            if style & WS_CAPTION == 0 {
                return false;
            }
            SetWindowLongPtrW(hwnd, GWL_STYLE, style & !WS_CAPTION);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAME_ONLY,
            );
            true
        }
    }

    /// Mark a window as a tool window so Windows leaves it out of the taskbar
    /// and the Alt+Tab switcher. The four panels are one logical application,
    /// so only the main window should show up there.
    ///
    /// `WS_EX_APPWINDOW` must be cleared as well: winit sets it on every
    /// viewport (so each would get its own taskbar button), and it overrides
    /// `WS_EX_TOOLWINDOW`. Returns true when the style actually changed.
    pub fn make_tool_window(hwnd: HWND) -> bool {
        unsafe {
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let want = (ex | WS_EX_TOOLWINDOW) & !WS_EX_APPWINDOW;
            if want == ex {
                return false;
            }
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, want);
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_FRAME_ONLY);
            true
        }
    }

    /// Find a panel window by its exact title (the titles are unique).
    pub fn find_panel(title: &str) -> HWND {
        let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe { FindWindowW(std::ptr::null(), wide.as_ptr()) }
    }

    /// Show/hide a window without changing its z-order or stealing focus.
    pub fn set_window_shown(hwnd: HWND, shown: bool) {
        // SW_HIDE = 0, SW_SHOWNA = 8 (show-no-activate).
        unsafe {
            ShowWindow(hwnd, if shown { 8 } else { 0 });
        }
    }

    #[link(name = "gdi32")]
    extern "system" {
        pub fn CreateRoundRectRgn(
            left: i32,
            top: i32,
            right: i32,
            bottom: i32,
            ellipse_w: i32,
            ellipse_h: i32,
        ) -> *mut c_void;
        pub fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> *mut c_void;
        pub fn CombineRgn(dest: *mut c_void, src1: *mut c_void, src2: *mut c_void, mode: i32) -> i32;
        pub fn DeleteObject(obj: *mut c_void) -> i32;
    }
}


/// Exact native window titles of the four panels, indexed by panel id.
const PANEL_TITLES: [&str; dock::N_PANELS] = ["千千静听", "播放列表", "歌词秀", "均衡器"];

/// Move panels synchronously at the OS level (Windows only).
///
/// eframe's child-viewport `OuterPosition` pipeline can defer a move by one
/// frame — or accumulate it until well after the pointer is released — which
/// made the docked panels visibly chase (and sometimes "ghost-move" behind)
/// the main window during a whole-group drag. Calling `SetWindowPos` on the
/// four HWNDs back-to-back moves them in one synchronous batch: the OS applies
/// all of them within microseconds, so the group behaves like a rigid body.
///
/// Positions are logical egui points; they are converted to physical pixels
/// with `ppp` (they are already quantised onto the physical grid by
/// `DockManager::translate_group`).
#[cfg(target_os = "windows")]
fn move_panels_win32(cmds: &[(ViewportId, egui::Pos2)], ppp: f32) {
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    for (id, p) in cmds {
        let Some(idx) = (0..dock::N_PANELS).find(|&i| dock::viewport_id(i) == *id) else {
            continue;
        };
        let hwnd = win32::find_panel(PANEL_TITLES[idx]);
        if hwnd.is_null() {
            continue;
        }
        let x = (p.x * ppp).round() as i32;
        let y = (p.y * ppp).round() as i32;
        unsafe {
            win32::SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut skin_path: Option<PathBuf> = None;
    let mut audio_inputs: Vec<PathBuf> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--skin" && i + 1 < args.len() {
            skin_path = Some(PathBuf::from(&args[i + 1]));
            i += 2;
        } else {
            audio_inputs.push(PathBuf::from(&args[i]));
            i += 1;
        }
    }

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

fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}

/// Dark panel frame matching TTPlayer's window chrome.
fn panel_frame(ctx: &egui::Context) -> egui::Frame {
    let mut f = egui::Frame::window(&ctx.style());
    f.fill = Color32::from_rgb(24, 26, 38);
    // Paint SQUARE corners: the visible rounding is done by the OS-level
    // `SetWindowRgn` clip (glow has no alpha, so egui's rounded-corner
    // "transparency" would just show the clear colour — pure black). Squared
    // paint + region clip = no black notches at flush seams, round outer
    // corners, desktop visible outside.
    f.corner_radius = egui::CornerRadius::same(0);
    f.stroke = egui::Stroke::new(1.0, Color32::from_rgb(70, 76, 104));
    f.shadow = egui::Shadow::NONE;
    f
}

/// egui's built-in font has no CJK glyphs, so Chinese text renders as tofu boxes.
/// Load a system Chinese font (prefer Microsoft YaHei, then SimHei) into the
/// font atlas at startup. Fonts are loaded lazily by epaint, so the full CJK
/// font is not rasterized up front — only the glyphs actually used.
fn install_chinese_font(ctx: &egui::Context) {
    const CANDIDATES: &[&str] = &[
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\Deng.ttf",
    ];

    let mut fonts = egui::FontDefinitions::default();
    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else { continue };
        fonts
            .font_data
            .insert("cjk".to_owned(), egui::FontData::from_owned(bytes).into());
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "cjk".to_owned());
        fonts
            .families
            .entry(egui::FontFamily::Monospace)
            .or_default()
            .insert(0, "cjk".to_owned());
        ctx.set_fonts(fonts);
        return;
    }
    // No system Chinese font found: keep egui defaults (English still works).
}

struct LoadedSkin {
    skin: Skin,
    background: Option<TextureHandle>,
    /// Control tag -> list of (rect, texture) so repeated tags (play/pause) both render.
    controls: Vec<(String, Rect, Option<TextureHandle>)>,
    bg_size: Vec2,
    scale: f32,
}

struct PlayerApp {
    engine: Option<AudioEngine>,
    engine_error: String,
    playlist: Vec<PathBuf>,
    status: String,
    loaded: Option<LoadedSkin>,
    skin_error: String,
    /// egui texture cache for ad-hoc images (playlist icons etc.).
    _tex_cache: HashMap<String, TextureHandle>,
    show_playlist: bool,
    show_lyric: bool,
    show_equalizer: bool,
    /// Lyrics for the current track (auto-loaded sidecar or manual file).
    lyric: Option<Lyric>,
    lyric_status: String,
    volume: f32,
    last_current: Option<usize>,
    /// Movable/snapable panel positions.
    dock: DockManager,
    /// Collapsible tools menu inside the main panel (replaces the old toolbar).
    show_tools: bool,
    /// Simple equalizer state (visual + gain, no DSP chain yet).
    eq_enabled: bool,
    eq_bands: [f32; 10],
    eq_preamp: f32,
    /// Programmatic viewport moves queued by dock buttons / frame sync.
    pending_cmds: Vec<(ViewportId, egui::Pos2)>,
    /// TTPlayer round logo shown at the left of the main window title bar.
    logo: Option<TextureHandle>,
    /// Playlist window "always on top" (pin) toggle.
    playlist_on_top: bool,
    /// True while the whole docked group is being dragged as one unit.
    group_drag: bool,
    /// Last global pointer position during a group drag (for per-frame delta).
    drag_prev_ptr: Option<egui::Pos2>,
    /// Cached (hwnd, width, height) per panel so a window's rounded region is
    /// only rebuilt when its handle or size changes.
    win_rgn_cache: [(isize, i32, i32); 4],
    /// Handle of eframe's invisible root window, once located. Used to keep it
    /// out of Alt+Tab / the taskbar.
    host_hwnd: isize,
    /// True while the child panels are hidden because the main window is
    /// minimized — they reappear when the main window is restored.
    panels_hidden_for_min: bool,
    /// Whether each panel's current OS window was already created with its
    /// position. eframe re-applies the viewport builder every frame, so a
    /// builder carrying `.with_position` would continuously reposition the
    /// window (visible 1-4px jitter on the panels).
    panel_created: [bool; 4],
    /// Last time the layout was persisted (periodic autosave).
    last_layout_save: std::time::Instant,
    /// Smoothed spectrum magnitudes for the visualizer (0..1 per bar).
    spec_smooth: [f32; SPECTRUM_BARS],
    /// Falling peak-hold caps for the `Peaks` style.
    spec_peaks: [f32; SPECTRUM_BARS],
    /// Rising embers for the `Particles` style.
    spec_particles: Vec<SpecParticle>,
    /// Cheap LCG state for per-frame pseudo-randomness (no rand crate).
    spec_seed: u32,
    /// Which spectrum drawing style is active.
    spec_style: SpectrumStyle,
    /// Window/taskbar icon (the TTPlayer round logo, 32×32 RGBA).
    icon: egui::IconData,
    /// Which panels already received an explicit `ViewportCommand::Icon`
    /// (the builder icon gets dropped when glutin re-creates the window).
    icon_sent: [bool; 4],
    /// hwnd that already got a 32×32 `ICON_BIG` (re-applied if it changes).
    icon_big_hwnd: [isize; 4],
}

impl PlayerApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        audio_inputs: Vec<PathBuf>,
        skin_path: Option<PathBuf>,
    ) -> Self {
        install_chinese_font(&cc.egui_ctx);

        let (engine, engine_error) = match AudioEngine::new() {
            Ok(e) => (Some(e), String::new()),
            Err(e) => (None, e),
        };
        let playlist = collect_audio(&audio_inputs);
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
            show_tools: false,
            eq_enabled: false,
            eq_bands: [0.0; 10],
            eq_preamp: 0.0,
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
        // which panels are visible / volume) when present.
        app.load_layout();
        app.auto_load_lyric();
        // Auto-start the first track so the spectrum/position are live right
        // away (the CLI files are an explicit "play this" request).
        if !app.playlist.is_empty() {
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
    fn auto_load_lyric(&mut self) {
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

    fn pick_lyric(&mut self) {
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

    fn set_playlist(&mut self) {
        if let Some(e) = self.engine.as_mut() {
            e.set_playlist(self.playlist.clone());
        }
    }

    fn load_skin(&mut self, path: &PathBuf, ctx: &egui::Context) -> Result<(), String> {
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

        self.status = format!("Skin loaded: {} (by {})", skin.name, skin.author);
        self.loaded = Some(LoadedSkin {
            skin,
            background,
            controls,
            bg_size,
            scale: 1.0,
        });
        Ok(())
    }

    fn pick_skin(&mut self, ctx: &egui::Context) {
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

    fn add_files(&mut self, ctx: &egui::Context) {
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
    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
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
            self.status = "拖入的文件中没有可识别的音频".into();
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
    fn control_action(&mut self, tag: &str) {
        let Some(e) = self.engine.as_mut() else { return; };
        match tag.to_ascii_lowercase().as_str() {
            "play" => e.play(),
            "pause" => e.pause(),
            "stop" => e.stop(),
            "prev" | "previous" => {
                if let Err(err) = e.prev() { self.status = err; }
            }
            "next" => {
                if let Err(err) = e.next() { self.status = err; }
            }
            "mute" => {
                let v = if e.volume() > 0.0 { 0.0 } else { 1.0 };
                e.set_volume(v);
                self.volume = v;
            }
            _ => {}
        }
    }

    fn ui_skin(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(loaded) = self.loaded.as_mut() else { return; };
        let scale = loaded.scale;
        let size = loaded.bg_size * scale;
        let skin_name = loaded.skin.name.clone();
        // Snapshot everything we need so the closure does not borrow `self`.
        let bg_id = loaded.background.as_ref().map(|t| t.id());
        let controls: Vec<(String, Rect, Option<egui::TextureId>)> = loaded
            .controls
            .iter()
            .map(|(tag, r, tex)| (tag.clone(), *r, tex.as_ref().map(|t| t.id())))
            .collect();
        let mut scale_delta = 0.0f32;
        let mut click_action: Option<String> = None;

        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(format!("皮肤: {}  缩放 {:.0}%", skin_name, scale * 100.0));
                if ui.small_button("−").clicked() { scale_delta -= 0.1; }
                if ui.small_button("+").clicked() { scale_delta += 0.1; }
            });

            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
            let painter = ui.painter();

            if let Some(id) = bg_id {
                painter.image(
                    id,
                    rect,
                    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                painter.rect_filled(rect, 0.0, Color32::from_gray(40));
            }

            let response = ui.interact(rect, ui.id().with("skin_area"), egui::Sense::click());
            let click_pos = response.clicked().then(|| ctx.input(|i| i.pointer.interact_pos())).flatten();
            let hover_pos = if response.hovered() { ctx.input(|i| i.pointer.hover_pos()) } else { None };

            for (tag, ctrl_rect, tex) in &controls {
                let r = Rect::from_min_max(
                    rect.min + ctrl_rect.min.to_vec2() * scale,
                    rect.min + ctrl_rect.max.to_vec2() * scale,
                );
                if let Some(id) = tex {
                    painter.image(
                        *id,
                        r,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
                if is_action_tag(tag) {
                    if let Some(p) = click_pos {
                        if r.contains(p) {
                            click_action = Some(tag.clone());
                        }
                    }
                    if let Some(p) = hover_pos {
                        if r.contains(p) {
                            painter.rect_stroke(
                                r,
                                0.0,
                                (1.0, Color32::from_rgba_unmultiplied(255, 255, 0, 160)),
                                egui::StrokeKind::Middle,
                            );
                        }
                    }
                }
            }
        });

        // Apply deferred changes now that the borrow on self.loaded has ended.
        if let Some(loaded) = self.loaded.as_mut() {
            loaded.scale = (loaded.scale + scale_delta).clamp(0.4, 2.5);
        }
        if let Some(tag) = click_action {
            self.control_action(&tag);
        }
    }

    fn ui_default_controls(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("⏮ 上一首").clicked() {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.prev() { self.status = err; }
                }
            }
            let label = if self.engine.as_ref().map(|e| e.is_paused()).unwrap_or(true) {
                "▶ 播放"
            } else {
                "⏸ 暂停"
            };
            if ui.button(label).clicked() {
                if let Some(e) = self.engine.as_mut() { e.toggle(); }
            }
            if ui.button("⏹ 停止").clicked() {
                if let Some(e) = self.engine.as_mut() { e.stop(); }
            }
            if ui.button("⏭ 下一首").clicked() {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.next() { self.status = err; }
                }
            }
        });
    }

    fn ui_progress(&mut self, ui: &mut egui::Ui) {
        let Some(e) = self.engine.as_ref() else { return; };
        let dur = e.duration();
        let pos = e.position();
        let total_secs = dur.map(|d| d.as_secs_f32()).unwrap_or(0.0);
        let pos_secs = pos.as_secs_f32().min(total_secs);
        ui.horizontal(|ui| {
            ui.label(fmt_time(pos));
            let mut frac = if total_secs > 0.0 { pos_secs / total_secs } else { 0.0 };
            let slider = egui::Slider::new(&mut frac, 0.0..=1.0)
                .show_value(false);
            let resp = ui.add_enabled(dur.is_some(), slider);
            if resp.changed() {
                if let Some(e) = self.engine.as_mut() {
                    let target = Duration::from_secs_f32(frac * total_secs);
                    if let Err(err) = e.seek(target) { self.status = err; }
                }
            }
            ui.label(dur.map(fmt_time).unwrap_or_else(|| "--:--".into()));
        });
    }

    /// Lyrics window: current line highlighted, colored from the skin's
    /// Lyric.xml when available (TextColor / HilightColor / BkgndColor).
    fn ui_lyric(&mut self, ui: &mut egui::Ui) {
        let Some(l) = self.lyric.as_ref() else {
            ui.label("（无歌词 — 把同名 .lrc 放到音频旁边，或点“加载歌词”）");
            return;
        };
        if l.lines.is_empty() {
            ui.label("（歌词文件为空）");
            return;
        }

        // Resolve colors from the skin, with TTPlayer-like defaults.
        let style = self.loaded.as_ref().and_then(|ld| ld.skin.lyric.as_ref());
        let to_color = |hex: Option<&String>, fallback: Color32| -> Color32 {
            hex.and_then(|s| skin::parse_color(s))
                .map(|(r, g, b)| Color32::from_rgb(r, g, b))
                .unwrap_or(fallback)
        };
        let text_c = to_color(style.and_then(|s| s.text.as_ref()), Color32::from_gray(150));
        let hi_c = to_color(style.and_then(|s| s.hilight.as_ref()), Color32::from_rgb(255, 220, 80));
        let bg_c = to_color(style.and_then(|s| s.bkgnd.as_ref()), Color32::from_gray(30));

        let pos = self.engine.as_ref().map(|e| e.position()).unwrap_or(Duration::ZERO);
        let active = l.index_at(pos).unwrap_or(0);
        const CONTEXT: usize = 3; // lines shown above/below the active one
        let start = active.saturating_sub(CONTEXT);
        let end = (active + CONTEXT + 1).min(l.lines.len());

        egui::Frame::none()
            .fill(bg_c)
            .inner_margin(8.0)
            .rounding(4.0)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(meta) = &l.meta.title {
                        ui.label(egui::RichText::new(meta).color(hi_c).size(15.0).strong());
                    }
                    if let Some(artist) = &l.meta.artist {
                        ui.label(egui::RichText::new(artist).color(text_c).size(11.0));
                    }
                    ui.separator();
                    for i in start..end {
                        let is_active = i == active;
                        let text = if is_active {
                            egui::RichText::new(&l.lines[i].text)
                                .color(hi_c).size(18.0).strong()
                        } else {
                            egui::RichText::new(&l.lines[i].text)
                                .color(text_c).size(14.0)
                        };
                        ui.label(text);
                    }
                });
            });
    }

    fn ui_playlist(&mut self, ui: &mut egui::Ui) {
        if self.playlist.is_empty() {
            ui.label("播放列表为空 — 点击“添加音频”导入文件");
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, path) in self.playlist.iter().enumerate() {
                let is_current = self.engine.as_ref().and_then(|e| e.current_index()) == Some(i);
                let title = path.file_stem().map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string());
                let text = if is_current {
                    egui::RichText::new(format!("▶ {}", title)).color(Color32::from_rgb(90, 170, 255)).strong()
                } else {
                    egui::RichText::new(format!("   {}", title))
                };
                if ui.selectable_label(is_current, text).clicked() {
                    if let Some(e) = self.engine.as_mut() {
                        if let Err(err) = e.play_at(i) { self.status = err; }
                    }
                }
            }
        });
    }

    /// Equalizer panel: preamp + 10 bands with OFF/RESET/PRESETS, styled like
    /// TTPlayer. Gains are stored and shown; DSP wiring is a later step.
    fn ui_equalizer(&mut self, ui: &mut egui::Ui) {
        // Keep the 10 bands compact enough to fit the same width as the other
        // panels (~330pt). kHz shorthand labels, self-drawn sliders.
        ui.spacing_mut().item_spacing.x = 1.0;
        ui.horizontal(|ui| {
            let off = ui.selectable_label(!self.eq_enabled, "OFF");
            if off.clicked() { self.eq_enabled = false; }
            if ui.button("RESET").clicked() {
                self.eq_bands = [0.0; 10];
                self.eq_preamp = 0.0;
            }
            egui::ComboBox::from_label("")
                .selected_text("PRESETS")
                .show_ui(ui, |ui| {
                    let presets: [(&str, [f32; 10]); 3] = [
                        ("流行", [4.0, 3.0, 1.0, 0.0, -1.0, 0.0, 1.0, 2.0, 3.0, 4.0]),
                        ("摇滚", [6.0, 4.0, -1.0, -3.0, -2.0, 1.0, 4.0, 5.0, 5.0, 5.0]),
                        ("古典", [3.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 2.0]),
                    ];
                    for (name, bands) in presets {
                        if ui.selectable_label(false, name).clicked() {
                            self.eq_bands = bands;
                            self.eq_enabled = true;
                        }
                    }
                });
            if ui.selectable_label(self.eq_enabled, "ON").clicked() { self.eq_enabled = true; }
        });
        ui.separator();
        ui.add_enabled_ui(self.eq_enabled, |ui| {
            const EQ_H: f32 = 76.0;
            const BAND_W: f32 = 24.0;
            ui.horizontal(|ui| {
                // dB scale, painted so it lines up exactly with the rails.
                eq_scale_column(ui, BAND_W, EQ_H);
                // Preamp.
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    eq_slider(ui, &mut self.eq_preamp, BAND_W, EQ_H);
                    eq_caption(ui, BAND_W, "前级");
                });
                const FREQ: [&str; 10] = [
                    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
                ];
                for (i, band) in self.eq_bands.iter_mut().enumerate() {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        eq_slider(ui, band, BAND_W, EQ_H);
                        eq_caption(ui, BAND_W, FREQ[i]);
                    });
                }
            });
        });
        if !self.eq_enabled {
            ui.colored_label(Color32::from_gray(120), "均衡器已关闭 — 点 ON 启用");
        }
    }

    fn reset_layout(&mut self) {
        self.pending_cmds.extend(self.dock.reset());
    }

    /// Path of the persisted layout file, next to the executable.
    fn layout_path() -> Option<std::path::PathBuf> {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("tta-player-layout.json")))
    }

    /// Persist the current window layout so the next launch reopens exactly
    /// where the user left things.
    fn save_layout(&self) {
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
        });
        if let Ok(text) = serde_json::to_string(&data) {
            let _ = std::fs::write(path, text);
        }
    }

    /// Restore a layout saved by a previous run (no-op if absent/corrupt).
    fn load_layout(&mut self) {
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
        self.dock.restore(&pos, &docked);
        if let Some(e) = self.engine.as_mut() {
            e.set_volume(self.volume);
        }
        self.status = String::new();
    }

    /// Clip each panel's OS window to a rounded rectangle so the corners are
    /// genuinely transparent at the OS level (see the `win32` module docs).
    ///
    /// Every panel keeps its own rounded corners at all times — even when
    /// snapped flush against a neighbour (they then read as four rounded
    /// cards). egui paints the panel square; the region does all the rounding,
    /// so a facing pair of corner cuts just shows the desktop, never black.
    /// Only rebuilt when a panel's handle or size changes.
    #[cfg(target_os = "windows")]
    fn apply_rounded_regions(&mut self, ctx: &egui::Context) {
        // 1) Collect handles + rects for all panels.
        let mut win: [(win32::HWND, i32, i32, i32, i32); 4] =
            [(std::ptr::null_mut(), 0, 0, 0, 0); 4];
        for (i, title) in PANEL_TITLES.iter().enumerate() {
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
                unsafe {
                    win32::install_big_icon(hwnd);
                }
                self.icon_big_hwnd[i] = hwnd as isize;
            }
            // Kill the native caption bit so Windows never draws its own
            // light-blue title bar over ours (see `strip_native_caption`).
            // Cheap to check every frame, and it re-applies if winit/eframe
            // ever restores the style.
            if unsafe { win32::strip_native_caption(hwnd) } {
                self.win_rgn_cache[i] = (0, 0, 0);
            }
            // Child panels are part of the one app: keep them out of the
            // taskbar / Alt+Tab so only the main window shows up there.
            if i != dock::MAIN {
                unsafe {
                    win32::make_tool_window(hwnd);
                }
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
            unsafe {
                win32::make_tool_window(self.host_hwnd as win32::HWND);
            }
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn apply_rounded_regions(&mut self, _ctx: &egui::Context) {}

    /// Native-window title bar: draggable area + close button. Sending
    /// `StartDrag` while the pointer is held makes the OS window draggable even
    /// though it has no decorations.
    fn viewport_titlebar(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        title: &str,
        index: usize,
        show_flag: &mut bool,
    ) {
        let is_main = index == dock::MAIN;
        let vp = dock::viewport_id(index);
        // Only the main window has the TTPlayer logo, like the original.
        let logo_id = if is_main {
            self.logo.as_ref().map(|t| t.id())
        } else {
            None
        };
        // Current maximized state, to toggle 最大化/还原.
        let maximized = ctx.input(|i| {
            i.raw.viewports.get(&vp).and_then(|v| v.maximized).unwrap_or(false)
        });
        // Give the title bar its own brighter strip + separator line, so the
        // title text stands out instead of blending into the dark panel body.
        let bar_rect = Rect::from_min_size(
            egui::pos2(ui.max_rect().left(), ui.cursor().min.y),
            egui::vec2(ui.max_rect().width(), 22.0),
        );
        {
            let p = ui.painter();
            paint_vgrad(p, bar_rect, C_TITLE_TOP, C_TITLE_BOT);
            p.line_segment(
                [bar_rect.left_bottom(), bar_rect.right_bottom()],
                egui::Stroke::new(1.0, Color32::from_rgb(100, 122, 184)),
            );
        }
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let id = egui::Id::new(("titlebar_drag", index));
            let drag_resp = ui.interact(
                ui.available_rect_before_wrap(),
                id,
                egui::Sense::drag(),
            );
            if let Some(tex_id) = logo_id {
                ui.add(egui::Image::new((tex_id, Vec2::new(15.0, 15.0))));
            }
            ui.label(
                egui::RichText::new(title)
                    .strong()
                    .size(12.0)
                    .color(Color32::from_rgb(240, 244, 255)),
            );
            if is_main {
                // Unified group drag: move MAIN *and* every docked panel
                // ourselves with the same per-frame pointer delta. MAIN is NOT
                // handed to the OS window-drag, otherwise it would move
                // instantly while the children lag behind by a frame and the
                // stack would look like it is "chasing" the main window.
                if drag_resp.drag_started() {
                    self.group_drag = true;
                    self.drag_prev_ptr = None;
                }
                if self.group_drag {
                    let outer_min = ctx.input(|i| {
                        i.raw.viewports.get(&vp).and_then(|v| v.outer_rect).map(|r| r.min)
                    });
                    let local = ui.input(|i| i.pointer.interact_pos());
                    if let (Some(om), Some(lp)) = (outer_min, local) {
                        let g = egui::pos2(om.x + lp.x, om.y + lp.y);
                        if let Some(prev) = self.drag_prev_ptr {
                            let d = g - prev;
                            if d.length() > 0.01 {
                                let ppp = ctx.pixels_per_point();
                                let c = self.dock.translate_group(d, ppp);
                                // Apply right away (not via pending_cmds, which
                                // is drained at the *next* frame's start) to
                                // keep the group latency down to ~1 frame.
                                #[cfg(target_os = "windows")]
                                move_panels_win32(&c, ppp);
                                #[cfg(not(target_os = "windows"))]
                                dock::DockManager::apply_commands(ctx, &c);
                            }
                        }
                        self.drag_prev_ptr = Some(g);
                    }
                }
                // Stop *after* the final delta above so the release frame is
                // not lost (otherwise the stack lands a few px short).
                if drag_resp.drag_stopped() {
                    self.group_drag = false;
                    self.drag_prev_ptr = None;
                }
            } else if drag_resp.drag_started() && ui.input(|i| i.pointer.primary_down()) {
                ctx.send_viewport_cmd_to(vp, ViewportCommand::StartDrag);
            }
            // Right-aligned window controls, painted in exactly the same style
            // as the main window's trio (dark box + light edge + glyph).
            let bw = 20.0;
            let bh = 16.0;
            let bx = bar_rect.right() - 4.0 - bw;
            let by = bar_rect.center().y - bh * 0.5;
            let br = Rect::from_min_size(egui::pos2(bx, by), egui::vec2(bw, bh));
            let r = ui
                .interact(br, egui::Id::new(("child_close", index)), egui::Sense::click())
                .on_hover_text("关闭");
            let fill = if r.hovered() {
                Color32::from_rgb(64, 86, 150)
            } else {
                C_BTN_DARK
            };
            let p = ui.painter();
            p.rect_filled(br, 2.0, fill);
            p.rect_stroke(br, 2.0, egui::Stroke::new(1.0, C_BTN_EDGE), egui::StrokeKind::Inside);
            p.text(
                br.center(),
                egui::Align2::CENTER_CENTER,
                "×",
                egui::FontId::proportional(11.0),
                C_TEXT,
            );
            if r.clicked() {
                *show_flag = false;
            }
        });
    }

    /// Main player as an independent native window.
    fn show_main_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
        let mut show = true;
        let icon = self.icon.clone();
        // Only give the OS window a position when it is (re)created. Passing
        // one every frame makes eframe re-apply `OuterPosition` continuously
        // (fighting the dock and OS pixel rounding), which shows up as a
        // 1-4px jitter on the panels.
        let need_pos = !self.panel_created[dock::MAIN];
        let mut builder = egui::ViewportBuilder::default()
            .with_title("千千静听")
            .with_inner_size([360.0, 224.0])
            .with_min_inner_size([320.0, 200.0])
            .with_transparent(true)
            .with_icon(icon)
            .with_decorations(false);
        if need_pos {
            builder = builder.with_position(init);
        }
        ctx.show_viewport_immediate(
            dock::viewport_id(dock::MAIN),
            builder,
            |ctx, class| {
                if class != egui::ViewportClass::Immediate {
                    return;
                }
                // Fully self-drawn 1:1 main window: no frame margin, we paint
                // every pixel ourselves.
                egui::CentralPanel::default()
                    .frame(egui::Frame::new())
                    .show(ctx, |ui| {
                        self.handle_dropped_files(ctx);
                        self.ui_main(ctx, ui, &mut show);
                    });
            },
        );
        self.panel_created[dock::MAIN] = true;
        // Closing the main window exits the player, like the original — save
        // the layout first so the next launch reopens in the same place.
        if !show {
            self.save_layout();
            std::process::exit(0);
        }
    }

    /// 1:1 main window: title bar / info bar / (spectrum + status+volume+PL·EQ·LRC)
    /// / five round transport buttons.
    fn ui_main(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, show: &mut bool) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let full = ui.available_rect_before_wrap();
        let w = full.width();
        let title_h = 24.0;
        let info_h = 22.0;
        let prog_h = 14.0;
        let ctrl_h = 78.0;
        let mid_h = (full.height() - title_h - info_h - prog_h - ctrl_h).max(56.0);

        let title_rect = Rect::from_min_size(full.min, egui::vec2(w, title_h));
        let info_rect = Rect::from_min_size(title_rect.left_bottom(), egui::vec2(w, info_h));
        let mid_rect = Rect::from_min_size(info_rect.left_bottom(), egui::vec2(w, mid_h));
        let prog_rect = Rect::from_min_size(mid_rect.left_bottom(), egui::vec2(w, prog_h));
        let ctrl_rect = Rect::from_min_size(prog_rect.left_bottom(), egui::vec2(w, ctrl_h));

        // Background first.
        paint_vgrad(ui.painter(), full, C_BG_TOP, C_BG_BOT);

        self.paint_title(ui, ctx, title_rect, show);
        self.paint_info(ui, info_rect);
        self.paint_mid(ui, mid_rect);
        self.paint_progress(ui, prog_rect);
        self.paint_ctrl(ui, ctrl_rect);
    }

    /// Title bar: logo, name, and the three classic window buttons, plus the
    /// whole-group drag handler.
    fn paint_title(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect, show: &mut bool) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_TITLE_TOP, C_TITLE_BOT);
        p.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(1.0, Color32::from_rgb(70, 92, 150)),
        );

        if let Some(tex) = self.logo.as_ref() {
            let lr = Rect::from_center_size(
                egui::pos2(rect.left() + 13.0, rect.center().y),
                egui::vec2(16.0, 16.0),
            );
            p.image(
                tex.id(),
                lr,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        let tp = egui::pos2(rect.left() + 25.0, rect.center().y);
        p.text(
            tp + egui::vec2(1.0, 1.0),
            egui::Align2::LEFT_CENTER,
            "千千静听",
            egui::FontId::proportional(13.0),
            Color32::from_black_alpha(170),
        );
        p.text(tp, egui::Align2::LEFT_CENTER, "千千静听", egui::FontId::proportional(13.0), C_TEXT);

        let bw = 20.0;
        let bh = 16.0;
        let gap = 3.0;
        let right = rect.right() - 4.0;
        let by = rect.center().y - bh * 0.5;
        let xs = [
            right - 3.0 * bw - 2.0 * gap,
            right - 2.0 * bw - gap,
            right - bw,
        ];
        let syms = ["□", "—", "×"];
        let ids = ["max", "min", "close"];
        let vp = dock::viewport_id(dock::MAIN);
        let maximized = ctx.input(|i| {
            i.raw.viewports.get(&vp).and_then(|v| v.maximized).unwrap_or(false)
        });
        for i in 0..3 {
            let br = Rect::from_min_size(egui::pos2(xs[i], by), egui::vec2(bw, bh));
            let r = ui.interact(br, egui::Id::new(("mtb", ids[i])), egui::Sense::click());
            let fill = if r.hovered() {
                Color32::from_rgb(64, 86, 150)
            } else {
                C_BTN_DARK
            };
            p.rect_filled(br, 2.0, fill);
            p.rect_stroke(br, 2.0, egui::Stroke::new(1.0, C_BTN_EDGE), egui::StrokeKind::Inside);
            p.text(
                br.center(),
                egui::Align2::CENTER_CENTER,
                syms[i],
                egui::FontId::proportional(11.0),
                C_TEXT,
            );
            if r.clicked() {
                match i {
                    0 => {
                        ctx.send_viewport_cmd_to(vp, ViewportCommand::Maximized(!maximized));
                    }
                    1 => {
                        ctx.send_viewport_cmd_to(vp, ViewportCommand::Minimized(true));
                    }
                    _ => *show = false,
                }
            }
        }

        // Whole-group drag on the left part of the title bar.
        let drag_rect = Rect::from_min_max(rect.min, egui::pos2(xs[0] - 4.0, rect.bottom()));
        let dr = ui.interact(drag_rect, egui::Id::new("main_title_drag"), egui::Sense::drag());
        if dr.drag_started() {
            self.group_drag = true;
            self.drag_prev_ptr = None;
        }
        if self.group_drag {
            let outer_min = ctx.input(|i| {
                i.raw.viewports.get(&vp).and_then(|v| v.outer_rect).map(|r| r.min)
            });
            let local = ui.input(|i| i.pointer.interact_pos());
            if let (Some(om), Some(lp)) = (outer_min, local) {
                let g = egui::pos2(om.x + lp.x, om.y + lp.y);
                if let Some(prev) = self.drag_prev_ptr {
                    let d = g - prev;
                    if d.length() > 0.01 {
                        let ppp = ctx.pixels_per_point();
                        let c = self.dock.translate_group(d, ppp);
                        // Apply right away (not via pending_cmds, which is
                        // drained at the *next* frame's start) — and through
                        // SetWindowPos rather than the egui viewport-command
                        // pipeline, which defers child moves by a frame and
                        // made the docked panels visibly chase the main one.
                        #[cfg(target_os = "windows")]
                        move_panels_win32(&c, ppp);
                        #[cfg(not(target_os = "windows"))]
                        dock::DockManager::apply_commands(ctx, &c);
                        #[cfg(feature = "draglog")]
                        eprintln!(
                            "[drag] d=({:.1},{:.1}) cmds={}",
                            d.x, d.y, c.len()
                        );
                    }
                }
                self.drag_prev_ptr = Some(g);
            }
        }
        if dr.drag_stopped() {
            self.group_drag = false;
            self.drag_prev_ptr = None;
        }
    }

    /// Info bar: length on the left, elapsed time on the right.
    fn paint_info(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_INFO_TOP, C_INFO_BOT);
        p.line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(1.0, Color32::from_rgb(4, 6, 14)),
        );
        let (pos, dur) = match self.engine.as_ref() {
            Some(e) => (e.position(), e.duration()),
            None => (std::time::Duration::ZERO, None),
        };
        let len = dur.map(fmt_time).unwrap_or_else(|| "--:--".into());
        p.text(
            egui::pos2(rect.left() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            format!("长度: {}", len),
            egui::FontId::proportional(12.0),
            C_YELLOW,
        );
        p.text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            fmt_time(pos),
            egui::FontId::proportional(14.0),
            Color32::from_rgb(210, 220, 245),
        );
    }

    /// Seek bar, directly above the round transport buttons.
    fn paint_progress(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_CTRL_TOP, C_CTRL_BOT);
        let bar = Rect::from_min_size(
            egui::pos2(rect.left() + 12.0, rect.center().y - 2.5),
            egui::vec2((rect.width() - 24.0).max(20.0), 5.0),
        );
        p.rect_filled(bar, 2.5, Color32::from_rgb(8, 10, 24));
        let (pos, dur) = match self.engine.as_ref() {
            Some(e) => (e.position(), e.duration()),
            None => (std::time::Duration::ZERO, None),
        };
        let total = dur.map(|d| d.as_secs_f32()).unwrap_or(0.0);
        let cur = pos.as_secs_f32().min(total);
        let frac = if total > 0.0 { (cur / total).clamp(0.0, 1.0) } else { 0.0 };
        let fw = bar.width() * frac;
        if fw > 0.0 {
            p.rect_filled(
                Rect::from_min_size(bar.min, egui::vec2(fw, bar.height())),
                2.5,
                C_ACCENT,
            );
        }
        if dur.is_some() {
            p.circle_filled(egui::pos2(bar.left() + fw, bar.center().y), 4.5, C_TEXT);
            let resp = ui.interact(
                bar.expand2(egui::vec2(0.0, 6.0)),
                egui::Id::new("main_seek"),
                egui::Sense::click_and_drag(),
            );
            if resp.clicked() || resp.dragged() {
                if let Some(ip) = resp.interact_pointer_pos() {
                    let t = ((ip.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
                    if let Some(e) = self.engine.as_mut() {
                        let target = std::time::Duration::from_secs_f32(t * total);
                        if let Err(err) = e.seek(target) {
                            self.status = err;
                        }
                    }
                }
            }
        }
    }

    /// Middle band: spectrum on the left, status + volume + PL/EQ/LRC on right.
    fn paint_mid(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        let inner = rect.shrink(5.0);
        let spec_w = inner.width() * 0.60;
        let spec_rect = Rect::from_min_size(inner.min, egui::vec2(spec_w, inner.height()));
        let side_rect = Rect::from_min_max(
            egui::pos2(spec_rect.right() + 6.0, inner.top()),
            inner.right_bottom(),
        );

        // Context menus: spectrum → style picker, side panel → tools.
        // Registered BEFORE painting so the buttons drawn below stay on top.
        let spec_menu = ui.interact(spec_rect, egui::Id::new("spec_menu"), egui::Sense::click());
        let side_menu = ui.interact(side_rect, egui::Id::new("side_menu"), egui::Sense::click());

        // Spectrum box.
        p.rect_filled(spec_rect, 3.0, C_SPECTRUM_BG);
        p.rect_stroke(spec_rect, 3.0, egui::Stroke::new(1.0, Color32::from_rgb(40, 60, 48)), egui::StrokeKind::Inside);
        self.paint_spectrum(ui, spec_rect.shrink(2.0));

        // Right status panel.
        paint_vgrad(&p, side_rect, C_SIDE_TOP, C_SIDE_BOT);
        p.rect_stroke(side_rect, 3.0, egui::Stroke::new(1.0, Color32::from_rgb(80, 90, 150)), egui::StrokeKind::Inside);

        let playing = self.engine.as_ref().map(|e| !e.is_paused()).unwrap_or(false);
        // Same line as the original: "状态: 播放   立体声".
        p.text(
            egui::pos2(side_rect.left() + 8.0, side_rect.top() + 8.0),
            egui::Align2::LEFT_TOP,
            format!("状态: {}   立体声", if playing { "播放" } else { "暂停" }),
            egui::FontId::proportional(11.5),
            C_TEXT,
        );

        // Volume: little speaker + track + knob + value, vertically centred in
        // the space between the status line (above) and the PL/EQ/LRC buttons
        // (below).
        let band_top = side_rect.top() + 22.0; // below the status text
        let band_bottom = side_rect.bottom() - 26.0; // above the buttons
        let vol_y = ((band_top + band_bottom) * 0.5).max(band_top + 6.0);
        let spk_c = egui::pos2(side_rect.left() + 12.0, vol_y);
        p.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(spk_c.x - 5.0, spk_c.y - 3.0),
                egui::pos2(spk_c.x - 2.0, spk_c.y - 3.0),
                egui::pos2(spk_c.x + 2.0, spk_c.y - 7.0),
                egui::pos2(spk_c.x + 2.0, spk_c.y + 7.0),
                egui::pos2(spk_c.x - 2.0, spk_c.y + 3.0),
                egui::pos2(spk_c.x - 5.0, spk_c.y + 3.0),
            ],
            Color32::from_rgb(150, 170, 220),
            egui::Stroke::NONE,
        ));
        let track = Rect::from_min_size(
            egui::pos2(side_rect.left() + 22.0, vol_y - 2.0),
            egui::vec2(side_rect.width() - 52.0, 4.0),
        );
        p.rect_filled(track, 2.0, Color32::from_rgb(8, 10, 24));
        let fw = track.width() * self.volume;
        p.rect_filled(
            Rect::from_min_size(track.min, egui::vec2(fw, track.height())),
            2.0,
            C_ACCENT,
        );
        p.circle_filled(egui::pos2(track.left() + fw, track.center().y), 4.0, C_TEXT);
        p.text(
            egui::pos2(side_rect.right() - 6.0, vol_y),
            egui::Align2::RIGHT_CENTER,
            format!("{:.0}", self.volume * 100.0),
            egui::FontId::proportional(10.0),
            C_TEXT_DIM,
        );
        // Volume interaction.
        let vol_resp = ui.interact(
            track.expand2(egui::vec2(0.0, 6.0)),
            egui::Id::new("main_volume"),
            egui::Sense::click_and_drag(),
        );
        if vol_resp.dragged() || vol_resp.clicked() {
            if let Some(pos) = vol_resp.interact_pointer_pos() {
                let t = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
                self.volume = t;
                if let Some(e) = self.engine.as_mut() {
                    e.set_volume(t);
                }
            }
        }

        // PL / EQ / LRC buttons.
        let labels = ["PL", "EQ", "LRC"];
        let bw = (side_rect.width() - 16.0 - 8.0) / 3.0;
        let bh = 18.0;
        let by = side_rect.bottom() - bh - 8.0;
        for (i, label) in labels.iter().enumerate() {
            let br = Rect::from_min_size(
                egui::pos2(side_rect.left() + 8.0 + i as f32 * (bw + 4.0), by),
                egui::vec2(bw, bh),
            );
            let r = ui.interact(br, egui::Id::new(("main_toggle", i)), egui::Sense::click());
            let active = match i {
                0 => self.show_playlist,
                1 => self.show_equalizer,
                _ => self.show_lyric,
            };
            let fill = if active {
                Color32::from_rgb(52, 86, 158)
            } else if r.hovered() {
                Color32::from_rgb(40, 50, 88)
            } else {
                C_BTN_DARK
            };
            p.rect_filled(br, 2.0, fill);
            p.rect_stroke(br, 2.0, egui::Stroke::new(1.0, C_BTN_EDGE), egui::StrokeKind::Inside);
            p.text(
                br.center(),
                egui::Align2::CENTER_CENTER,
                *label,
                egui::FontId::proportional(10.0),
                if active { C_TEXT } else { C_TEXT_DIM },
            );
            if r.clicked() {
                match i {
                    0 => self.show_playlist = !self.show_playlist,
                    1 => self.show_equalizer = !self.show_equalizer,
                    _ => self.show_lyric = !self.show_lyric,
                }
            }
        }

        // Spectrum right-click: choose a visualisation style. The list is in a
        // scroll area because the main window is only 224pt tall — 12 menu
        // entries would otherwise be clipped away by the OS window region.
        spec_menu.context_menu(|ui| {
            ui.label(egui::RichText::new("频谱风格").strong());
            ui.separator();
            egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                for s in SPECTRUM_STYLES {
                    if ui.selectable_label(self.spec_style == s, s.label()).clicked() {
                        self.spec_style = s;
                        ui.close_menu();
                    }
                }
            });
        });

        // Side-panel right-click: tools.
        side_menu.context_menu(|ui| {
            let ctx = ui.ctx().clone();
            if ui.button("添加音频").clicked() {
                self.add_files(&ctx);
                ui.close_menu();
            }
            if ui.button("打开文件夹").clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    let mut files = collect_audio(&[dir]);
                    self.playlist.append(&mut files);
                    self.playlist.sort();
                    self.playlist.dedup();
                    self.set_playlist();
                }
                ui.close_menu();
            }
            if ui.button("加载皮肤 (.skn)").clicked() {
                self.pick_skin(&ctx);
                ui.close_menu();
            }
            if ui.button("加载歌词 (.lrc)").clicked() {
                self.pick_lyric();
                ui.close_menu();
            }
            if ui.button("重置布局").clicked() {
                self.reset_layout();
                ui.close_menu();
            }
        });
    }

    /// Fifth-band helper: largest bottom transport strip with 5 round buttons.
    fn paint_ctrl(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_CTRL_TOP, C_CTRL_BOT);
        p.line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(1.0, Color32::from_rgb(4, 6, 14)),
        );

        let playing = self.engine.as_ref().map(|e| !e.is_paused()).unwrap_or(false);
        let icons = [
            Icon::Stop,
            Icon::Prev,
            if playing { Icon::Pause } else { Icon::Play },
            Icon::Next,
            Icon::Eject,
        ];
        let cy = rect.center().y + 2.0;
        let spacing = 58.0;
        let cx0 = rect.center().x;
        for (i, icon) in icons.iter().enumerate() {
            let is_center = i == 2;
            let rad = if is_center { 21.0 } else { 16.0 };
            let br = Rect::from_center_size(
                egui::pos2(cx0 + (i as f32 - 2.0) * spacing, cy),
                egui::vec2(rad * 2.0, rad * 2.0),
            );
            let r = ui.interact(br, egui::Id::new(("main_btn", i)), egui::Sense::click());
            paint_round_button(&p, br, *icon, r.hovered(), is_center);
            if r.clicked() {
                match i {
                    0 => {
                        if let Some(e) = self.engine.as_mut() {
                            e.stop();
                        }
                    }
                    1 => {
                        if let Some(e) = self.engine.as_mut() {
                            if let Err(err) = e.prev() {
                                self.status = err;
                            }
                        }
                    }
                    2 => {
                        if let Some(e) = self.engine.as_mut() {
                            e.toggle();
                        }
                    }
                    3 => {
                        if let Some(e) = self.engine.as_mut() {
                            if let Err(err) = e.next() {
                                self.status = err;
                            }
                        }
                    }
                    _ => {
                        self.add_files(ui.ctx());
                    }
                }
            }
        }
    }

    /// Draw the FFT spectrum bars with smoothing.
    fn paint_spectrum(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let (samples, sr) = match self.engine.as_ref() {
            Some(e) => (e.spectrum_samples(1024), e.sample_rate()),
            None => (Vec::new(), 44100),
        };
        let target = compute_spectrum(&samples, sr, SPECTRUM_BARS);
        // Auto-gain: scale to the loudest band this frame so the spectrum fills
        // the box instead of hugging the left (voice/music energy is low-mid).
        let peak = target.iter().cloned().fold(0.0f32, f32::max);
        let gain = if peak > 0.02 { 1.0 / peak } else { 0.0 };
        for i in 0..SPECTRUM_BARS {
            let prev = self.spec_smooth[i];
            let t = (target[i] * gain).clamp(0.0, 1.0);
            // Fast attack, slow release, for a lively but non-jittery look.
            let a = if t > prev { 0.55 } else { 0.12 };
            self.spec_smooth[i] = prev + (t - prev) * a;
        }
        let p = ui.painter();
        let bar_w = rect.width() / SPECTRUM_BARS as f32;
        let bw = (bar_w - 1.0).max(1.0);
        let mag_at = |i: usize| self.spec_smooth[i].powf(0.65).clamp(0.0, 1.0);
        let y_at = |i: usize| rect.bottom() - rect.height() * 0.92 * mag_at(i);

        match self.spec_style {
            SpectrumStyle::Bars => {
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let x = rect.left() + i as f32 * bar_w;
                    let bar = Rect::from_min_max(
                        egui::pos2(x, y_at(i)),
                        egui::pos2(x + bw, rect.bottom()),
                    );
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = lerp_color(
                        Color32::from_rgb(70, 230, 120),
                        Color32::from_rgb(180, 255, 90),
                        t,
                    );
                    p.rect_filled(bar, 1.0, col);
                }
            }
            SpectrumStyle::Wave => {
                let mut pts = Vec::with_capacity(SPECTRUM_BARS);
                for i in 0..SPECTRUM_BARS {
                    pts.push(egui::pos2(rect.left() + (i as f32 + 0.5) * bar_w, y_at(i)));
                }
                // Soft outer glow + crisp core, reads like a lightning trace.
                p.add(egui::Shape::line(
                    pts.clone(),
                    egui::Stroke::new(4.0, Color32::from_rgba_unmultiplied(80, 240, 120, 55)),
                ));
                p.add(egui::Shape::line(
                    pts,
                    egui::Stroke::new(1.6, Color32::from_rgb(165, 255, 175)),
                ));
            }
            SpectrumStyle::Fill => {
                for i in 0..SPECTRUM_BARS {
                    let x = rect.left() + i as f32 * bar_w;
                    let bar = Rect::from_min_max(
                        egui::pos2(x, y_at(i)),
                        egui::pos2(x + bw, rect.bottom()),
                    );
                    p.rect_filled(bar, 0.0, Color32::from_rgba_unmultiplied(70, 220, 120, 120));
                }
                let mut pts = Vec::with_capacity(SPECTRUM_BARS);
                for i in 0..SPECTRUM_BARS {
                    pts.push(egui::pos2(rect.left() + (i as f32 + 0.5) * bar_w, y_at(i)));
                }
                p.add(egui::Shape::line(
                    pts,
                    egui::Stroke::new(1.2, Color32::from_rgb(175, 255, 185)),
                ));
            }
            SpectrumStyle::Dots => {
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    let rr = 1.2 + 2.4 * m;
                    p.circle_filled(
                        egui::pos2(rect.left() + (i as f32 + 0.5) * bar_w, y_at(i)),
                        rr,
                        Color32::from_rgb(120, 245, 140),
                    );
                }
            }
            // cava `mirror = 1`: each bar grows from the vertical centre in
            // both directions, symmetric like a heartbeat.
            SpectrumStyle::Mirror => {
                let cy = rect.center().y;
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let hh = rect.height() * 0.46 * m;
                    let x = rect.left() + i as f32 * bar_w;
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = lerp_color(
                        Color32::from_rgb(70, 230, 120),
                        Color32::from_rgb(180, 255, 90),
                        t,
                    );
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, cy - hh),
                            egui::pos2(x + bw, cy + hh),
                        ),
                        1.0,
                        col,
                    );
                }
            }
            // Winamp-classic bars: solid bars + a bright cap that holds the
            // recent peak and falls slowly.
            SpectrumStyle::Peaks => {
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    let x = rect.left() + i as f32 * bar_w;
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = lerp_color(
                        Color32::from_rgb(70, 230, 120),
                        Color32::from_rgb(180, 255, 90),
                        t,
                    );
                    if m > 0.01 {
                        let bar = Rect::from_min_max(
                            egui::pos2(x, y_at(i)),
                            egui::pos2(x + bw, rect.bottom()),
                        );
                        p.rect_filled(bar, 1.0, col);
                    }
                    // Peak hold: rise instantly, fall slowly.
                    let peak = self.spec_peaks[i];
                    let new_peak = if m > peak { m } else { peak - 0.006 };
                    self.spec_peaks[i] = new_peak.clamp(0.0, 1.0);
                    let py = rect.bottom() - rect.height() * 0.92 * self.spec_peaks[i];
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, py - 2.0),
                            egui::pos2(x + bw, py),
                        ),
                        1.0,
                        Color32::from_rgb(230, 245, 200),
                    );
                }
            }
            // cavibe "blocks": each bar is a stack of LED segments that light
            // from the bottom, like classic hi-fi equipment.
            SpectrumStyle::Blocks => {
                const SEG: f32 = 6.0;
                let gap = 1.5;
                let rows = ((rect.height() * 0.92) / (SEG + gap)).floor().max(1.0);
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    let lit = (m * rows).round();
                    let x = rect.left() + i as f32 * bar_w;
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    for r in 0..(rows as i32) {
                        let lit_now = (r as f32) < lit;
                        let ry = rect.bottom() - (r as f32 + 1.0) * (SEG + gap) + gap;
                        let col = if lit_now {
                            let rt = (r as f32 / rows) + t * 0.3;
                            lerp_color(
                                Color32::from_rgb(80, 235, 130),
                                Color32::from_rgb(255, 170, 60),
                                rt.clamp(0.0, 1.0),
                            )
                        } else {
                            Color32::from_rgb(28, 40, 34)
                        };
                        p.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(x, ry),
                                egui::pos2(x + bw, ry + SEG),
                            ),
                            1.0,
                            col,
                        );
                    }
                }
            }
            // Oscilloscope (cavibe / Winamp style): the raw time-domain
            // waveform instead of the FFT spectrum. Auto-gained like cava's
            // `autosens`, otherwise quiet narration renders as a flat line.
            SpectrumStyle::Scope => {
                let n = samples.len();
                if n > 2 {
                    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                    let gain = if peak > 0.01 { 1.0 / peak } else { 0.0 };
                    let pts: Vec<egui::Pos2> = (0..rect.width() as usize)
                        .step_by(2)
                        .map(|px| {
                            let idx = (px * n) / rect.width() as usize;
                            let s = (samples[idx.min(n - 1)] * gain).clamp(-1.0, 1.0);
                            egui::pos2(
                                rect.left() + px as f32,
                                rect.center().y - s * rect.height() * 0.45,
                            )
                        })
                        .collect();
                    p.add(egui::Shape::line(
                        pts.clone(),
                        egui::Stroke::new(3.5, Color32::from_rgba_unmultiplied(80, 240, 120, 60)),
                    ));
                    p.add(egui::Shape::line(
                        pts,
                        egui::Stroke::new(1.4, Color32::from_rgb(150, 250, 160)),
                    ));
                }
            }
            // cava "fire": bars in a flame gradient (red → orange → yellow by
            // height) with a warm under-glow at the base.
            SpectrumStyle::Fire => {
                let fire = |h: f32| {
                    // h: 0 = base (deep red), 1 = tip (bright yellow-white).
                    let h = h.clamp(0.0, 1.0);
                    if h < 0.5 {
                        lerp_color(
                            Color32::from_rgb(150, 20, 10),
                            Color32::from_rgb(255, 120, 0),
                            h * 2.0,
                        )
                    } else {
                        lerp_color(
                            Color32::from_rgb(255, 120, 0),
                            Color32::from_rgb(255, 235, 140),
                            (h - 0.5) * 2.0,
                        )
                    }
                };
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let x = rect.left() + i as f32 * bar_w;
                    let top = y_at(i);
                    let bar = Rect::from_min_max(
                        egui::pos2(x, top),
                        egui::pos2(x + bw, rect.bottom()),
                    );
                    // Warm under-glow at the base (flickers via the LCG).
                    self.spec_seed = self
                        .spec_seed
                        .wrapping_mul(1664525)
                        .wrapping_add(1013904223);
                    let flick = 40.0 + (self.spec_seed >> 24) as f32 * 40.0 / 255.0;
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x - 1.5, rect.bottom() - 10.0),
                            egui::pos2(x + bw + 1.5, rect.bottom()),
                        ),
                        3.0,
                        Color32::from_rgba_unmultiplied(255, 110, 20, flick as u8),
                    );
                    // Body: gradient from base to tip.
                    let steps = 10;
                    let bh = rect.bottom() - top;
                    for k in 0..steps {
                        let t0 = k as f32 / steps as f32;
                        let t1 = (k + 1) as f32 / steps as f32;
                        let y0 = rect.bottom() - bh * t1;
                        let y1 = rect.bottom() - bh * t0;
                        p.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(x, y0 - 0.5),
                                egui::pos2(x + bw, y1 + 0.5),
                            ),
                            0.0,
                            fire(t0),
                        );
                    }
                }
            }
            // Neon: cyan→magenta bars drawn as multi-pass glow + bright core.
            SpectrumStyle::Neon => {
                let neon = |t: f32| {
                    lerp_color(
                        Color32::from_rgb(0, 220, 255),
                        Color32::from_rgb(255, 60, 220),
                        t.clamp(0.0, 1.0),
                    )
                };
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = neon(t);
                    let x = rect.left() + i as f32 * bar_w;
                    let top = y_at(i);
                    // Glow passes: progressively wider, fainter rects.
                    for (extra, alpha) in [(5.0, 26u8), (3.0, 48), (1.5, 80)] {
                        p.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(x - extra, top - extra),
                                egui::pos2(x + bw + extra, rect.bottom()),
                            ),
                            3.0,
                            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha),
                        );
                    }
                    // Crisp core.
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, top),
                            egui::pos2(x + bw, rect.bottom()),
                        ),
                        1.0,
                        col,
                    );
                    // Hot white cap.
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, top),
                            egui::pos2(x + bw, top + 2.0),
                        ),
                        1.0,
                        Color32::from_rgb(235, 250, 255),
                    );
                }
            }
            // cavibe "radial": spectrum spokes around a centre circle.
            SpectrumStyle::Radial => {
                let c = rect.center();
                let base = rect.height().min(rect.width()) * 0.12;
                let max_len = rect.height().min(rect.width()) * 0.38;
                let n = SPECTRUM_BARS;
                for i in 0..n {
                    let m = mag_at(i);
                    let ang = (i as f32 / n as f32) * std::f32::consts::TAU
                        - std::f32::consts::FRAC_PI_2;
                    let dir = egui::vec2(ang.cos(), ang.sin());
                    let col = rainbow(i as f32 / n as f32);
                    let w = 2.0 + m * 1.5;
                    p.add(egui::Shape::line_segment(
                        [
                            c + dir * base,
                            c + dir * (base + max_len * (0.06 + 0.94 * m)),
                        ],
                        egui::Stroke::new(w, col),
                    ));
                }
                p.circle_filled(c, base * 0.9, Color32::from_rgb(14, 18, 28));
                p.circle_stroke(c, base * 0.9, egui::Stroke::new(1.0, Color32::from_rgb(90, 220, 160)));
            }
            // Embers: dim base bars + glowing sparks that rise from hot bar
            // tops and fade out.
            SpectrumStyle::Particles => {
                // Dim base bars so the box is never empty.
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.02 {
                        continue;
                    }
                    let x = rect.left() + i as f32 * bar_w;
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, y_at(i)),
                            egui::pos2(x + bw, rect.bottom()),
                        ),
                        1.0,
                        Color32::from_rgba_unmultiplied(70, 200, 120, 70),
                    );
                }
                // Spawn embers on hot bars (cap total count).
                if self.spec_particles.len() < 150 {
                    for i in 0..SPECTRUM_BARS {
                        let m = mag_at(i);
                        self.spec_seed = self
                            .spec_seed
                            .wrapping_mul(1664525)
                            .wrapping_add(1013904223);
                        let r0 = (self.spec_seed >> 8) as f32 / 16_777_216.0;
                        let r1 = (self.spec_seed >> 16) as f32 / 16_777_216.0;
                        if m > 0.45 && r0 < 0.35 {
                            self.spec_particles.push(SpecParticle {
                                x: rect.left() + (i as f32 + 0.5) * bar_w,
                                y: y_at(i),
                                vx: (r1 - 0.5) * 0.7,
                                vy: -(0.5 + m * 1.4),
                                life: 1.0,
                                hue: i as f32 / SPECTRUM_BARS as f32,
                            });
                            if self.spec_particles.len() >= 150 {
                                break;
                            }
                        }
                    }
                }
                // Update + draw.
                let mut alive = Vec::with_capacity(self.spec_particles.len());
                for pt in self.spec_particles.drain(..) {
                    let life = pt.life - 0.018;
                    if life <= 0.0 {
                        continue;
                    }
                    let pt = SpecParticle {
                        y: pt.y + pt.vy,
                        x: (pt.x + pt.vx).clamp(rect.left(), rect.right()),
                        vy: pt.vy - 0.008, // slight buoyancy loss
                        life,
                        ..pt
                    };
                    let col = lerp_color(
                        Color32::from_rgb(255, 200, 90),
                        Color32::from_rgb(120, 245, 140),
                        pt.hue,
                    );
                    p.circle_filled(
                        egui::pos2(pt.x, pt.y),
                        1.0 + 1.6 * life,
                        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), (life * 220.0) as u8),
                    );
                    alive.push(pt);
                }
                self.spec_particles = alive;
            }
        }
    }

    /// Playlist as an independent native window.
    fn show_playlist_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
        let mut show = true;
        let on_top = self.playlist_on_top;
        let level = if on_top {
            egui::viewport::WindowLevel::AlwaysOnTop
        } else {
            egui::viewport::WindowLevel::Normal
        };
        let need_pos = !self.panel_created[dock::PLAYLIST];
        let mut builder = egui::ViewportBuilder::default()
            .with_title("播放列表")
            .with_inner_size([360.0, 300.0])
            .with_min_inner_size([240.0, 160.0])
            .with_window_level(level)
            .with_transparent(true)
            .with_decorations(false);
        if need_pos {
            builder = builder.with_position(init);
        }
        ctx.show_viewport_immediate(
            dock::viewport_id(dock::PLAYLIST),
            builder,
            |ctx, class| {
                if class != egui::ViewportClass::Immediate { return; }
                self.handle_dropped_files(ctx);
                let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());
                egui::CentralPanel::default().frame(panel_frame(ctx)).show(ctx, |ui| {
                    self.viewport_titlebar(ctx, ui, "播放列表", dock::PLAYLIST, &mut show);
                    if hovering {
                        ui.colored_label(
                            Color32::from_rgb(120, 230, 150),
                            "松开鼠标即可添加并播放",
                        );
                    }
                    ui.horizontal(|ui| {
                        if ui.button("+").on_hover_text("添加文件").clicked() {
                            self.add_files(ctx);
                        }
                        if ui.button("−").on_hover_text("清空列表").clicked() {
                            self.playlist.clear();
                            self.set_playlist();
                        }
                        if ui.button("排序").on_hover_text("排序去重").clicked() {
                            self.playlist.sort();
                            self.playlist.dedup();
                            self.set_playlist();
                        }
                        // Pin (always-on-top) toggle, like the original 图钉.
                        if ui.selectable_label(on_top, "置顶").on_hover_text("窗口置顶").clicked() {
                            self.playlist_on_top = !self.playlist_on_top;
                            let lv = if self.playlist_on_top {
                                egui::viewport::WindowLevel::AlwaysOnTop
                            } else {
                                egui::viewport::WindowLevel::Normal
                            };
                            ctx.send_viewport_cmd_to(
                                dock::viewport_id(dock::PLAYLIST),
                                ViewportCommand::WindowLevel(lv),
                            );
                        }
                        ui.label(egui::RichText::new(format!("{} 首", self.playlist.len())).small());
                    });
                    ui.separator();
                    self.ui_playlist(ui);
                });
            },
        );
        self.panel_created[dock::PLAYLIST] = true;
        if !show { self.show_playlist = false; }
    }

    /// Lyrics as an independent native window.
    fn show_lyric_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
        let mut show = true;
        let need_pos = !self.panel_created[dock::LYRIC];
        let mut builder = egui::ViewportBuilder::default()
            .with_title("歌词秀")
            .with_inner_size([360.0, 180.0])
            .with_min_inner_size([240.0, 120.0])
            .with_transparent(true)
            .with_decorations(false);
        if need_pos {
            builder = builder.with_position(init);
        }
        ctx.show_viewport_immediate(
            dock::viewport_id(dock::LYRIC),
            builder,
            |ctx, class| {
                if class != egui::ViewportClass::Immediate { return; }
                egui::CentralPanel::default().frame(panel_frame(ctx)).show(ctx, |ui| {
                    self.viewport_titlebar(ctx, ui, "歌词秀", dock::LYRIC, &mut show);
                    ui.horizontal(|ui| {
                        if !self.lyric_status.is_empty() {
                            ui.label(egui::RichText::new(&self.lyric_status).small().color(Color32::from_gray(140)));
                        }
                    });
                    ui.separator();
                    self.ui_lyric(ui);
                });
            },
        );
        self.panel_created[dock::LYRIC] = true;
        if !show { self.show_lyric = false; }
    }

    /// Equalizer as an independent native window (locked to panel width).
    fn show_equalizer_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
        let mut show = true;
        let need_pos = !self.panel_created[dock::EQUALIZER];
        let mut builder = egui::ViewportBuilder::default()
            .with_title("均衡器")
            .with_inner_size([360.0, 220.0])
            .with_min_inner_size([280.0, 160.0])
            .with_max_inner_size([360.0, 1000.0])
            .with_transparent(true)
            .with_decorations(false);
        if need_pos {
            builder = builder.with_position(init);
        }
        ctx.show_viewport_immediate(
            dock::viewport_id(dock::EQUALIZER),
            builder,
            |ctx, class| {
                if class != egui::ViewportClass::Immediate { return; }
                egui::CentralPanel::default().frame(panel_frame(ctx)).show(ctx, |ui| {
                    self.viewport_titlebar(ctx, ui, "均衡器", dock::EQUALIZER, &mut show);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("10 段 / 12dB")
                            .small().color(Color32::from_gray(120)));
                    });
                    self.ui_equalizer(ui);
                });
            },
        );
        self.panel_created[dock::EQUALIZER] = true;
        if !show { self.show_equalizer = false; }
    }
}

impl eframe::App for PlayerApp {
    /// Fully transparent host so only the four floating panels are visible —
    /// there is no outer container rectangle, matching the original player.
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Auto-advance when the current track finishes.
        if let Some(e) = self.engine.as_mut() {
            if e.is_finished() {
                let _ = e.next();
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
            if main_min != self.panels_hidden_for_min || main_min {
                let titles: [(usize, &str, bool); 3] = [
                    (dock::PLAYLIST, "播放列表", self.show_playlist),
                    (dock::LYRIC, "歌词秀", self.show_lyric),
                    (dock::EQUALIZER, "均衡器", self.show_equalizer),
                ];
                for (_, title, show) in titles {
                    if !show {
                        continue;
                    }
                    let hwnd = unsafe { win32::find_panel(title) };
                    if !hwnd.is_null() {
                        unsafe { win32::set_window_shown(hwnd, !main_min) };
                    }
                }
                self.panels_hidden_for_min = main_min;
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
        }

        // Round the OS windows (corners become truly see-through).
        self.apply_rounded_regions(ctx);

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

#[allow(dead_code)]
fn _arc_marker(_a: &Arc<()>) {}

// ---- 1:1 main-window look: palette, gradients, round buttons, spectrum ----

const SPECTRUM_BARS: usize = 48;

const C_TITLE_TOP: Color32 = Color32::from_rgb(52, 60, 104);
const C_TITLE_BOT: Color32 = Color32::from_rgb(26, 30, 60);
const C_BG_TOP: Color32 = Color32::from_rgb(30, 34, 62);
const C_BG_BOT: Color32 = Color32::from_rgb(12, 14, 30);
const C_INFO_TOP: Color32 = Color32::from_rgb(8, 10, 22);
const C_INFO_BOT: Color32 = Color32::from_rgb(20, 24, 46);
const C_SPECTRUM_BG: Color32 = Color32::from_rgb(6, 10, 12);
const C_SIDE_TOP: Color32 = Color32::from_rgb(34, 34, 74);
const C_SIDE_BOT: Color32 = Color32::from_rgb(18, 18, 44);
const C_TEXT: Color32 = Color32::from_rgb(226, 232, 248);
const C_TEXT_DIM: Color32 = Color32::from_rgb(150, 162, 196);
const C_YELLOW: Color32 = Color32::from_rgb(255, 236, 160);
const C_ACCENT: Color32 = Color32::from_rgb(96, 148, 240);
const C_BTN_DARK: Color32 = Color32::from_rgb(20, 24, 48);
const C_BTN_EDGE: Color32 = Color32::from_rgb(96, 116, 180);
const C_CTRL_TOP: Color32 = Color32::from_rgb(28, 32, 62);
const C_CTRL_BOT: Color32 = Color32::from_rgb(12, 14, 32);

#[derive(Clone, Copy)]
enum Icon {
    Stop,
    Prev,
    Play,
    Pause,
    Next,
    Eject,
}

/// Spectrum visualisation styles, switchable by right-clicking the spectrum.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SpectrumStyle {
    Bars,
    Wave,
    Fill,
    Dots,
    /// cava `mirror = 1`: bars grow from the vertical centre in both
    /// directions.
    Mirror,
    /// Winamp-classic bars with a slowly falling peak-hold cap.
    Peaks,
    /// cavibe "blocks": LED-segment stacked blocks.
    Blocks,
    /// cavibe / Winamp oscilloscope: the raw waveform, not FFT.
    Scope,
    /// cava "fire" palette: bars in a red→orange→yellow flame gradient.
    Fire,
    /// Neon glow: cyan→magenta bars with a multi-pass outer glow.
    Neon,
    /// cavibe "radial": spectrum spokes around a centre circle.
    Radial,
    /// Embers floating up from the bar tops.
    Particles,
}

impl SpectrumStyle {
    fn label(self) -> &'static str {
        match self {
            SpectrumStyle::Bars => "柱状",
            SpectrumStyle::Wave => "波形",
            SpectrumStyle::Fill => "填充",
            SpectrumStyle::Dots => "点阵",
            SpectrumStyle::Mirror => "镜像",
            SpectrumStyle::Peaks => "峰值",
            SpectrumStyle::Blocks => "块状",
            SpectrumStyle::Scope => "示波器",
            SpectrumStyle::Fire => "火焰",
            SpectrumStyle::Neon => "霓虹",
            SpectrumStyle::Radial => "径向",
            SpectrumStyle::Particles => "粒子",
        }
    }

    fn from_label(label: &str) -> Option<Self> {
        SPECTRUM_STYLES.iter().copied().find(|s| s.label() == label)
    }
}

/// All styles in menu order.
const SPECTRUM_STYLES: [SpectrumStyle; 12] = [
    SpectrumStyle::Bars,
    SpectrumStyle::Wave,
    SpectrumStyle::Fill,
    SpectrumStyle::Dots,
    SpectrumStyle::Mirror,
    SpectrumStyle::Peaks,
    SpectrumStyle::Blocks,
    SpectrumStyle::Scope,
    SpectrumStyle::Fire,
    SpectrumStyle::Neon,
    SpectrumStyle::Radial,
    SpectrumStyle::Particles,
];

/// A floating ember for the `Particles` style.
#[derive(Clone, Copy)]
struct SpecParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    /// Remaining life, 1.0 → 0.0 (drives both alpha and size).
    life: f32,
    hue: f32,
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Full-spectrum hue sweep, used by the radial style.
fn rainbow(t: f32) -> Color32 {
    let t = (t - t.floor()).clamp(0.0, 1.0) * 6.0;
    let seg = t as usize % 6;
    let f = t - t.floor();
    let (r, g, b) = match seg {
        0 => (255, (255.0 * f) as u8, 0),
        1 => ((255.0 * (1.0 - f)) as u8, 255, 0),
        2 => (0, 255, (255.0 * f) as u8),
        3 => (0, (255.0 * (1.0 - f)) as u8, 255),
        4 => ((255.0 * f) as u8, 0, 255),
        _ => (255, 0, (255.0 * (1.0 - f)) as u8),
    };
    Color32::from_rgb(r, g, b)
}

/// Vertical gradient via thin stacked rects.
fn paint_vgrad(p: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    const N: usize = 28;
    for i in 0..N {
        let t0 = i as f32 / N as f32;
        let t1 = (i + 1) as f32 / N as f32;
        let y0 = rect.top() + rect.height() * t0;
        let y1 = rect.top() + rect.height() * t1;
        let c = lerp_color(top, bottom, (t0 + t1) * 0.5);
        p.rect_filled(
            Rect::from_min_max(egui::pos2(rect.left(), y0), egui::pos2(rect.right(), y1 + 0.5)),
            0.0,
            c,
        );
    }
}

fn paint_icon(p: &egui::Painter, c: egui::Pos2, icon: Icon, col: Color32, s: f32) {
    let tri = |pts: Vec<egui::Pos2>| {
        p.add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
    };
    match icon {
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(s * 0.85)), 1.0, col);
        }
        Icon::Play => tri(vec![
            egui::pos2(c.x - s * 0.32, c.y - s * 0.55),
            egui::pos2(c.x - s * 0.32, c.y + s * 0.55),
            egui::pos2(c.x + s * 0.55, c.y),
        ]),
        Icon::Pause => {
            let bw = s * 0.2;
            p.rect_filled(
                Rect::from_center_size(c - egui::vec2(s * 0.22, 0.0), egui::vec2(bw, s * 1.05)),
                1.0,
                col,
            );
            p.rect_filled(
                Rect::from_center_size(c + egui::vec2(s * 0.22, 0.0), egui::vec2(bw, s * 1.05)),
                1.0,
                col,
            );
        }
        Icon::Prev => {
            p.rect_filled(
                Rect::from_center_size(
                    egui::pos2(c.x - s * 0.55, c.y),
                    egui::vec2(s * 0.16, s * 1.0),
                ),
                0.0,
                col,
            );
            tri(vec![
                egui::pos2(c.x - s * 0.42, c.y),
                egui::pos2(c.x - s * 0.02, c.y - s * 0.5),
                egui::pos2(c.x - s * 0.02, c.y + s * 0.5),
            ]);
            tri(vec![
                egui::pos2(c.x + s * 0.12, c.y),
                egui::pos2(c.x + s * 0.52, c.y - s * 0.5),
                egui::pos2(c.x + s * 0.52, c.y + s * 0.5),
            ]);
        }
        Icon::Next => {
            p.rect_filled(
                Rect::from_center_size(
                    egui::pos2(c.x + s * 0.55, c.y),
                    egui::vec2(s * 0.16, s * 1.0),
                ),
                0.0,
                col,
            );
            tri(vec![
                egui::pos2(c.x + s * 0.42, c.y),
                egui::pos2(c.x + s * 0.02, c.y - s * 0.5),
                egui::pos2(c.x + s * 0.02, c.y + s * 0.5),
            ]);
            tri(vec![
                egui::pos2(c.x - s * 0.12, c.y),
                egui::pos2(c.x - s * 0.52, c.y - s * 0.5),
                egui::pos2(c.x - s * 0.52, c.y + s * 0.5),
            ]);
        }
        Icon::Eject => {
            tri(vec![
                egui::pos2(c.x, c.y - s * 0.5),
                egui::pos2(c.x - s * 0.55, c.y + s * 0.18),
                egui::pos2(c.x + s * 0.55, c.y + s * 0.18),
            ]);
            p.rect_filled(
                Rect::from_min_max(
                    egui::pos2(c.x - s * 0.55, c.y + s * 0.32),
                    egui::pos2(c.x + s * 0.55, c.y + s * 0.5),
                ),
                0.0,
                col,
            );
        }
    }
}

/// Glossy round transport button: radial-ish gradient + top highlight + icon.
fn paint_round_button(p: &egui::Painter, rect: Rect, icon: Icon, hovered: bool, big: bool) {
    let c = rect.center();
    let rad = rect.width() * 0.5;
    p.circle_filled(c + egui::vec2(1.0, 2.0), rad, Color32::from_black_alpha(120));
    let edge = Color32::from_rgb(22, 28, 58);
    let center = if hovered {
        Color32::from_rgb(110, 150, 232)
    } else {
        Color32::from_rgb(78, 108, 190)
    };
    const N: usize = 16;
    for k in 0..N {
        let t = k as f32 / (N - 1) as f32;
        let rr = rad * (1.0 - t * 0.94);
        p.circle_filled(c, rr, lerp_color(edge, center, t));
    }
    // Rim.
    p.circle_stroke(c, rad, egui::Stroke::new(1.0, Color32::from_rgb(120, 145, 210)));
    paint_icon(p, c, icon, C_TEXT, if big { 15.0 } else { 11.0 });
}

/// Windowed FFT → log-spaced bar magnitudes (0..1).
fn compute_spectrum(samples: &[f32], sample_rate: u32, bars: usize) -> Vec<f32> {
    let n = 1024usize;
    let mut out = vec![0.0f32; bars];
    if samples.len() < n {
        return out;
    }
    let start = samples.len() - n;
    let mut buf: Vec<Complex<f32>> = samples[start..]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
            Complex::new(*s * w, 0.0)
        })
        .collect();
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(n);
    fft.process(&mut buf);
    let half = n / 2;
    let f_lo = 40.0f32;
    let f_hi = 16000.0f32;
    let ratio = f_hi / f_lo;
    for b in 0..bars {
        let f0 = f_lo * ratio.powf(b as f32 / bars as f32);
        let f1 = f_lo * ratio.powf((b + 1) as f32 / bars as f32);
        let i0 = (((f0 / sample_rate as f32) * n as f32) as usize).min(half.saturating_sub(1));
        let i1 = ((((f1 / sample_rate as f32) * n as f32).ceil()) as usize)
            .max(i0 + 1)
            .min(half);
        let mut peak = 0.0f32;
        for k in i0..i1 {
            peak = peak.max(buf[k].norm());
        }
        out[b] = (peak / (n as f32 * 0.22)).clamp(0.0, 1.0);
    }
    out
}

// ---- Self-drawn equalizer widgets (rail + round handle, TTPlayer-style) ----

/// Caption under an EQ slider, centered in the band column.
fn eq_caption(ui: &mut egui::Ui, width: f32, text: &str) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 11.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.label(egui::RichText::new(text).size(8.5).color(Color32::from_gray(180)));
        },
    );
}

/// Left-hand dB scale, painted so it lines up with the slider rails.
fn eq_scale_column(ui: &mut egui::Ui, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let r = 7.0; // handle radius used by eq_slider
    let top = rect.top() + r;
    let bot = rect.bottom() - r;
    let c = Color32::from_gray(130);
    let font = egui::FontId::proportional(8.5);
    let p = ui.painter();
    p.text(egui::pos2(rect.right() - 2.0, top), egui::Align2::RIGHT_TOP, "+12", font.clone(), c);
    p.text(egui::pos2(rect.right() - 2.0, rect.center().y), egui::Align2::RIGHT_CENTER, "0", font.clone(), c);
    p.text(egui::pos2(rect.right() - 2.0, bot), egui::Align2::RIGHT_BOTTOM, "-12", font, c);
}

/// Custom vertical EQ slider: recessed rail + round handle.
fn eq_slider(ui: &mut egui::Ui, value: &mut f32, width: f32, height: f32) -> egui::Response {
    let (rect, mut resp) =
        ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click_and_drag());
    let enabled = ui.is_enabled();
    let r = 7.0;
    let top = rect.top() + r;
    let bot = rect.bottom() - r;
    let cx = rect.center().x;
    let painter = ui.painter();
    // Rail.
    let rail_col = if enabled { Color32::from_rgb(30, 34, 46) } else { Color32::from_gray(46) };
    painter.rect_filled(
        egui::Rect::from_min_max(egui::pos2(cx - 2.5, top), egui::pos2(cx + 2.5, bot)),
        2.0,
        rail_col,
    );
    let t = ((*value + 12.0) / 24.0).clamp(0.0, 1.0);
    let y = bot - t * (bot - top);
    let zero_y = bot - 0.5 * (bot - top);
    if enabled {
        // Tint the segment between the handle and 0 dB, so gain reads at a glance.
        let (a, b) = if y <= zero_y { (y, zero_y) } else { (zero_y, y) };
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(cx - 2.5, a), egui::pos2(cx + 2.5, b)),
            2.0,
            Color32::from_rgb(70, 120, 200),
        );
    }
    // Handle.
    let (fill, stroke) = if enabled {
        (Color32::from_rgb(210, 214, 228), Color32::from_rgb(90, 96, 120))
    } else {
        (Color32::from_gray(90), Color32::from_gray(60))
    };
    painter.circle_filled(egui::pos2(cx, y), r, fill);
    painter.circle_stroke(egui::pos2(cx, y), r, egui::Stroke::new(1.0, stroke));
    // Interaction.
    if enabled && (resp.dragged() || resp.clicked()) {
        if let Some(p) = resp.interact_pointer_pos() {
            let tt = ((bot - p.y) / (bot - top)).clamp(0.0, 1.0);
            *value = -12.0 + tt * 24.0;
            resp.mark_changed();
        }
    }
    resp
}
