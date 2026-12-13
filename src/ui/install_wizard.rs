//! The first-run "安装千千静听" card.
//!
//! Same visual language as the close prompt: a dim scrim over the main window
//! and a small dark card with a header strip. It offers a per-user install
//! (no UAC), shows progress while the copy/shortcut work happens on a worker
//! thread, and finally reports success or the error.

use eframe::egui;
use egui::{Color32, Rect, Vec2};

use crate::app::{InstallPhase, PlayerApp};
use crate::install;
use crate::ui::theme::*;

const C_CARD: Color32 = Color32::from_rgb(24, 28, 54);
const C_HEAD: Color32 = Color32::from_rgb(46, 54, 96);
const C_HINT: Color32 = Color32::from_rgb(118, 128, 158);
const C_OK: Color32 = Color32::from_rgb(120, 205, 255);
const C_ERR: Color32 = Color32::from_rgb(255, 150, 150);


impl PlayerApp {
    /// Draw the install card (no-op when it is not on screen).
    pub(crate) fn paint_install_dialog(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if !self.install_ask {
            return;
        }
        let p = ui.painter().clone();
        let full = ui.max_rect();

        // Scrim: dims the player and swallows every click behind the card.
        p.rect_filled(full, 0.0, Color32::from_black_alpha(160));
        let scrim = ui.interact(full, egui::Id::new("install_scrim"), egui::Sense::click());
        let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));

        let card_w = (full.width() - 26.0).clamp(292.0, 336.0);
        let card_h = (full.height() - 22.0).clamp(178.0, 202.0);
        let card = Rect::from_center_size(full.center(), Vec2::new(card_w, card_h));

        // Chrome: shadow, body, header strip, hairlines, border.
        p.rect_filled(
            Rect::from_min_size(card.min + Vec2::new(0.0, 3.0), card.size()).expand(2.0),
            8.0,
            Color32::from_black_alpha(110),
        );
        p.rect_filled(card, 6.0, C_CARD);
        let head = Rect::from_min_size(card.min, Vec2::new(card.width(), 25.0));
        p.rect_filled(
            head,
            egui::CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 },
            C_HEAD,
        );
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

        let title = match &self.install_phase {
            InstallPhase::Ask => "安装千千静听",
            InstallPhase::Busy => "正在安装…",
            InstallPhase::Done => "安装完成",
            InstallPhase::Failed(_) => "安装未完成",
        };
        p.text(
            egui::pos2(head.left() + 11.0, head.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(12.5),
            C_TEXT,
        );
        p.text(
            egui::pos2(head.right() - 10.0, head.center().y),
            egui::Align2::RIGHT_CENTER,
            format!("v{}", install::VERSION),
            egui::FontId::proportional(10.0),
            C_TEXT_DIM,
        );

        let left = card.left() + 13.0;
        let right = card.right() - 13.0;
        let inner_w = right - left;
        // Bottom-anchored rows: the card can be squeezed when the main window
        // is at its minimum height, so the tick box and hint hang off the
        // button row instead of off a fixed offset.
        let by = card.bottom() - 12.0 - 24.0;
        let tick_y = by - 16.0;
        let hint_y = tick_y - 18.0;

        match self.install_phase {
            InstallPhase::Ask => {
                p.text(
                    egui::pos2(left, head.bottom() + 14.0),
                    egui::Align2::LEFT_CENTER,
                    "单文件程序 · 装到当前用户目录，无需管理员权限",
                    egui::FontId::proportional(10.5),
                    C_TEXT_DIM,
                );
                let dir = install::install_dir()
                    .map(|d| d.display().to_string())
                    .unwrap_or_else(|| "本地用户程序目录".into());
                p.text(
                    egui::pos2(left, head.bottom() + 29.0),
                    egui::Align2::LEFT_CENTER,
                    truncate_to_width(
                        &p,
                        &dir,
                        &egui::FontId::monospace(9.0),
                        inner_w,
                    ),
                    egui::FontId::monospace(9.0),
                    C_HINT,
                );

                // Two shortcut options, then the "don't ask again" tick.
                if self.install_checkbox(ui, &p, left, head.bottom() + 47.0, self.install_desktop, "创建桌面快捷方式", 0) {
                    self.install_desktop = !self.install_desktop;
                }
                if self.install_checkbox(ui, &p, left, head.bottom() + 66.0, self.install_startmenu, "添加到开始菜单", 1) {
                    self.install_startmenu = !self.install_startmenu;
                }
                p.text(
                    egui::pos2(left, hint_y),
                    egui::Align2::LEFT_CENTER,
                    "装完可在「设置 → 应用」或开始菜单里卸载",
                    egui::FontId::proportional(9.5),
                    C_HINT,
                );
                if self.install_checkbox(
                    ui,
                    &p,
                    left,
                    tick_y,
                    self.install_portable_tick,
                    "以后不再提示（直接用便携版）",
                    2,
                ) {
                    self.install_portable_tick = !self.install_portable_tick;
                }

                let bw = (inner_w - 8.0) * 0.5;
                let b1 = Rect::from_min_size(egui::pos2(left, by), Vec2::new(bw, 24.0));
                let b2 = Rect::from_min_size(egui::pos2(b1.right() + 8.0, by), Vec2::new(bw, 24.0));
                let later = paint_button(ui, &p, b1, "以后再说", ButtonKind::Ghost, "install_later");
                let now = paint_button(ui, &p, b2, "立即安装", ButtonKind::Accent, "install_now");

                if now || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    self.install_phase = InstallPhase::Busy;
                    self.install_step = "正在准备…";
                    self.install_portable_tick = false;
                    #[cfg(target_os = "windows")]
                    install::install_async(self.install_desktop, self.install_startmenu, true);
                }
                if later {
                    if self.install_portable_tick {
                        self.install_choice = crate::app::InstallChoice::Portable;
                        self.save_layout();
                    }
                    self.install_ask = false;
                }
            }

            InstallPhase::Busy => {
                p.text(
                    egui::pos2(left, head.bottom() + 22.0),
                    egui::Align2::LEFT_CENTER,
                    if self.install_step.is_empty() { "正在安装…" } else { self.install_step },
                    egui::FontId::proportional(11.5),
                    C_TEXT,
                );
                // Indeterminate bar: a highlight sliding left→right.
                let bar = Rect::from_min_size(
                    egui::pos2(left, head.bottom() + 40.0),
                    Vec2::new(inner_w, 6.0),
                );
                p.rect_filled(bar, 3.0, Color32::from_rgb(14, 18, 38));
                p.rect_stroke(
                    bar,
                    3.0,
                    egui::Stroke::new(1.0_f32, Color32::from_rgb(56, 68, 112)),
                    egui::StrokeKind::Inside,
                );
                let t = ui.input(|i| i.time) as f32;
                let phase = (t * 0.55).fract();
                let seg_w = bar.width() * 0.34;
                let x = bar.left() + (bar.width() + seg_w) * phase - seg_w;
                let seg = Rect::from_min_max(
                    egui::pos2(x.max(bar.left()), bar.top()),
                    egui::pos2((x + seg_w).min(bar.right()), bar.bottom()),
                );
                if seg.width() > 0.0 {
                    paint_hgrad(
                        &p,
                        seg,
                        Color32::from_rgb(50, 96, 178),
                        Color32::from_rgb(120, 205, 255),
                    );
                }
                p.text(
                    egui::pos2(left, head.bottom() + 58.0),
                    egui::Align2::LEFT_CENTER,
                    "复制程序、创建快捷方式并登记卸载信息，稍等片刻",
                    egui::FontId::proportional(9.5),
                    C_HINT,
                );
                ctx.request_repaint();
            }

            InstallPhase::Done => {
                let exe = install::installed_exe().map(|p| p.display().to_string()).unwrap_or_default();
                let cy = head.bottom() + 17.0;
                let cc = egui::pos2(left + 6.0, cy);
                p.circle_filled(cc, 7.0, Color32::from_rgb(28, 62, 104));
                p.circle_stroke(cc, 7.0, egui::Stroke::new(1.2_f32, C_OK));
                let t = egui::Stroke::new(1.6_f32, C_OK);
                p.line_segment([cc + Vec2::new(-3.4, 0.4), cc + Vec2::new(-0.8, 3.0)], t);
                p.line_segment([cc + Vec2::new(-0.8, 3.0), cc + Vec2::new(3.6, -2.8)], t);
                p.text(
                    egui::pos2(left + 19.0, cy),
                    egui::Align2::LEFT_CENTER,
                    "已安装到本机，可以关掉这个临时副本了",
                    egui::FontId::proportional(10.5),
                    C_TEXT,
                );
                p.text(
                    egui::pos2(left, head.bottom() + 34.0),
                    egui::Align2::LEFT_CENTER,
                    truncate_to_width(&p, &exe, &egui::FontId::monospace(9.0), inner_w),
                    egui::FontId::monospace(9.0),
                    C_HINT,
                );
                let mut notes = String::new();
                if self.install_desktop {
                    notes.push_str("桌面快捷方式");
                }
                if self.install_startmenu {
                    if !notes.is_empty() {
                        notes.push_str(" · ");
                    }
                    notes.push_str("开始菜单项");
                }
                if !notes.is_empty() {
                    p.text(
                        egui::pos2(left, head.bottom() + 50.0),
                        egui::Align2::LEFT_CENTER,
                        format!("已创建{notes}，并可在「设置 → 应用」里卸载"),
                        egui::FontId::proportional(9.5),
                        C_HINT,
                    );
                }

                let by = card.bottom() - 12.0 - 24.0;
                let bw = (inner_w - 8.0) * 0.5;
                let b1 = Rect::from_min_size(egui::pos2(left, by), Vec2::new(bw, 24.0));
                let b2 = Rect::from_min_size(egui::pos2(b1.right() + 8.0, by), Vec2::new(bw, 24.0));
                let stay = paint_button(ui, &p, b1, "留在这里", ButtonKind::Ghost, "install_stay");
                let launch = paint_button(ui, &p, b2, "启动已安装版", ButtonKind::Accent, "install_launch");
                if stay {
                    self.install_ask = false;
                }
                if launch {
                    if let Some(exe) = install::installed_exe() {
                        self.save_layout();
                        install::relaunch_installed(&exe);
                    }
                }
            }

            InstallPhase::Failed(ref err) => {
                p.text(
                    egui::pos2(left, head.bottom() + 16.0),
                    egui::Align2::LEFT_CENTER,
                    truncate_to_width(&p, err, &egui::FontId::proportional(10.5), inner_w),
                    egui::FontId::proportional(10.5),
                    C_ERR,
                );
                p.text(
                    egui::pos2(left, head.bottom() + 34.0),
                    egui::Align2::LEFT_CENTER,
                    "可以关掉这个副本，继续以便携方式使用。",
                    egui::FontId::proportional(9.5),
                    C_HINT,
                );
                let by = card.bottom() - 12.0 - 24.0;
                let b = Rect::from_min_size(egui::pos2(left, by), Vec2::new(inner_w, 24.0));
                if paint_button(ui, &p, b, "关闭", ButtonKind::Ghost, "install_close_err") {
                    self.install_ask = false;
                    self.install_phase = InstallPhase::Ask;
                }
            }
        }

        // Clicking the scrim or pressing Esc just dismisses the card.
        if (scrim.clicked() || esc) && !matches!(self.install_phase, InstallPhase::Busy) {
            self.install_ask = false;
            if matches!(self.install_phase, InstallPhase::Failed(_)) {
                self.install_phase = InstallPhase::Ask;
            }
        }
    }

    /// One 12×12 tick box with a label; returns true when it was hit.
    fn install_checkbox(
        &self,
        ui: &egui::Ui,
        p: &egui::Painter,
        x: f32,
        y: f32,
        on: bool,
        label: &str,
        id: u8,
    ) -> bool {
        let font = egui::FontId::proportional(10.5);
        let box_rect = Rect::from_min_size(egui::pos2(x, y - 6.0), Vec2::splat(12.0));
        let text_w = p
            .layout_no_wrap(label.to_owned(), font.clone(), C_TEXT_DIM)
            .rect
            .width();
        let hit = ui.interact(
            Rect::from_min_size(
                egui::pos2(x - 2.0, y - 9.0),
                Vec2::new(text_w + 24.0, 18.0),
            ),
            egui::Id::new(("install_cb", id)),
            egui::Sense::click(),
        );
        p.rect_filled(
            box_rect,
            2.5,
            if on { Color32::from_rgb(72, 108, 190) } else { Color32::from_rgb(18, 22, 42) },
        );
        p.rect_stroke(
            box_rect,
            2.5,
            egui::Stroke::new(
                1.0_f32,
                if hit.hovered() { Color32::from_rgb(150, 176, 240) } else { Color32::from_rgb(96, 116, 180) },
            ),
            egui::StrokeKind::Inside,
        );
        if on {
            let c = box_rect.center();
            let k = 3.0f32;
            let st = egui::Stroke::new(1.5_f32, Color32::from_rgb(235, 242, 255));
            p.line_segment([c + Vec2::new(-k, 0.4), c + Vec2::new(-0.6, k)], st);
            p.line_segment([c + Vec2::new(-0.6, k), c + Vec2::new(k + 0.4, -k + 0.2)], st);
        }
        p.text(
            egui::pos2(box_rect.right() + 7.0, y),
            egui::Align2::LEFT_CENTER,
            label,
            font,
            if hit.hovered() { C_TEXT } else { C_TEXT_DIM },
        );
        hit.clicked()
    }
}


