//! Headless interaction tests for the playlist rows.
//!
//! The clicks are real: synthetic pointer events are fed through
//! `egui::Context::run` against the same widget layout the playlist uses (a
//! scrolling list of clickable strips), and the resulting clicks are put
//! through the same [`rowclick::ClickMemory`] the app uses. So these tests
//! pin down the actual rule — a single click only picks a row, a double
//! click starts it — end to end, including the tricky case of clicking two
//! different rows in quick succession.

#[path = "../src/ui/rowclick.rs"]
mod rowclick;

use eframe::egui;

use rowclick::RowClick;

/// Height of one playlist row, mirroring `src/ui/panels.rs`.
const ROW_H: f32 = 38.0;

/// A scrolling list of clickable rows, driven by synthetic mouse events.
struct List {
    ctx: egui::Context,
    time: f64,
    rows: usize,
    /// Rect of every row, as of the last pass.
    rects: Vec<egui::Rect>,
    /// Where the pointer is aimed.
    aim: egui::Pos2,
    /// What the last click meant.
    last: RowClick,
    /// The click memory, kept across frames just like the app does.
    clicks: rowclick::ClickMemory,
}

impl List {
    fn new(rows: usize) -> Self {
        let ctx = egui::Context::default();
        // The same window the app installs: egui's 300 ms default is tight
        // when the pointer has to travel across a list.
        ctx.options_mut(|o| o.input_options.max_double_click_delay = 0.45);
        Self {
            ctx,
            time: 0.0,
            rows,
            rects: Vec::new(),
            aim: egui::Pos2::ZERO,
            last: RowClick::Select,
            clicks: rowclick::ClickMemory::new(),
        }
    }

    /// Run one frame, advancing the clock by `dt` seconds.
    fn frame(&mut self, events: Vec<egui::Event>, dt: f64) {
        self.time += dt;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320.0, 400.0),
            )),
            events,
            time: Some(self.time),
            ..Default::default()
        };
        let rows = self.rows;
        let mut rects = Vec::new();
        let mut clicks = self.clicks;
        let mut last = RowClick::Select;
        let _ = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for row in 0..rows {
                            let (_, resp) = ui.allocate_exact_size(
                                egui::vec2(ui.available_width(), ROW_H),
                                egui::Sense::click(),
                            );
                            rects.push(resp.rect);
                            if resp.clicked() {
                                let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) else {
                                    continue;
                                };
                                let time = ctx.input(|i| i.time);
                                let max_delay =
                                    ctx.options(|o| o.input_options.max_double_click_delay);
                                last = clicks.on_click(row, pos, time, max_delay);
                            }
                        }
                    });
            });
        });
        self.rects = rects;
        self.last = last;
        self.clicks = clicks;
    }

    /// Build the list once so the row positions are known, then aim at the
    /// second row.
    fn aim_at_second_row(&mut self) {
        self.frame(Vec::new(), 1.0 / 60.0);
        assert!(self.rects.len() >= 2, "the list should have at least two rows");
        self.aim = self.rects[1].center();
    }

    /// Press and release once. The release is the frame the click lands on.
    fn click(&mut self) {
        let pos = self.aim;
        self.frame(vec![egui::Event::PointerMoved(pos)], 1.0 / 60.0);
        self.frame(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::default(),
            }],
            1.0 / 60.0,
        );
        self.frame(
            vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }],
            1.0 / 60.0,
        );
    }
}


#[test]
fn a_single_click_only_selects_the_row() {
    let mut list = List::new(5);
    list.aim_at_second_row();
    list.click();
    assert_eq!(list.last, RowClick::Select, "one click must not start playback");
}


#[test]
fn a_double_click_plays_the_row() {
    let mut list = List::new(5);
    list.aim_at_second_row();
    list.click();
    assert_eq!(list.last, RowClick::Select);
    list.click();
    assert_eq!(list.last, RowClick::Play, "the second click of a pair must play");
}


#[test]
fn two_slow_clicks_are_not_a_double_click() {
    let mut list = List::new(5);
    list.aim_at_second_row();
    list.click();
    // Let the double-click window lapse before the next click.
    list.frame(Vec::new(), 0.6);
    list.click();
    assert_eq!(
        list.last,
        RowClick::Select,
        "two clicks that are too far apart are two single clicks"
    );
}


#[test]
fn clicking_another_row_quickly_does_not_start_it() {
    let mut list = List::new(5);
    list.aim_at_second_row();
    list.click();
    // Aim at the third row and click it once, well within the double-click
    // window. egui itself would call this a double click, because it counts
    // clicks by time only — the row has to be part of the test.
    list.aim = list.rects[2].center();
    list.click();
    assert_eq!(
        list.last,
        RowClick::Select,
        "picking a different row must not start it playing"
    );
}
