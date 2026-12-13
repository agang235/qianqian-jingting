//! The three secondary windows: playlist, lyrics and equalizer.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui;
use egui::viewport::ViewportCommand;
use egui::{Color32, Rect};

use crate::app::PlayerApp;
use crate::skin;
use crate::skin::is_action_tag;
use crate::dock;
use crate::ui::eq_widget::{eq_board, eq_caption, eq_grid, eq_scale_column, eq_slider, eq_switch};
use crate::ui::rowclick;
use crate::meta::fmt_duration;
use crate::ui::theme::{paint_hgrad, truncate_to_width};
use crate::ui::{fmt_time, panel_frame};


/// Height of one playlist row (two lines: title + artist/album).
const ROW_H: f32 = 38.0;

/// Equalizer presets offered in the 预设 menu.
const EQ_PRESETS: [(&str, [f32; 10]); 6] = [
    ("流行", [3.0, 2.0, 0.0, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0, 3.0]),
    ("摇滚", [5.0, 4.0, -1.0, -3.0, -2.0, 1.0, 4.0, 5.0, 5.0, 4.0]),
    ("古典", [3.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 3.0, 2.0]),
    ("爵士", [3.5, 2.0, 1.0, 2.0, -1.5, -1.5, 0.0, 1.0, 2.0, 2.5]),
    ("人声", [-2.0, -1.0, 0.0, 2.0, 3.0, 3.0, 2.0, 0.0, -1.0, -2.0]),
    ("低音", [7.0, 6.0, 4.5, 2.0, 0.5, 0.0, 0.0, 0.0, 0.0, 0.0]),
];


/// Small rounded flat button used in the panel toolbars. `active` paints the
/// accent style (a latched toggle / selected preset).
fn panel_chip(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let font = egui::FontId::proportional(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE);
    let size = egui::vec2(galley.size().x + 14.0, 19.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    let bg = if active {
        Color32::from_rgb(46, 92, 172)
    } else if hovered {
        Color32::from_rgb(48, 60, 96)
    } else {
        Color32::from_rgb(31, 35, 55)
    };
    p.rect_filled(rect, 5.0, bg);
    let edge = if active {
        Color32::from_rgb(132, 186, 255)
    } else if hovered {
        Color32::from_rgb(120, 170, 250)
    } else {
        Color32::from_rgb(56, 64, 94)
    };
    p.rect_stroke(rect, 5.0, egui::Stroke::new(1.0_f32, edge), egui::StrokeKind::Inside);
    let text_col = if active || hovered {
        Color32::WHITE
    } else {
        Color32::from_rgb(176, 188, 216)
    };
    p.galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_col,
    );
    resp
}


/// Gain readout colour: dim at 0 dB, blue boost / pale cut.
fn gain_color(v: f32) -> Color32 {
    if v.abs() < 0.05 {
        Color32::from_gray(126)
    } else if v > 0.0 {
        Color32::from_rgb(132, 212, 255)
    } else {
        Color32::from_rgb(150, 172, 232)
    }
}


/// Empty playlist: a drawn note-in-a-disc plus a two-line hint.
fn ui_playlist_empty(ui: &mut egui::Ui) {
    let avail = ui.available_rect_before_wrap();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(avail.width().max(40.0), avail.height().max(90.0)),
        egui::Sense::hover(),
    );
    let p = ui.painter();
    let c = rect.center();
    let disc = Rect::from_center_size(c - egui::vec2(0.0, 18.0), egui::Vec2::splat(48.0));
    p.circle_filled(disc.center(), 24.0, Color32::from_rgb(26, 30, 46));
    p.circle_stroke(disc.center(), 24.0, egui::Stroke::new(1.0_f32, Color32::from_rgb(58, 68, 102)));
    // Eighth note: head + stem + flag.
    let n = disc.center() + egui::vec2(0.0, 1.0);
    let note = Color32::from_rgb(146, 178, 236);
    p.circle_filled(n + egui::vec2(-3.5, 6.5), 5.0, note);
    p.rect_filled(
        Rect::from_min_max(
            egui::pos2(n.x + 0.4, n.y - 11.0),
            egui::pos2(n.x + 2.6, n.y + 7.0),
        ),
        1.0,
        note,
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            n + egui::vec2(2.6, -11.0),
            n + egui::vec2(10.5, -6.5),
            n + egui::vec2(2.6, -1.5),
        ],
        note,
        egui::Stroke::NONE,
    ));
    p.text(
        c + egui::vec2(0.0, 30.0),
        egui::Align2::CENTER_CENTER,
        "播放列表还是空的",
        egui::FontId::proportional(12.5),
        Color32::from_rgb(192, 202, 228),
    );
    p.text(
        c + egui::vec2(0.0, 48.0),
        egui::Align2::CENTER_CENTER,
        "点上面的「＋ 添加」，或把音乐拖进这个窗口",
        egui::FontId::proportional(9.5),
        Color32::from_gray(118),
    );
}