#[derive(Clone, Copy)]
enum ButtonKind {
    Accent,
    Ghost,
}

/// Rounded button; returns true on click.
fn paint_button(
    ui: &egui::Ui,
    p: &egui::Painter,
    rect: Rect,
    label: &str,
    kind: ButtonKind,
    id: &str,
) -> bool {
    let r = ui.interact(rect, egui::Id::new(id), egui::Sense::click());
    let hot = r.hovered();
    match kind {
        ButtonKind::Accent => {
            paint_vgrad(
                p,
                rect,
                if hot { Color32::from_rgb(64, 108, 178) } else { Color32::from_rgb(38, 74, 134) },
                if hot { Color32::from_rgb(40, 78, 142) } else { Color32::from_rgb(24, 50, 100) },
            );
            p.rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(1.0_f32, Color32::from_rgb(96, 148, 220)),
                egui::StrokeKind::Inside,
            );
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(11.5),
                if hot { Color32::from_rgb(240, 248, 255) } else { Color32::from_rgb(206, 226, 255) },
            );
        }
        ButtonKind::Ghost => {
            paint_vgrad(
                p,
                rect,
                if hot { Color32::from_rgb(52, 58, 90) } else { Color32::from_rgb(30, 34, 60) },
                if hot { Color32::from_rgb(36, 40, 70) } else { Color32::from_rgb(20, 24, 46) },
            );
            p.rect_stroke(
                rect,
                4.0,
                egui::Stroke::new(1.0_f32, Color32::from_rgb(74, 86, 138)),
                egui::StrokeKind::Inside,
            );
            p.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(11.5),
                if hot { C_TEXT } else { Color32::from_rgb(170, 182, 214) },
            );
        }
    }
    r.clicked()
}
