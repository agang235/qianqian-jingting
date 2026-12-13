//! Shared UI helpers and the sub-modules that draw the panels.

pub mod eq_widget;
#[cfg(target_os = "windows")]
pub mod install_wizard;
pub mod main_panel;
pub mod panels;
pub mod rowclick;
pub mod spectrum;
pub mod theme;

use std::time::Duration;

use eframe::egui;
use egui::Color32;


pub fn fmt_time(d: Duration) -> String {
    let s = d.as_secs();
    format!("{:02}:{:02}", s / 60, s % 60)
}


/// Dark panel frame matching TTPlayer's window chrome.
pub fn panel_frame(ctx: &egui::Context) -> egui::Frame {
    let mut f = egui::Frame::window(&ctx.style());
    f.fill = Color32::from_rgb(24, 26, 38);
    // Paint SQUARE corners: the visible rounding is done by the OS-level
    // `SetWindowRgn` clip (glow has no alpha, so egui's rounded-corner
    // "transparency" would just show the clear colour — pure black). Squared
    // paint + region clip = no black notches at flush seams, round outer
    // corners, desktop visible outside.
    f.corner_radius = egui::CornerRadius::same(0);
    f.stroke = egui::Stroke::new(1.0_f32, Color32::from_rgb(70, 76, 104));
    f.shadow = egui::Shadow::NONE;
    f
}


/// egui's built-in font has no CJK glyphs, so Chinese text renders as tofu boxes.
/// Load a system Chinese font (prefer Microsoft YaHei, then SimHei) into the
/// font atlas at startup. Fonts are loaded lazily by epaint, so the full CJK
/// font is not rasterized up front — only the glyphs actually used.
pub fn install_chinese_font(ctx: &egui::Context) {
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