impl PlayerApp {
    pub(crate) fn ui_skin(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, show: &mut bool) {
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

        // Title / times of the current track, drawn over the skin.
        let title = self
            .engine
            .as_ref()
            .map(|e| e.current_line())
            .unwrap_or_else(|| "未选择曲目".to_string());
        let (pos, dur) = match self.engine.as_ref() {
            Some(e) => (e.position(), e.duration()),
            None => (Duration::ZERO, None),
        };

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

            // Track title, times and a seek bar over the skin.
            let font = egui::FontId::proportional(12.0);
            let bar_h = 8.0;
            let bar_y = rect.bottom() - bar_h - 6.0;
            let bar = Rect::from_min_max(
                egui::pos2(rect.left() + 10.0, bar_y),
                egui::pos2(rect.right() - 10.0, bar_y + 5.0),
            );
            painter.rect_filled(bar, 2.0, Color32::from_black_alpha(120));
            let total = dur.map(|d| d.as_secs_f32()).unwrap_or(0.0);
            let frac = if total > 0.0 {
                (pos.as_secs_f32() / total).clamp(0.0, 1.0)
            } else {
                0.0
            };
            if frac > 0.0 {
                painter.rect_filled(
                    Rect::from_min_max(bar.min, egui::pos2(bar.left() + bar.width() * frac, bar.bottom())),
                    2.0,
                    Color32::from_rgb(110, 170, 255),
                );
            }
            painter.text(
                egui::pos2(rect.left() + 10.0, bar_y - 8.0),
                egui::Align2::LEFT_BOTTOM,
                truncate_to_width(
                    &painter,
                    &title,
                    &font,
                    (rect.width() - 100.0).max(40.0),
                ),
                font.clone(),
                Color32::from_rgb(235, 240, 255),
            );
            painter.text(
                egui::pos2(rect.right() - 10.0, bar_y - 8.0),
                egui::Align2::RIGHT_BOTTOM,
                format!(
                    "{} / {}",
                    fmt_time(pos),
                    dur.map(fmt_time).unwrap_or_else(|| "--:--".into())
                ),
                font,
                Color32::from_rgb(210, 220, 245),
            );

            // Seeking on the skin's progress bar.
            let resp = ui.interact(
                bar.expand2(egui::vec2(0.0, 6.0)),
                ui.id().with("skin_seek"),
                egui::Sense::click_and_drag(),
            );
            if (resp.clicked() || resp.dragged()) && total > 0.0 {
                if let Some(ip) = resp.interact_pointer_pos() {
                    let t = ((ip.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
                    if let Some(e) = self.engine.as_mut() {
                        if let Err(err) = e.seek(Duration::from_secs_f32(t * total)) {
                            self.notify(err);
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
        // A skin may not have its own close button, but the OS close path
        // still routes here, so the prompt has to be paintable in skin mode.
        self.paint_close_dialog(ui, ctx, show);
    }


    /// Lyrics window: current line highlighted, colored from the skin's
    /// Lyric.xml when available (TextColor / HilightColor / BkgndColor).
    pub(crate) fn ui_lyric(&mut self, ui: &mut egui::Ui) {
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

        egui::Frame::new()
            .fill(bg_c)
            .inner_margin(8.0)
            .corner_radius(4.0)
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


    pub(crate) fn ui_playlist(&mut self, ui: &mut egui::Ui) {
        if self.playlist.is_empty() {
            ui_playlist_empty(ui);
            return;
        }

        // Snapshot the rows first: the callbacks below mutate the playlist,
        // which would invalidate the borrow of `self.playlist`.
        let rows: Vec<(usize, PathBuf, String, Option<String>, Option<String>, Option<Duration>, bool)> = self
            .playlist
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let meta = self.meta.get(path);
                let title = meta
                    .map(|m| m.display_title(path))
                    .unwrap_or_else(|| {
                        path.file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string())
                    });
                (
                    i,
                    path.clone(),
                    title,
                    meta.and_then(|m| m.artist.clone()),
                    meta.and_then(|m| m.album.clone()),
                    meta.and_then(|m| m.duration),
                    self.meta.is_pending(path),
                )
            })
            .collect();

        let current = self.engine.as_ref().and_then(|e| e.current_index());
        let playing = self.engine.as_ref().map(|e| !e.is_paused()).unwrap_or(false);
        let now = ui.input(|i| i.time) as f32;

        // Double clicks are recognised here rather than through egui's
        // `Response::double_clicked()`: egui counts clicks by time only, so
        // clicking two different rows in quick succession would look like a
        // double click on the second one and start it playing.
        let max_delay = ui.ctx().options(|o| o.input_options.max_double_click_delay);
        let mut clicks = self.playlist_click;

        let mut play: Option<usize> = None;
        let mut select: Option<PathBuf> = None;
        let mut remove: Option<usize> = None;

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let row_w = ui.available_width();
                for (i, path, title, artist, album, dur, pending) in rows {
                    let is_cur = current == Some(i);
                    let is_sel = self.playlist_sel.as_deref() == Some(path.as_path());
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(row_w, ROW_H), egui::Sense::click());
                    let p = ui.painter_at(rect);

                    // The delete tile lives inside the row but is registered
                    // *after* it, and egui only ever marks the topmost widget
                    // as hovered — so putting the pointer on the tile would
                    // clear the row's own hover and the tile would blink out
                    // from under the cursor. Treat "on the tile" as "on the
                    // row" for every hover-dependent paint below.
                    let tile = Rect::from_center_size(
                        egui::pos2(rect.right() - 12.0, rect.center().y),
                        egui::vec2(17.0, 17.0),
                    );
                    let tile_resp = ui
                        .interact(tile, egui::Id::new(("pl_del", i)), egui::Sense::click())
                        .on_hover_text("从播放列表移除");
                    let row_hover = resp.hovered() || tile_resp.hovered();
                    // Tooltip belongs to the row only; while the pointer sits on
                    // the tile the hint must describe deletion instead.
                    let resp = if tile_resp.hovered() {
                        resp
                    } else {
                        resp.on_hover_text("双击播放这一首")
                    };

                    // Zebra striping keeps long lists readable. Painted as a
                    // solid colour: low-alpha fills get gamma-boosted by the
                    // renderer and came out far brighter than intended.
                    if i % 2 == 1 {
                        p.rect_filled(rect, 0.0, Color32::from_rgb(31, 34, 48));
                    }
                    // The picked-but-not-playing row: a quiet outline so it
                    // is clear which track a single click selected.
                    if is_sel && !is_cur {
                        let sel_rect = rect.shrink2(egui::vec2(2.0, 1.0));
                        p.rect_filled(sel_rect, 5.0, Color32::from_rgb(35, 47, 76));
                        p.rect_stroke(
                            sel_rect,
                            5.0,
                            egui::Stroke::new(1.0_f32, Color32::from_rgb(78, 112, 178)),
                            egui::StrokeKind::Inside,
                        );
                    }
                    if row_hover && !is_cur && !is_sel {
                        p.rect_filled(
                            rect.shrink2(egui::vec2(2.0, 1.0)),
                            5.0,
                            Color32::from_rgb(41, 55, 88),
                        );
                    }
                    if is_cur {
                        paint_hgrad(
                            &p,
                            rect,
                            Color32::from_rgb(44, 68, 126),
                            Color32::from_rgb(23, 30, 56),
                        );
                        p.rect_filled(
                            Rect::from_min_max(
                                rect.left_top(),
                                egui::pos2(rect.left() + 3.0, rect.bottom()),
                            ),
                            0.0,
                            Color32::from_rgb(120, 205, 255),
                        );
                        p.line_segment(
                            [rect.left_top(), rect.right_top()],
                            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(120, 175, 255, 90)),
                        );
                        p.line_segment(
                            [rect.left_bottom(), rect.right_bottom()],
                            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(50, 76, 130, 110)),
                        );
                    }

                    // Leading column: animated playing bars for the current
                    // track, plain track number for the rest.
                    let num_x = rect.left() + 15.0;
                    if is_cur {
                        let base = 12.0;
                        for k in 0..3 {
                            let phase = now * 5.5 + k as f32 * 2.0;
                            let amp = if playing {
                                0.30 + 0.70 * (0.5 + 0.5 * phase.sin())
                            } else {
                                0.32
                            };
                            let hh = base * amp;
                            let x = num_x - 4.0 + k as f32 * 5.0;
                            p.rect_filled(
                                Rect::from_min_max(
                                    egui::pos2(x, rect.center().y - hh * 0.5),
                                    egui::pos2(x + 2.5, rect.center().y + hh * 0.5),
                                ),
                                1.0,
                                Color32::from_rgb(130, 215, 255),
                            );
                        }
                    } else {
                        p.text(
                            egui::pos2(num_x, rect.center().y),
                            egui::Align2::CENTER_CENTER,
                            format!("{}", i + 1),
                            egui::FontId::monospace(9.5),
                            Color32::from_gray(105),
                        );
                    }

                    // Title + secondary line (artist · album, or probe state).
                    let sub = {
                        let mut s = String::new();
                        if let Some(a) = &artist {
                            s.push_str(a);
                        }
                        if let Some(al) = &album {
                            if !s.is_empty() {
                                s.push_str(" · ");
                            }
                            s.push_str(al);
                        }
                        if pending {
                            if !s.is_empty() {
                                s.push_str(" · ");
                            }
                            s.push_str("读取中…");
                        }
                        s
                    };
                    let text_left = rect.left() + 28.0;
                    let text_w = (rect.width() - 28.0 - 62.0).max(40.0);
                    let title_font = egui::FontId::proportional(12.5);
                    let title_col = if is_cur || is_sel {
                        Color32::from_rgb(236, 246, 255)
                    } else if row_hover {
                        Color32::from_rgb(236, 240, 252)
                    } else {
                        Color32::from_rgb(210, 218, 236)
                    };
                    let sub_font = egui::FontId::proportional(9.5);
                    let (ty, sy) = if sub.is_empty() {
                        (rect.center().y, 0.0)
                    } else {
                        (rect.center().y - 8.5, rect.center().y + 8.0)
                    };
                    p.text(
                        egui::pos2(text_left, ty),
                        egui::Align2::LEFT_CENTER,
                        truncate_to_width(&p, &title, &title_font, text_w),
                        title_font,
                        title_col,
                    );
                    if !sub.is_empty() {
                        p.text(
                            egui::pos2(text_left, sy),
                            egui::Align2::LEFT_CENTER,
                            truncate_to_width(&p, &sub, &sub_font, text_w),
                            sub_font,
                            if is_cur {
                                Color32::from_rgb(178, 206, 245)
                            } else {
                                Color32::from_gray(120)
                            },
                        );
                    }

                    // Duration, right aligned; the delete tile fades in with
                    // the row hover.
                    let dur_str = dur
                        .map(fmt_duration)
                        .unwrap_or_else(|| if pending { "--:--".to_string() } else { String::new() });
                    p.text(
                        egui::pos2(rect.right() - 26.0, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        dur_str,
                        egui::FontId::monospace(10.5),
                        if is_cur {
                            Color32::from_rgb(190, 220, 255)
                        } else {
                            Color32::from_gray(120)
                        },
                    );
                    if row_hover {
                        // Small rounded tile with a hand-drawn ×: neutral while
                        // idle, red once the pointer is actually on it.
                        let hot = tile_resp.hovered();
                        let (fill, edge, mark) = if hot {
                            (
                                Color32::from_rgb(154, 46, 54),
                                Color32::from_rgb(255, 138, 138),
                                Color32::from_rgb(255, 232, 232),
                            )
                        } else {
                            (
                                Color32::from_rgb(42, 47, 70),
                                Color32::from_rgb(96, 106, 146),
                                Color32::from_rgb(168, 176, 200),
                            )
                        };
                        p.rect_filled(tile, 4.0, fill);
                        p.rect_stroke(
                            tile,
                            4.0,
                            egui::Stroke::new(1.0_f32, edge),
                            egui::StrokeKind::Inside,
                        );
                        let c = tile.center();
                        let k = 3.1;
                        let st = egui::Stroke::new(1.4_f32, mark);
                        p.line_segment(
                            [c + egui::vec2(-k, -k), c + egui::vec2(k, k)],
                            st,
                        );
                        p.line_segment(
                            [c + egui::vec2(-k, k), c + egui::vec2(k, -k)],
                            st,
                        );
                    }
                    if tile_resp.clicked() {
                        remove = Some(i);
                    } else if resp.clicked() {
                        // A single click only picks the row; playback follows
                        // the double click, like the original 千千静听.
                        let Some(pos) = ui.ctx().input(|i| i.pointer.interact_pos()) else {
                            continue;
                        };
                        let time = ui.ctx().input(|i| i.time);
                        match clicks.on_click(i, pos, time, max_delay) {
                            rowclick::RowClick::Play => {
                                select = Some(path.clone());
                                play = Some(i);
                            }
                            rowclick::RowClick::Select => select = Some(path.clone()),
                        }
                    }
                }
            });

        self.playlist_click = clicks;
        if let Some(i) = play {
            if let Some(e) = self.engine.as_mut() {
                if let Err(err) = e.play_at(i) {
                    self.notify(err);
                }
            }
        }
        if let Some(path) = select {
            self.playlist_sel = Some(path);
        }
        if let Some(i) = remove {
            self.remove_track(i);
        }
    }


