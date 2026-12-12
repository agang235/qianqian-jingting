//! The self-drawn equalizer widgets: ON/OFF switch, recessed rails with a
//! gradient gain fill, glowing round handles and the dB scale column.

use eframe::egui;
use egui::{Color32, Rect, Vec2};

use crate::ui::theme::{lerp_color, paint_dash_line};


const C_TRACK: Color32 = Color32::from_rgb(7, 8, 14);
const C_TRACK_EDGE: Color32 = Color32::from_rgb(40, 46, 70);
const C_GAIN_LO: Color32 = Color32::from_rgb(64, 116, 208);
const C_GAIN_HI: Color32 = Color32::from_rgb(126, 224, 236);
const C_HANDLE: Color32 = Color32::from_rgb(230, 236, 250);
const C_HANDLE_EDGE: Color32 = Color32::from_rgb(88, 98, 128);
const C_GLOW: Color32 = Color32::from_rgb(140, 205, 255);


/// Caption under / above an EQ slider, centered in the band column.
pub fn eq_caption(
    ui: &mut egui::Ui,
    width: f32,
    text: &str,
    size: f32,
    color: Color32,
) -> egui::Response {
    ui.allocate_ui_with_layout(
        Vec2::new(width, size + 2.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| ui.label(egui::RichText::new(text).size(size).color(color)),
    )
    .inner
}


/// Rounded "board" behind the sliders: recessed dark glass with a lit top rim.
pub fn eq_board(ui: &mut egui::Ui, height: f32) -> Rect {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let p = ui.painter();
    p.rect_filled(rect, 6.0, Color32::from_rgb(13, 15, 25));
    p.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0_f32, Color32::from_rgb(50, 58, 86)),
        egui::StrokeKind::Inside,
    );
    p.line_segment(
        [
            egui::pos2(rect.left() + 7.0, rect.top() + 1.5),
            egui::pos2(rect.right() - 7.0, rect.top() + 1.5),
        ],
        egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(150, 180, 255, 36)),
    );
    rect
}


/// Horizontal grid of the board: 0 dB line plus faint ±6 dB lines.
pub fn eq_grid(p: &egui::Painter, rect: Rect, rail_top: f32, rail_bot: f32) {
    let x0 = rect.left() + 2.0;
    let x1 = rect.right() - 2.0;
    let mid = (rail_top + rail_bot) * 0.5;
    let q = (rail_bot - rail_top) * 0.25;
    let faint = Color32::from_rgba_unmultiplied(120, 150, 220, 26);
    let solid = Color32::from_rgba_unmultiplied(120, 165, 240, 52);
    paint_dash_line(p, mid - q, x0, x1, faint);
    paint_dash_line(p, mid + q, x0, x1, faint);
    paint_dash_line(p, mid, x0, x1, solid);
}


/// Left-hand dB scale, painted so it lines up with the slider rails.
pub fn eq_scale_column(ui: &mut egui::Ui, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let r = 7.0; // handle radius used by eq_slider
    let top = rect.top() + r;
    let bot = rect.bottom() - r;
    let c = Color32::from_gray(120);
    let font = egui::FontId::proportional(8.0);
    let p = ui.painter();
    for (y, label, align) in [
        (top, "+12", egui::Align2::RIGHT_TOP),
        (rect.center().y, "0", egui::Align2::RIGHT_CENTER),
        (bot, "-12", egui::Align2::RIGHT_BOTTOM),
    ] {
        p.text(egui::pos2(rect.right() - 4.0, y), align, label, font.clone(), c);
    }
}


