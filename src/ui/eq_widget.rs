//! The self-drawn equalizer widgets (rail + round handle, TTPlayer-style).

use eframe::egui;
use egui::{Color32, Vec2};


/// Caption under an EQ slider, centered in the band column.
pub fn eq_caption(ui: &mut egui::Ui, width: f32, text: &str) -> egui::Response {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 11.0),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            ui.label(egui::RichText::new(text).size(8.5).color(Color32::from_gray(180)))
        },
    )
    .inner
}


/// Left-hand dB scale, painted so it lines up with the slider rails.
pub fn eq_scale_column(ui: &mut egui::Ui, width: f32, height: f32) {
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
pub fn eq_slider(ui: &mut egui::Ui, value: &mut f32, width: f32, height: f32) -> egui::Response {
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
    painter.circle_stroke(egui::pos2(cx, y), r, egui::Stroke::new(1.0_f32, stroke));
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