    /// Equalizer panel: ON/OFF switch, presets, and preamp + 10 bands on a
    /// recessed glass board with a dB grid.
    pub(crate) fn ui_equalizer(&mut self, ui: &mut egui::Ui) {
        const RAIL_H: f32 = 76.0;
        let mut touched = false;

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if eq_switch(ui, &mut self.eq_enabled) {
                touched = true;
            }
            ui.label(
                egui::RichText::new(if self.eq_enabled { "ON" } else { "OFF" })
                    .size(9.5)
                    .color(if self.eq_enabled {
                        Color32::from_rgb(140, 200, 255)
                    } else {
                        Color32::from_gray(118)
                    }),
            );
            ui.add_space(4.0);
            if panel_chip(ui, "重置", false).on_hover_text("所有频段归零").clicked() {
                self.eq_bands = [0.0; 10];
                self.eq_preamp = 0.0;
                touched = true;
            }
        });
        ui.add_space(3.0);
        // Presets as one latchable chip row: the matched curve lights up.
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.add_space(2.0);
            ui.label(egui::RichText::new("预设").size(9.5).color(Color32::from_gray(112)));
            for (name, bands) in EQ_PRESETS {
                let active = bands
                    .iter()
                    .zip(self.eq_bands.iter())
                    .all(|(a, b)| (a - b).abs() < 0.05);
                if panel_chip(ui, name, active).clicked() {
                    self.eq_bands = bands;
                    self.eq_enabled = true;
                    touched = true;
                }
            }
        });

        let board = eq_board(ui, RAIL_H + 32.0);
        let inner = board.shrink2(egui::vec2(4.0, 3.0));
        let rail_top = inner.top() + 7.0;
        let rail_bot = inner.top() + RAIL_H - 7.0;
        eq_grid(ui.painter(), inner, rail_top, rail_bot);

        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let on = self.eq_enabled;
                let dim = !on;
                // dB scale, painted so it lines up exactly with the rails.
                eq_scale_column(ui, 22.0, RAIL_H);
                let band_w = ((inner.width() - 22.0) / 11.0).floor().clamp(18.0, 27.0);
                // Preamp.
                ui.vertical(|ui| {
                    let r = eq_slider(ui, &mut self.eq_preamp, band_w, RAIL_H, on);
                    touched |= r.changed();
                    let v = self.eq_preamp;
                    let c = if dim { Color32::from_gray(96) } else { gain_color(v) };
                    eq_caption(ui, band_w, &format!("{v:+.1}"), 8.0, c);
                    eq_caption(ui, band_w, "前级", 7.5, Color32::from_gray(if dim { 88 } else { 112 }));
                });
                const FREQ: [&str; 10] = [
                    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
                ];
                for (i, band) in self.eq_bands.iter_mut().enumerate() {
                    ui.vertical(|ui| {
                        let r = eq_slider(ui, band, band_w, RAIL_H, on);
                        touched |= r.changed();
                        // Double-click a band to zero it.
                        if r.double_clicked() {
                            *band = 0.0;
                            touched = true;
                        }
                        let v = *band;
                        let c = if dim { Color32::from_gray(96) } else { gain_color(v) };
                        eq_caption(ui, band_w, &format!("{v:+.1}"), 8.0, c)
                            .on_hover_text(format!("{} Hz", FREQ[i]));
                        eq_caption(ui, band_w, FREQ[i], 7.5, Color32::from_gray(if dim { 88 } else { 112 }));
                    });
                }
            });
        });

        ui.add_space(5.0);
        if self.eq_enabled {
            ui.label(
                egui::RichText::new(format!("前级 {:+.1} dB · 双击频段归零", self.eq_preamp))
                    .size(9.5)
                    .color(Color32::from_gray(118)),
            );
        } else {
            ui.label(
                egui::RichText::new("均衡器已关闭 — 打开开关即可启用")
                    .size(9.5)
                    .color(Color32::from_rgb(140, 150, 182)),
            );
        }
        if touched {
            self.apply_eq();
        }
    }


    /// Playlist as an independent native window.
    pub(crate) fn show_playlist_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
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
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if panel_chip(ui, "＋ 添加", false).on_hover_text("添加文件").clicked() {
                            self.add_files(ctx);
                        }
                        if panel_chip(ui, "排序", false).on_hover_text("按路径排序并去重").clicked() {
                            self.playlist.sort();
                            self.playlist.dedup();
                            self.set_playlist();
                        }
                        // Pin (always-on-top) toggle, like the original 图钉.
                        if panel_chip(ui, "置顶", on_top).on_hover_text("窗口置顶").clicked() {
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
                        if panel_chip(ui, "清空", false).on_hover_text("清空列表").clicked() {
                            self.playlist.clear();
                            self.set_playlist();
                        }
                        // Move the current track up / down in the list.
                        let cur = self.engine.as_ref().and_then(|e| e.current_index());
                        if let Some(i) = cur {
                            if panel_chip(ui, "↑", false).on_hover_text("上移当前曲目").clicked() {
                                self.move_track(i, -1);
                            }
                            if panel_chip(ui, "↓", false).on_hover_text("下移当前曲目").clicked() {
                                self.move_track(i, 1);
                            }
                        }
                    });
                    // Count + total running time of the playlist.
                    if !self.playlist.is_empty() {
                        let total = self.playlist_duration();
                        let summary = match total {
                            Some(t) => {
                                format!("共 {} 首 · 总时长 {}", self.playlist.len(), fmt_duration(t))
                            }
                            None => format!("共 {} 首", self.playlist.len()),
                        };
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(summary)
                                    .size(9.5)
                                    .color(Color32::from_gray(122)),
                            );
                            ui.label(
                                egui::RichText::new("· 双击列表项播放")
                                    .size(9.5)
                                    .color(Color32::from_gray(98)),
                            );
                        });
                    }
                    ui.add_space(2.0);
                    ui.separator();
                    self.ui_playlist(ui);
                });
                // OS close (Alt+F4) hides the panel, same as its own ×.
                if ctx.input(|i| i.viewport().close_requested()) {
                    show = false;
                }
            },
        );
        self.panel_created[dock::PLAYLIST] = true;
        if !show { self.show_playlist = false; }
    }


    /// Lyrics as an independent native window.
    pub(crate) fn show_lyric_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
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
                // OS close (Alt+F4) hides the panel, same as its own ×.
                if ctx.input(|i| i.viewport().close_requested()) {
                    show = false;
                }
            },
        );
        self.panel_created[dock::LYRIC] = true;
        if !show { self.show_lyric = false; }
    }


    /// Equalizer as an independent native window (locked to panel width).
    pub(crate) fn show_equalizer_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
        let mut show = true;
        let need_pos = !self.panel_created[dock::EQUALIZER];
        let mut builder = egui::ViewportBuilder::default()
            .with_title("均衡器")
            .with_inner_size([360.0, 242.0])
            .with_min_inner_size([280.0, 200.0])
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
                    self.ui_equalizer(ui);
                });
                // OS close (Alt+F4) hides the panel, same as its own ×.
                if ctx.input(|i| i.viewport().close_requested()) {
                    show = false;
                }
            },
        );
        self.panel_created[dock::EQUALIZER] = true;
        if !show { self.show_equalizer = false; }
    }

}