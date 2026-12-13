//! The main player window: title bar, info bar, spectrum, seek bar and
//! the round transport buttons — all painted by hand, 1:1 with TTPlayer.

use eframe::egui;
use egui::viewport::ViewportCommand;
use egui::{Color32, Rect, Vec2};

use crate::app::{CloseAction, PlayerApp};
use crate::audio::PlayMode;
use crate::audio::collect_audio;
use crate::dock;
use crate::ui::spectrum::SPECTRUM_STYLES;
use crate::ui::fmt_time;
use crate::ui::theme::*;

#[cfg(target_os = "windows")]
use crate::win32::move_panels_win32;


impl PlayerApp {
    /// Native-window title bar: draggable area + close button. Sending
    /// `StartDrag` while the pointer is held makes the OS window draggable even
    /// though it has no decorations.
    pub(crate) fn viewport_titlebar(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        title: &str,
        index: usize,
        show_flag: &mut bool,
    ) {
        let is_main = index == dock::MAIN;
        let vp = dock::viewport_id(index);
        // Same chrome as the main window: gradient strip, lit bottom edge,
        // logo + shadowed title on the left, boxy controls on the right. The
        // strip is painted on its own layer from the viewport's top edge, so
        // it is flush with the window border (the panel frame's inner margin
        // would otherwise leave a dark gap around it).
        let screen = ctx.screen_rect();
        let bar_rect = Rect::from_min_size(screen.min, egui::vec2(screen.width(), TITLE_H));
        let p = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::new(("panel_chrome", index)),
        ));
        paint_vgrad(&p, bar_rect, C_TITLE_TOP, C_TITLE_BOT);
        // Dark seam under the strip, exactly like the one the main window's
        // info band draws over the title bar's bottom edge.
        p.line_segment(
            [bar_rect.left_bottom(), bar_rect.right_bottom()],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(4, 6, 14)),
        );

        // Logo: main window only (seat at centre 13, 16×16). Child windows
        // start their title straight from a small left padding instead.
        if is_main {
            if let Some(tex) = self.logo.as_ref() {
                let lr = Rect::from_center_size(
                    egui::pos2(bar_rect.left() + 13.0, bar_rect.center().y),
                    egui::vec2(16.0, 16.0),
                );
                p.image(
                    tex.id(),
                    lr,
                    Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
        }
        let title_x = bar_rect.left() + if is_main { 25.0 } else { 10.0 };
        let tp = egui::pos2(title_x, bar_rect.center().y);
        p.text(
            tp + egui::vec2(1.0, 1.0),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(13.0),
            Color32::from_black_alpha(170),
        );
        p.text(
            tp,
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(13.0),
            C_TEXT,
        );

        // Close button: same size / colours as the main window's trio.
        let bw = 20.0;
        let bh = 16.0;
        let br = Rect::from_min_size(
            egui::pos2(bar_rect.right() - 4.0 - bw, bar_rect.center().y - bh * 0.5),
            egui::vec2(bw, bh),
        );
        let r = ui
            .interact(br, egui::Id::new(("child_close", index)), egui::Sense::click())
            .on_hover_text("关闭");
        let fill = if r.hovered() {
            Color32::from_rgb(64, 86, 150)
        } else {
            C_BTN_DARK
        };
        p.rect_filled(br, 2.0, fill);
        p.rect_stroke(br, 2.0, egui::Stroke::new(1.0_f32, C_BTN_EDGE), egui::StrokeKind::Inside);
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

        // Everything left of the controls drags the window.
        let drag_rect = Rect::from_min_max(bar_rect.min, egui::pos2(br.left() - 4.0, bar_rect.bottom()));
        let drag_resp = ui.interact(
            drag_rect,
            egui::Id::new(("titlebar_drag", index)),
            egui::Sense::drag(),
        );
        if is_main {
            self.drag_main_group(ctx, ui, &vp, &drag_resp);
        } else if drag_resp.drag_started() && ui.input(|i| i.pointer.primary_down()) {
            ctx.send_viewport_cmd_to(vp, ViewportCommand::StartDrag);
        }

        // Push the panel content below the strip. The frame's own top margin is
        // already applied by the cursor, so only the remainder is added.
        let consumed = (bar_rect.bottom() + 8.0 - ui.cursor().min.y).max(0.0);
        ui.add_space(consumed);
    }


    /// Unified group drag: move MAIN *and* every docked panel ourselves with
    /// the same per-frame pointer delta. MAIN is NOT handed to the OS
    /// window-drag, otherwise it would move instantly while the children lag
    /// behind by a frame and the stack would look like it is chasing it.
    fn drag_main_group(
        &mut self,
        ctx: &egui::Context,
        ui: &egui::Ui,
        vp: &egui::ViewportId,
        drag_resp: &egui::Response,
    ) {
        if drag_resp.drag_started() {
            self.group_drag = true;
            self.drag_prev_ptr = None;
        }
        if self.group_drag {
            let outer_min = ctx.input(|i| {
                i.raw.viewports.get(vp).and_then(|v| v.outer_rect).map(|r| r.min)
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
                        // drained at the *next* frame's start) to keep the
                        // group latency down to ~1 frame.
                        #[cfg(target_os = "windows")]
                        move_panels_win32(&c, ppp);
                        #[cfg(not(target_os = "windows"))]
                        dock::DockManager::apply_commands(ctx, &c);
                    }
                }
                self.drag_prev_ptr = Some(g);
            }
        }
        // Stop *after* the final delta above so the release frame is not lost
        // (otherwise the stack lands a few px short).
        if drag_resp.drag_stopped() {
            self.group_drag = false;
            self.drag_prev_ptr = None;
        }
    }


    /// Main player as an independent native window.
    pub(crate) fn show_main_viewport(&mut self, ctx: &egui::Context, init: egui::Pos2) {
        let mut show = true;
        let icon = self.icon.clone();
        // Only give the OS window a position when it is (re)created. Passing
        // one every frame makes eframe re-apply `OuterPosition` continuously
        // (fighting the dock and OS pixel rounding), which shows up as a
        // 1-4px jitter on the panels.
        let need_pos = !self.panel_created[dock::MAIN];
        // In skin mode the window follows the skin's own bitmap size.
        let skin_mode = self.skin_mode && self.loaded.is_some();
        let (w, h, min_w, min_h) = match (skin_mode, self.loaded.as_ref()) {
            (true, Some(l)) => {
                let s = l.bg_size * l.scale;
                (
                    s.x.max(200.0),
                    s.y.max(120.0),
                    s.x.max(200.0),
                    s.y.max(120.0),
                )
            }
            _ => (360.0, 224.0, 320.0, 200.0),
        };
        let mut builder = egui::ViewportBuilder::default()
            .with_title("千千静听")
            .with_inner_size([w, h])
            .with_min_inner_size([min_w, min_h])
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
                        if skin_mode {
                            self.ui_skin(ui, ctx, &mut show);
                        } else {
                            self.ui_main(ctx, ui, &mut show);
                        }
                    });
                // OS-level close (taskbar "关闭窗口" / Alt+F4) goes through the
                // same rule as our own × — otherwise the window goes away
                // while the process and the docked panels stay alive.
                if ctx.input(|i| i.viewport().close_requested()) {
                    self.request_close(ctx, &mut show);
                }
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


    /// React to a close gesture on the main window: quit, minimize to the
    /// notification area, or ask first (the QQ-style prompt).
    pub(crate) fn request_close(&mut self, ctx: &egui::Context, show: &mut bool) {
        match self.close_action {
            CloseAction::Exit => *show = false,
            CloseAction::Minimize => self.enter_tray(ctx),
            CloseAction::Ask => {
                self.close_ask = true;
            }
        }
    }


    /// 1:1 main window: title bar / info bar / (spectrum + status+volume+PL·EQ·LRC)
    /// / five round transport buttons.
    pub(crate) fn ui_main(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, show: &mut bool) {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let full = ui.available_rect_before_wrap();
        let w = full.width();
        let title_h = TITLE_H;
        let info_h = 22.0;
        let prog_h = 14.0;
        let ctrl_h = 78.0;
        let mid_h = (full.height() - title_h - info_h - prog_h - ctrl_h).max(56.0);

        let title_rect = Rect::from_min_size(full.min, egui::vec2(w, title_h));
        let info_rect = Rect::from_min_size(title_rect.left_bottom(), egui::vec2(w, info_h));
        let mid_rect = Rect::from_min_size(info_rect.left_bottom(), egui::vec2(w, mid_h));
        let prog_rect = Rect::from_min_size(mid_rect.left_bottom(), egui::vec2(w, prog_h));
        let ctrl_rect = Rect::from_min_size(prog_rect.left_bottom(), egui::vec2(w, ctrl_h));

        // Keyboard shortcuts (only while the main window has focus).
        self.handle_shortcuts(ui);

        // Background first.
        paint_vgrad(ui.painter(), full, C_BG_TOP, C_BG_BOT);

        self.paint_title(ui, ctx, title_rect, show);
        self.paint_info(ui, info_rect);
        self.paint_mid(ui, mid_rect);
        self.paint_progress(ui, prog_rect);
        self.paint_ctrl(ui, ctrl_rect);
        self.paint_close_dialog(ui, ctx, show);
        // The first-run install card sits above everything, including the
        // close prompt.
        #[cfg(target_os = "windows")]
        self.paint_install_dialog(ui, ctx);
    }


    /// The QQ-style prompt shown when the user hits `×` (or the taskbar's
    /// "关闭窗口") the first time.
    ///
    /// Painted last inside the window so a scrim can swallow the clicks meant
    /// for the player underneath: "最小化到托盘" hides all four windows into the
    /// notification area (bottom right, next to the clock) where playback keeps
    /// going, "退出程序" really quits. Ticking "记住我的选择" stores the answer
    /// in the layout file, so the prompt never comes back until the user clears
    /// it there (or deletes the file).
    pub(crate) fn paint_close_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, show: &mut bool) {
        if !self.close_ask {
            return;
        }
        let p = ui.painter().clone();
        let full = ctx.screen_rect();

        // Dim + block everything behind.
        p.rect_filled(full, 0.0, Color32::from_black_alpha(150));
        let scrim = ui.interact(full, egui::Id::new("close_scrim"), egui::Sense::click());
        if scrim.clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_ask = false;
            return;
        }

        let card_w = (full.width() - 52.0).clamp(236.0, 278.0);
        let card_h = 140.0;
        let card = Rect::from_center_size(full.center(), egui::vec2(card_w, card_h));

        // Shadow, body, header strip, hairline, border.
        p.rect_filled(
            Rect::from_min_size(card.min + egui::vec2(0.0, 3.0), card.size()).expand(2.0),
            8.0,
            Color32::from_black_alpha(110),
        );
        p.rect_filled(card, 6.0, Color32::from_rgb(24, 28, 54));
        let head = Rect::from_min_size(card.min, egui::vec2(card.width(), 25.0));
        p.rect_filled(head, egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, Color32::from_rgb(46, 54, 96));
        p.line_segment(
            [head.left_bottom(), head.right_bottom()],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(8, 10, 24)),
        );
        p.line_segment(
            [head.left_center(), head.right_center()],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(70, 84, 140)),
        );
        p.rect_stroke(
            card,
            6.0,
            egui::Stroke::new(1.0_f32, Color32::from_rgb(104, 124, 190)),
            egui::StrokeKind::Inside,
        );

        p.text(
            egui::pos2(head.left() + 11.0, head.center().y),
            egui::Align2::LEFT_CENTER,
            "关闭千千静听",
            egui::FontId::proportional(12.5),
            C_TEXT,
        );
        p.text(
            egui::pos2(card.left() + 12.0, head.bottom() + 14.0),
            egui::Align2::LEFT_CENTER,
            "要退出程序，还是最小化到托盘？",
            egui::FontId::proportional(11.5),
            C_TEXT_DIM,
        );

        // "记住我的选择" tick box.
        let cb_box = Rect::from_min_size(
            egui::pos2(card.left() + 12.0, head.bottom() + 30.0),
            egui::vec2(12.0, 12.0),
        );
        let cb = ui.interact(
            Rect::from_min_size(cb_box.min - egui::vec2(2.0, 2.0), egui::vec2(cb_box.width() + 170.0, 16.0)),
            egui::Id::new("close_remember"),
            egui::Sense::click(),
        );
        if cb.clicked() {
            self.close_ask_remember = !self.close_ask_remember;
        }
        p.rect_filled(cb_box, 2.0, if self.close_ask_remember {
            Color32::from_rgb(72, 108, 190)
        } else {
            Color32::from_rgb(18, 22, 42)
        });
        p.rect_stroke(
            cb_box,
            2.0,
            egui::Stroke::new(
                1.0_f32,
                if cb.hovered() {
                    Color32::from_rgb(150, 176, 240)
                } else {
                    Color32::from_rgb(96, 116, 180)
                },
            ),
            egui::StrokeKind::Inside,
        );
        if self.close_ask_remember {
            let c = cb_box.center();
            let k = 3.0f32;
            let stroke = egui::Stroke::new(1.5_f32, Color32::from_rgb(235, 242, 255));
            p.line_segment([c + egui::vec2(-k, 0.4), c + egui::vec2(-0.6, k)], stroke);
            p.line_segment([c + egui::vec2(-0.6, k), c + egui::vec2(k + 0.4, -k + 0.2)], stroke);
        }
        p.text(
            egui::pos2(cb_box.right() + 7.0, cb_box.center().y),
            egui::Align2::LEFT_CENTER,
            "记住我的选择，下次不再提示",
            egui::FontId::proportional(11.0),
            if cb.hovered() { C_TEXT } else { C_TEXT_DIM },
        );

        // Two buttons along the bottom: minimize (accent) / quit (danger).
        let bw = (card.width() - 24.0 - 8.0) * 0.5;
        let bh = 23.0;
        let by = card.bottom() - 11.0 - bh;
        let br1 = Rect::from_min_size(egui::pos2(card.left() + 12.0, by), egui::vec2(bw, bh));
        let br2 = Rect::from_min_size(egui::pos2(br1.right() + 8.0, by), egui::vec2(bw, bh));

        let r1 = ui.interact(br1, egui::Id::new("close_min"), egui::Sense::click());
        let hot1 = r1.hovered();
        paint_vgrad(
            &p,
            br1,
            if hot1 { Color32::from_rgb(52, 68, 116) } else { Color32::from_rgb(26, 34, 64) },
            if hot1 { Color32::from_rgb(34, 46, 86) } else { Color32::from_rgb(18, 24, 50) },
        );
        p.rect_stroke(br1, 3.0, egui::Stroke::new(1.0_f32, Color32::from_rgb(74, 94, 150)), egui::StrokeKind::Inside);
        p.text(
            br1.center(),
            egui::Align2::CENTER_CENTER,
            "最小化到托盘",
            egui::FontId::proportional(11.5),
            if hot1 { Color32::from_rgb(190, 216, 255) } else { Color32::from_rgb(146, 194, 255) },
        );

        let r2 = ui.interact(br2, egui::Id::new("close_exit"), egui::Sense::click());
        let hot2 = r2.hovered();
        paint_vgrad(
            &p,
            br2,
            if hot2 { Color32::from_rgb(126, 46, 52) } else { Color32::from_rgb(70, 30, 36) },
            if hot2 { Color32::from_rgb(96, 32, 38) } else { Color32::from_rgb(44, 18, 24) },
        );
        p.rect_stroke(br2, 3.0, egui::Stroke::new(1.0_f32, Color32::from_rgb(158, 76, 84)), egui::StrokeKind::Inside);
        p.text(
            br2.center(),
            egui::Align2::CENTER_CENTER,
            "退出程序",
            egui::FontId::proportional(11.5),
            if hot2 { Color32::from_rgb(255, 214, 214) } else { Color32::from_rgb(255, 178, 178) },
        );

        if r1.clicked() {
            if self.close_ask_remember {
                self.close_action = CloseAction::Minimize;
                self.save_layout();
            }
            self.close_ask = false;
            self.enter_tray(ctx);
        }
        if r2.clicked() {
            if self.close_ask_remember {
                self.close_action = CloseAction::Exit;
                self.save_layout();
            }
            self.close_ask = false;
            *show = false;
        }
        // Keep repainting while the prompt is up (nothing else may animate).
        ctx.request_repaint();
    }


    /// Keyboard shortcuts of the main window.
    ///
    /// Space plays/pauses, the arrow keys seek and change the volume, Ctrl
    /// plus an arrow switches track, and the letter keys toggle the panels.
    fn handle_shortcuts(&mut self, ui: &mut egui::Ui) {
        // The close prompt owns the keyboard while it is up.
        if self.close_ask {
            return;
        }
        // So does the first-run install card.
        #[cfg(target_os = "windows")]
        if self.install_ask {
            return;
        }
        // A focused widget (an open combo box, for instance) keeps the keys.
        if ui.ctx().memory(|m| m.focused()).is_some() {
            return;
        }
        use egui::Key;
        let (space, left, right, up, down, ctrl, key_l, key_p, key_e, key_s, key_m, key_f, key_o) =
            ui.input(|i| {
                (
                    i.key_pressed(Key::Space),
                    i.key_pressed(Key::ArrowLeft),
                    i.key_pressed(Key::ArrowRight),
                    i.key_pressed(Key::ArrowUp),
                    i.key_pressed(Key::ArrowDown),
                    i.modifiers.ctrl,
                    i.key_pressed(Key::L),
                    i.key_pressed(Key::P),
                    i.key_pressed(Key::E),
                    i.key_pressed(Key::S),
                    i.key_pressed(Key::M),
                    i.key_pressed(Key::F),
                    i.key_pressed(Key::O),
                )
            });

        if space {
            if let Some(e) = self.engine.as_mut() {
                e.toggle();
            }
        }
        if ctrl {
            if left {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.prev() {
                        self.notify(err);
                    }
                }
            }
            if right {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.next() {
                        self.notify(err);
                    }
                }
            }
            if key_o {
                self.add_files(ui.ctx());
                return;
            }
            if key_l {
                self.pick_lyric();
                return;
            }
            if key_s {
                let ctx = ui.ctx().clone();
                self.pick_skin(&ctx);
                return;
            }
        } else {
            if left {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.nudge(-5.0) {
                        self.notify(err);
                    }
                }
            }
            if right {
                if let Some(e) = self.engine.as_mut() {
                    if let Err(err) = e.nudge(5.0) {
                        self.notify(err);
                    }
                }
            }
            if up || down {
                let delta = if up { 0.05 } else { -0.05 };
                let v = (self.volume + delta).clamp(0.0, 1.0);
                self.volume = v;
                if let Some(e) = self.engine.as_mut() {
                    e.set_volume(v);
                }
            }
            if key_s {
                if let Some(e) = self.engine.as_mut() {
                    e.stop();
                }
            }
            if key_m {
                let v = if self.volume > 0.0 { 0.0 } else { 1.0 };
                self.volume = v;
                if let Some(e) = self.engine.as_mut() {
                    e.set_volume(v);
                }
            }
            if key_l {
                self.show_lyric = !self.show_lyric;
            }
            if key_p {
                self.show_playlist = !self.show_playlist;
            }
            if key_e {
                self.show_equalizer = !self.show_equalizer;
            }
            if key_f {
                // Next spectrum style.
                let idx = SPECTRUM_STYLES
                    .iter()
                    .position(|s| *s == self.spec_style)
                    .unwrap_or(0);
                self.spec_style = SPECTRUM_STYLES[(idx + 1) % SPECTRUM_STYLES.len()];
            }
        }
    }

    /// Title bar: logo, name, and the three classic window buttons, plus the
    /// whole-group drag handler.
    pub(crate) fn paint_title(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, rect: Rect, show: &mut bool) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_TITLE_TOP, C_TITLE_BOT);
        p.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(70, 92, 150)),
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
        // Windows-style order, left to right: minimise, maximise, close.
        let syms = ["—", "□", "×"];
        let ids = ["min", "max", "close"];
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
            p.rect_stroke(br, 2.0, egui::Stroke::new(1.0_f32, C_BTN_EDGE), egui::StrokeKind::Inside);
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
                        ctx.send_viewport_cmd_to(vp, ViewportCommand::Minimized(true));
                    }
                    1 => {
                        ctx.send_viewport_cmd_to(vp, ViewportCommand::Maximized(!maximized));
                    }
                    _ => self.request_close(ctx, show),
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


    /// Info bar: the current track on the left, elapsed / total on the right.
    pub(crate) fn paint_info(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_INFO_TOP, C_INFO_BOT);
        p.line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(4, 6, 14)),
        );
        let (pos, dur) = match self.engine.as_ref() {
            Some(e) => (e.position(), e.duration()),
            None => (std::time::Duration::ZERO, None),
        };
        let total = dur.map(fmt_time).unwrap_or_else(|| "--:--".into());

        // Left: artist — title, from the file's own tags when it has them.
        let full = self
            .engine
            .as_ref()
            .map(|e| e.current_line())
            .unwrap_or_else(|| "未选择曲目".to_string());
        let font = egui::FontId::proportional(12.0);
        let reserved = 96.0; // room for the time on the right
        let title = truncate_to_width(&p, &full, &font, (rect.width() - reserved).max(40.0));
        p.text(
            egui::pos2(rect.left() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            font,
            C_YELLOW,
        );
        p.text(
            egui::pos2(rect.right() - 8.0, rect.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("{} / {}", fmt_time(pos), total),
            egui::FontId::proportional(13.0),
            Color32::from_rgb(210, 220, 245),
        );
    }


    /// Seek bar, directly above the round transport buttons.
    pub(crate) fn paint_progress(&mut self, ui: &mut egui::Ui, rect: Rect) {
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
                            self.notify(err);
                        }
                    }
                }
            }
        }
    }


    /// Middle band: spectrum on the left, status + volume + PL/EQ/LRC on right.
    pub(crate) fn paint_mid(&mut self, ui: &mut egui::Ui, rect: Rect) {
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
        p.rect_stroke(spec_rect, 3.0, egui::Stroke::new(1.0_f32, Color32::from_rgb(40, 60, 48)), egui::StrokeKind::Inside);
        self.paint_spectrum(ui, spec_rect.shrink(2.0));

        // Right status panel.
        paint_vgrad(&p, side_rect, C_SIDE_TOP, C_SIDE_BOT);
        p.rect_stroke(side_rect, 3.0, egui::Stroke::new(1.0_f32, Color32::from_rgb(80, 90, 150)), egui::StrokeKind::Inside);

        let playing = self.engine.as_ref().map(|e| !e.is_paused()).unwrap_or(false);
        // Same line as the original: "状态: 播放". The old "   立体声" suffix
        // ran underneath the play-mode chip in this narrower panel.
        p.text(
            egui::pos2(side_rect.left() + 8.0, side_rect.top() + 8.0),
            egui::Align2::LEFT_TOP,
            format!("状态: {}   立体声", if playing { "播放" } else { "暂停" }),
            egui::FontId::proportional(11.5),
            C_TEXT,
        );

        // Play mode lives in the bottom message strip (see paint_ctrl) — the
        // side panel is too narrow for it and the chip used to sit on top of
        // the status line.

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

        // PL / EQ / LRC toggles + the play-mode cycle chip. Four equal chips
        // share the row, so the mode control no longer sits on top of the
        // status line or floats alone in the bottom corner.
        let labels = ["PL", "EQ", "LRC"];
        let mode = self
            .engine
            .as_ref()
            .map(|e| e.mode())
            .unwrap_or(PlayMode::Sequential);
        let bw = (side_rect.width() - 16.0 - 12.0) / 4.0;
        let bh = 18.0;
        let by = side_rect.bottom() - bh - 8.0;
        for i in 0..4 {
            let br = Rect::from_min_size(
                egui::pos2(side_rect.left() + 8.0 + i as f32 * (bw + 4.0), by),
                egui::vec2(bw, bh),
            );
            if i == 3 {
                let r = ui
                    .interact(br, egui::Id::new("main_play_mode"), egui::Sense::click())
                    .on_hover_text(format!("播放模式：{}（点击切换）", mode.hint()));
                p.rect_filled(
                    br,
                    2.0,
                    if r.hovered() {
                        Color32::from_rgb(40, 54, 96)
                    } else {
                        Color32::from_rgb(26, 34, 64)
                    },
                );
                p.rect_stroke(
                    br,
                    2.0,
                    egui::Stroke::new(1.0_f32, Color32::from_rgb(74, 94, 150)),
                    egui::StrokeKind::Inside,
                );
                p.text(
                    br.center(),
                    egui::Align2::CENTER_CENTER,
                    mode.label(),
                    egui::FontId::proportional(9.5),
                    Color32::from_rgb(146, 194, 255),
                );
                if r.clicked() {
                    self.cycle_play_mode();
                }
                continue;
            }
            let label = labels[i];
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
            p.rect_stroke(br, 2.0, egui::Stroke::new(1.0_f32, C_BTN_EDGE), egui::StrokeKind::Inside);
            p.text(
                br.center(),
                egui::Align2::CENTER_CENTER,
                label,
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
            // Switch between the hand-painted window and the .skn skin.
            let skin_label = if self.loaded.is_some() {
                if self.skin_mode { "使用经典外观" } else { "使用皮肤外观" }
            } else {
                "使用皮肤外观（未加载皮肤）"
            };
            if ui.add_enabled(self.loaded.is_some(), egui::Button::new(skin_label)).clicked() {
                self.skin_mode = !self.skin_mode;
                self.notify(if self.skin_mode { "已切换到皮肤外观" } else { "已切换到经典外观" });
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
    pub(crate) fn paint_ctrl(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter().clone();
        paint_vgrad(&p, rect, C_CTRL_TOP, C_CTRL_BOT);
        p.line_segment(
            [rect.left_top(), rect.right_top()],
            egui::Stroke::new(1.0_f32, Color32::from_rgb(4, 6, 14)),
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
                                self.notify(err);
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
                                self.notify(err);
                            }
                        }
                    }
                    _ => {
                        self.add_files(ui.ctx());
                    }
                }
            }
        }

        // Message strip: the free space below the round buttons carries the
        // last status message (and any error that is still relevant).
        let error = if !self.engine_error.is_empty() {
            Some(self.engine_error.clone())
        } else if !self.skin_error.is_empty() {
            Some(self.skin_error.clone())
        } else {
            None
        };
        let is_error = error.is_some();
        let message = error.or_else(|| self.status_text().map(|s| s.to_string()));

        if let Some(msg) = message {
            let font = egui::FontId::proportional(10.0);
            let text = truncate_to_width(
                &p,
                &msg,
                &font,
                (rect.width() - 20.0).max(40.0),
            );
            p.text(
                egui::pos2(rect.left() + 10.0, rect.bottom() - 6.0),
                egui::Align2::LEFT_BOTTOM,
                text,
                font,
                if is_error {
                    Color32::from_rgb(255, 118, 108)
                } else {
                    C_TEXT_DIM
                },
            );
        }
    }


}