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
use crate::ui::eq_widget::{eq_caption, eq_scale_column, eq_slider};
use crate::meta::fmt_duration;
use crate::ui::theme::truncate_to_width;
use crate::ui::{fmt_time, panel_frame};


impl PlayerApp {
    pub(crate) fn ui_skin(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
            ui.label("播放列表为空 — 点击“添加音频”导入文件");
            return;
        }
        egui::ScrollArea::vertical().show(ui, |ui| {
            // Snapshot the rows first: the callbacks below mutate the
            // playlist, which would invalidate the borrow of `self.playlist`.
            let rows: Vec<(usize, PathBuf, String, Option<String>, Option<Duration>, bool)> = self
                .playlist
                .iter()
                .enumerate()
                .map(|(i, path)| {
                    let meta = self.meta.get(path);
                    let title = meta
                        .map(|m| m.display_line(path))
                        .unwrap_or_else(|| {
                            path.file_stem()
                                .map(|s| s.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.display().to_string())
                        });
                    let dur = meta.and_then(|m| m.duration);
                    let pending = self.meta.is_pending(path);
                    (i, path.clone(), title, meta.and_then(|m| m.artist.clone()), dur, pending)
                })
                .collect();

            let mut remove: Option<usize> = None;
            let mut play: Option<usize> = None;

            for (i, _path, title, artist, dur, pending) in rows {
                let is_current = self.engine.as_ref().and_then(|e| e.current_index()) == Some(i);
                ui.horizontal(|ui| {
                    let marker = if is_current { "▶" } else { " " };
                    let mut label = format!("{marker} {title}");
                    if let Some(d) = dur {
                        label.push_str(&format!("   {}", fmt_duration(d)));
                    } else if pending {
                        label.push_str("   读取中…");
                    }
                    let text = if is_current {
                        egui::RichText::new(label).color(Color32::from_rgb(90, 170, 255)).strong()
                    } else {
                        egui::RichText::new(label)
                    };
                    if ui.selectable_label(is_current, text).clicked() {
                        play = Some(i);
                    }
                    if let Some(a) = artist {
                        ui.colored_label(Color32::from_gray(120), format!(" {a}"))
                            .on_hover_text(a);
                    }
                    // Remove button.
                    if ui
                        .small_button("✕")
                        .on_hover_text("从列表中移除")
                        .clicked()
                    {
                        remove = Some(i);
                    }
                });
            }

            if let Some(i) = play {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.play_at(i) {
                        self.notify(err);
                    }
                }
            }
            if let Some(i) = remove {
                self.remove_track(i);
            }
        });
    }


    /// Equalizer panel: preamp + 10 bands with OFF/RESET/PRESETS, styled like
    /// TTPlayer. Gains are stored and shown; DSP wiring is a later step.
    pub(crate) fn ui_equalizer(&mut self, ui: &mut egui::Ui) {
        // Keep the 10 bands compact enough to fit the same width as the other
        // panels (~330pt). kHz shorthand labels, self-drawn sliders.
        ui.spacing_mut().item_spacing.x = 1.0;
        // Any change here has to reach the audio thread — the flag is
        // collected across the whole panel and applied at the end.
        let mut touched = false;
        ui.horizontal(|ui| {
            let off = ui.selectable_label(!self.eq_enabled, "OFF");
            if off.clicked() {
                self.eq_enabled = false;
                touched = true;
            }
            if ui.button("RESET").clicked() {
                self.eq_bands = [0.0; 10];
                self.eq_preamp = 0.0;
                touched = true;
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
                            touched = true;
                        }
                    }
                });
            if ui.selectable_label(self.eq_enabled, "ON").clicked() {
                self.eq_enabled = true;
                touched = true;
            }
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
                    let r = eq_slider(ui, &mut self.eq_preamp, BAND_W, EQ_H);
                    touched |= r.changed();
                    eq_caption(ui, BAND_W, "前级");
                });
                const FREQ: [&str; 10] = [
                    "31", "62", "125", "250", "500", "1k", "2k", "4k", "8k", "16k",
                ];
                for (i, band) in self.eq_bands.iter_mut().enumerate() {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let r = eq_slider(ui, band, BAND_W, EQ_H);
                        touched |= r.changed();
                        // Double-click a band to zero it.
                        if r.double_clicked() {
                            *band = 0.0;
                            touched = true;
                        }
                        let db = format!("{band:+.1}");
                        eq_caption(ui, BAND_W, &db).on_hover_text(format!("{} Hz", FREQ[i]));
                    });
                }
            });
        });
        if !self.eq_enabled {
            ui.colored_label(Color32::from_gray(120), "均衡器已关闭 — 点 ON 启用");
        } else {
            ui.colored_label(
                Color32::from_gray(120),
                format!(
                    "前级 {:+.1} dB · 双击频段归零",
                    self.eq_preamp
                ),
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
                        // Move the current track up / down in the list.
                        let cur = self.engine.as_ref().and_then(|e| e.current_index());
                        if let Some(i) = cur {
                            if ui.button("↑").on_hover_text("上移当前曲目").clicked() {
                                self.move_track(i, -1);
                            }
                            if ui.button("↓").on_hover_text("下移当前曲目").clicked() {
                                self.move_track(i, 1);
                            }
                        }
                        ui.label(egui::RichText::new(format!("{} 首", self.playlist.len())).small());
                    });
                    // Total running time of the playlist.
                    if let Some(total) = self.playlist_duration() {
                        ui.label(
                            egui::RichText::new(format!("总时长 {}", fmt_duration(total)))
                                .small()
                                .color(Color32::from_gray(140)),
                        );
                    }
                    ui.separator();
                    self.ui_playlist(ui);
                });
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