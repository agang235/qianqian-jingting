//! How a click on a playlist row is interpreted.
//!
//! The rule is deliberately tiny but load-bearing: a single click only
//! *picks* the row, playback follows a **double** click — the behaviour of
//! the original 千千静听. It lives in its own module so it can be unit
//! tested without dragging in the whole UI.

use eframe::egui::Pos2;

/// What a click on a playlist row means.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowClick {
    /// A single click: the row is picked, but playback does not change.
    Select,
    /// A double click: the row starts playing.
    Play,
}

/// How far apart two clicks may be and still count as a double click.
const MAX_TRAVEL: f32 = 10.0;

/// Remembers the last click so the next one can be told apart from it.
///
/// egui's own `Response::double_clicked()` counts clicks by **time only**:
/// two clicks on two *different* rows within the window look exactly like a
/// double click on the second one. For a playlist that is wrong — the user
/// who quickly picks two different rows does not want the second one to
/// start playing — so the row and the spot have to be part of the test.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClickMemory {
    /// The last click: row index, position and time.
    last: Option<(usize, Pos2, f64)>,
}

impl ClickMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Interpret a click on `row` at `pos` and remember it.
    ///
    /// `max_delay` is the double-click window in seconds; `time` is the
    /// monotonic clock egui uses.
    pub fn on_click(
        &mut self,
        row: usize,
        pos: Pos2,
        time: f64,
        max_delay: f64,
    ) -> RowClick {
        let is_double = self.last.is_some_and(|(r, p, t)| {
            r == row && (time - t) <= max_delay && p.distance(pos) <= MAX_TRAVEL
        });
        self.last = Some((row, pos, time));
        if is_double {
            RowClick::Play
        } else {
            RowClick::Select
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: f32) -> Pos2 {
        Pos2::new(x, 0.0)
    }

    #[test]
    fn two_quick_clicks_on_the_same_row_play() {
        let mut mem = ClickMemory::new();
        assert_eq!(mem.on_click(2, pos(10.0), 0.0, 0.45), RowClick::Select);
        assert_eq!(mem.on_click(2, pos(10.0), 0.2, 0.45), RowClick::Play);
    }

    #[test]
    fn two_quick_clicks_on_different_rows_only_select() {
        let mut mem = ClickMemory::new();
        assert_eq!(mem.on_click(2, pos(10.0), 0.0, 0.45), RowClick::Select);
        assert_eq!(mem.on_click(3, pos(10.0), 0.2, 0.45), RowClick::Select);
    }

    #[test]
    fn two_slow_clicks_on_the_same_row_only_select() {
        let mut mem = ClickMemory::new();
        assert_eq!(mem.on_click(2, pos(10.0), 0.0, 0.45), RowClick::Select);
        assert_eq!(mem.on_click(2, pos(10.0), 0.9, 0.45), RowClick::Select);
    }

    #[test]
    fn clicks_far_apart_on_the_same_row_only_select() {
        let mut mem = ClickMemory::new();
        assert_eq!(mem.on_click(2, pos(10.0), 0.0, 0.45), RowClick::Select);
        assert_eq!(mem.on_click(2, pos(200.0), 0.1, 0.45), RowClick::Select);
    }
}
