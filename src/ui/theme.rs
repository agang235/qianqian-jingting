//! Colours, gradients and the hand-drawn icons of the main window.

use eframe::egui;
use egui::{Color32, Rect, Vec2};


/// Number of spectrum bars the visualiser draws.
pub const SPECTRUM_BARS: usize = 48;

/// Height of every window's hand-painted title bar (main and child panels).
pub const TITLE_H: f32 = 24.0;

pub const C_TITLE_TOP: Color32 = Color32::from_rgb(52, 60, 104);
pub const C_TITLE_BOT: Color32 = Color32::from_rgb(26, 30, 60);
pub const C_BG_TOP: Color32 = Color32::from_rgb(30, 34, 62);
pub const C_BG_BOT: Color32 = Color32::from_rgb(12, 14, 30);
pub const C_INFO_TOP: Color32 = Color32::from_rgb(8, 10, 22);
pub const C_INFO_BOT: Color32 = Color32::from_rgb(20, 24, 46);
pub const C_SPECTRUM_BG: Color32 = Color32::from_rgb(6, 10, 12);
pub const C_SIDE_TOP: Color32 = Color32::from_rgb(34, 34, 74);
pub const C_SIDE_BOT: Color32 = Color32::from_rgb(18, 18, 44);
pub const C_TEXT: Color32 = Color32::from_rgb(226, 232, 248);
pub const C_TEXT_DIM: Color32 = Color32::from_rgb(150, 162, 196);
pub const C_YELLOW: Color32 = Color32::from_rgb(255, 236, 160);
pub const C_ACCENT: Color32 = Color32::from_rgb(96, 148, 240);
pub const C_BTN_DARK: Color32 = Color32::from_rgb(20, 24, 48);
pub const C_BTN_EDGE: Color32 = Color32::from_rgb(96, 116, 180);
pub const C_CTRL_TOP: Color32 = Color32::from_rgb(28, 32, 62);
pub const C_CTRL_BOT: Color32 = Color32::from_rgb(12, 14, 32);

#[derive(Clone, Copy)]
pub enum Icon {
    Stop,
    Prev,
    Play,
    Pause,
    Next,
    Eject,
}


pub fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}


/// Full-spectrum hue sweep, used by the radial style.
pub fn rainbow(t: f32) -> Color32 {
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
pub fn paint_vgrad(p: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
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


/// Horizontal gradient via thin stacked rects (playlist row highlight, EQ).
pub fn paint_hgrad(p: &egui::Painter, rect: Rect, left: Color32, right: Color32) {
    const N: usize = 24;
    for i in 0..N {
        let t0 = i as f32 / N as f32;
        let t1 = (i + 1) as f32 / N as f32;
        let x0 = rect.left() + rect.width() * t0;
        let x1 = rect.left() + rect.width() * t1;
        let c = lerp_color(left, right, (t0 + t1) * 0.5);
        p.rect_filled(
            Rect::from_min_max(egui::pos2(x0, rect.top()), egui::pos2(x1 + 0.5, rect.bottom())),
            0.0,
            c,
        );
    }
}


/// Faint dashed horizontal guide line (EQ board grid).
pub fn paint_dash_line(p: &egui::Painter, y: f32, x0: f32, x1: f32, color: Color32) {
    let mut x = x0;
    while x < x1 {
        let x2 = (x + 3.0).min(x1);
        p.line_segment([egui::pos2(x, y), egui::pos2(x2, y)], egui::Stroke::new(1.0_f32, color));
        x += 6.0;
    }
}


pub fn paint_icon(p: &egui::Painter, c: egui::Pos2, icon: Icon, col: Color32, s: f32) {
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
pub fn paint_round_button(p: &egui::Painter, rect: Rect, icon: Icon, hovered: bool, big: bool) {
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
    p.circle_stroke(c, rad, egui::Stroke::new(1.0_f32, Color32::from_rgb(120, 145, 210)));
    paint_icon(p, c, icon, C_TEXT, if big { 15.0 } else { 11.0 });
}

/// Shorten `text` until it fits into `max_width`, appending an ellipsis.
pub fn truncate_to_width(
    p: &egui::Painter,
    text: &str,
    font: &egui::FontId,
    max_width: f32,
) -> String {
    if p.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size().x <= max_width {
        return text.to_owned();
    }
    let mut out = text.to_owned();
    while !out.is_empty() {
        out.pop();
        let mut candidate = out.clone();
        candidate.push('…');
        if p.layout_no_wrap(candidate.clone(), font.clone(), Color32::WHITE).size().x <= max_width {
            return candidate;
        }
    }
    "…".to_string()
}