/// Custom vertical EQ slider: recessed rail, gradient gain fill, round handle
/// that glows while hovered or dragged. `enabled` is passed explicitly — the
/// board is never disabled through egui, because `Ui::disable()` fades all
/// custom painting towards grey and turns the rails white.
pub fn eq_slider(
    ui: &mut egui::Ui,
    value: &mut f32,
    width: f32,
    height: f32,
    enabled: bool,
) -> egui::Response {
    let (rect, mut resp) =
        ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::click_and_drag());
    let hot = enabled && (resp.hovered() || resp.dragged());
    let r = 7.0;
    let top = rect.top() + r;
    let bot = rect.bottom() - r;
    let cx = rect.center().x;
    let p = ui.painter();

    // Recessed rail: a groove cut into the board (darker than the board, with
    // a lit rim) so the track reads even at a glance.
    let rail = Rect::from_min_max(egui::pos2(cx - 4.0, top), egui::pos2(cx + 4.0, bot));
    p.rect_filled(rail, 4.0, if enabled { C_TRACK } else { Color32::from_gray(26) });
    p.rect_stroke(
        rail,
        4.0,
        egui::Stroke::new(1.0_f32, C_TRACK_EDGE),
        egui::StrokeKind::Inside,
    );

    let t = ((*value + 12.0) / 24.0).clamp(0.0, 1.0);
    let y = bot - t * (bot - top);
    let zero_y = (top + bot) * 0.5;

    if enabled {
        // Gain segment between the handle and 0 dB, brighter towards the handle
        // so the amount of boost / cut reads at a glance.
        let (a, b) = if y <= zero_y { (y, zero_y) } else { (zero_y, y) };
        const N: usize = 12;
        for k in 0..N {
            let t0 = k as f32 / N as f32;
            let t1 = (k + 1) as f32 / N as f32;
            let y0 = a + (b - a) * t0;
            let y1 = a + (b - a) * t1;
            let near_handle = if y <= zero_y { 1.0 - t0 } else { t0 };
            let col = lerp_color(C_GAIN_LO, C_GAIN_HI, near_handle * 0.85);
            p.rect_filled(
                Rect::from_min_max(egui::pos2(cx - 4.0, y0), egui::pos2(cx + 4.0, y1 + 0.5)),
                0.0,
                col,
            );
        }
        // 0 dB notch on the rail.
        p.line_segment(
            [egui::pos2(cx - 4.0, zero_y), egui::pos2(cx + 4.0, zero_y)],
            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(8, 10, 16, 210)),
        );
    }

    // Handle: soft glow, drop shadow, body, specular, rim.
    if hot {
        for k in 0..5 {
            let rr = r + 1.5 + k as f32 * 2.0;
            let a = 40u8.saturating_sub(k as u8 * 8);
            p.circle_filled(egui::pos2(cx, y), rr, Color32::from_rgba_unmultiplied(C_GLOW.r(), C_GLOW.g(), C_GLOW.b(), a));
        }
    }
    p.circle_filled(egui::pos2(cx, y + 1.5), r, Color32::from_black_alpha(120));
    let fill = if enabled { C_HANDLE } else { Color32::from_gray(105) };
    p.circle_filled(egui::pos2(cx, y), r, fill);
    p.circle_filled(
        egui::pos2(cx - 1.8, y - 2.0),
        r * 0.45,
        Color32::from_rgba_unmultiplied(255, 255, 255, 130),
    );
    let rim = if hot { C_GLOW } else { C_HANDLE_EDGE };
    p.circle_stroke(egui::pos2(cx, y), r, egui::Stroke::new(1.0_f32, rim));

    // Interaction.
    if enabled && (resp.dragged() || resp.clicked()) {
        if let Some(ip) = resp.interact_pointer_pos() {
            let tt = ((bot - ip.y) / (bot - top)).clamp(0.0, 1.0);
            *value = -12.0 + tt * 24.0;
            resp.mark_changed();
        }
    }
    resp
}


/// Pill ON/OFF switch of the equalizer. Returns true when the user toggled it.
pub fn eq_switch(ui: &mut egui::Ui, on: &mut bool) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(34.0, 17.0), egui::Sense::click());
    let p = ui.painter();
    let rad = rect.height() * 0.5;
    let hovered = resp.hovered();
    let track = if *on {
        if hovered { Color32::from_rgb(66, 138, 240) } else { Color32::from_rgb(52, 116, 214) }
    } else if hovered {
        Color32::from_rgb(52, 56, 76)
    } else {
        Color32::from_rgb(38, 42, 60)
    };
    p.rect_filled(rect, rad, track);
    p.rect_stroke(
        rect,
        rad,
        egui::Stroke::new(
            1.0_f32,
            if *on { Color32::from_rgb(136, 190, 255) } else { Color32::from_rgb(66, 72, 96) },
        ),
        egui::StrokeKind::Inside,
    );
    if *on {
        p.circle_filled(rect.right_center() - egui::vec2(rad, 0.0), rad + 3.0,
            Color32::from_rgba_unmultiplied(120, 195, 255, 26));
    }
    let knob_x = if *on { rect.right() - rad } else { rect.left() + rad };
    p.circle_filled(egui::pos2(knob_x, rect.center().y + 1.0), rad - 3.0, Color32::from_black_alpha(90));
    p.circle_filled(
        egui::pos2(knob_x, rect.center().y),
        rad - 3.0,
        if *on { Color32::WHITE } else { Color32::from_gray(150) },
    );
    if resp.clicked() {
        *on = !*on;
        return true;
    }
    false
}
