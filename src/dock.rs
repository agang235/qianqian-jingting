//! Docking for four *independent native OS windows* (egui immediate viewports).
//!
//! Each panel is a real OS window that can be dragged anywhere on the desktop,
//! exactly like the original TTPlayer. On top of that we keep magnetic docking:
//!   * every window (including docked children) can be dragged freely;
//!   * on release, a panel snaps flush to the nearest window edge when within
//!     `SNAP_DIST`, otherwise it just stays where it was dropped;
//!   * dragging the main panel translates the windows currently docked to it
//!     (the merged group), so the stack keeps moving as one unit;
//!   * a child can also be torn off / re-docked with an explicit button.
//!
//! Because each panel is its own OS window, egui does not own its position —
//! the OS does. We read every viewport's `outer_rect` each frame to detect
//! user drags, and move panels programmatically with `ViewportCommand::OuterPosition`.

use eframe::egui::{self, viewport::ViewportCommand, Id, Pos2, Rect, Vec2, ViewportId};

pub const N_PANELS: usize = 4;
pub const MAIN: usize = 0;
pub const PLAYLIST: usize = 1;
pub const LYRIC: usize = 2;
pub const EQUALIZER: usize = 3;

/// Exact native window titles of the four panels, indexed by panel id.
///
/// The titles are unique, so they double as the handle used to find a panel's
/// HWND from the outside (`FindWindowW`).
pub const PANEL_TITLES: [&str; N_PANELS] = ["千千静听", "播放列表", "歌词秀", "均衡器"];

/// Edge-alignment distance in logical points (for re-docking free panels).
const SNAP_DIST: f32 = 5.0;
/// Movement below this is treated as noise, not a drag.
const MOVE_EPS: f32 = 0.75;

/// Stable native-window id for each panel.
pub fn viewport_id(index: usize) -> ViewportId {
    ViewportId::from_hash_of(("tta_panel_viewport", index))
}

/// Legacy egui `Window` id — no longer used for positioning, but kept so old
/// code/tests that reference it still compile.
#[allow(dead_code)]
pub fn window_id(index: usize) -> Id {
    Id::new(("tta_panel", index))
}

pub struct DockManager {
    /// Last position we observed/programmed for each viewport (outer rect min).
    pos: [Option<Pos2>; N_PANELS],
    /// Previous frame's observed position, used to detect user drags.
    prev: [Option<Pos2>; N_PANELS],
    /// True while the panel belongs to the merged group (MAIN is always true).
    docked: [bool; N_PANELS],
    /// Offset from MAIN's position while docked (the panel's "slot").
    slot: [Vec2; N_PANELS],
    dragging: Option<usize>,
    quiet_frames: u8,
    /// Stack the panels exactly once, after all four viewports exist.
    needs_initial_stack: bool,
    /// True on the previous frame if the whole group was being dragged
    /// programmatically (see `translate_group`).
    last_manual_group: bool,
    /// Frames to wait after the initial stack while the OS applies the
    /// position commands — drag detection is suppressed so those programmatic
    /// moves are not mistaken for the user tearing panels off.
    settle_frames: u8,
}

impl Default for DockManager {
    fn default() -> Self {
        Self {
            pos: [None; N_PANELS],
            prev: [None; N_PANELS],
            docked: [true; N_PANELS],
            slot: [Vec2::ZERO; N_PANELS],
            dragging: None,
            quiet_frames: 0,
            needs_initial_stack: true,
            last_manual_group: false,
            settle_frames: 0,
        }
    }
}

#[allow(dead_code)] // some helpers only the tests use
impl DockManager {
    /// Whether a panel is currently part of the merged group.
    pub fn is_docked(&self, index: usize) -> bool {
        self.docked[index]
    }

    /// Read the observed outer-rect top-left of every viewport from egui input.
    fn observed_positions(ctx: &egui::Context) -> [Option<Pos2>; N_PANELS] {
        ctx.input(|i| {
            std::array::from_fn(|idx| {
                i.raw
                    .viewports
                    .get(&viewport_id(idx))
                    .and_then(|v| v.outer_rect)
                    .map(|r| r.min)
            })
        })
    }

    /// Call once per frame, BEFORE showing any of the four viewports.
    /// Returns the list of `OuterPosition` commands to apply this frame.
    ///
    /// When `manual_group` is true, the caller is dragging the whole docked
    /// group itself (via [`translate_group`]) so this method leaves positions
    /// alone — otherwise the per-frame deltas would be mistaken for user drags.
    pub fn begin_frame(
        &mut self,
        ctx: &egui::Context,
        manual_group: bool,
    ) -> Vec<(ViewportId, Pos2)> {
        let cur = Self::observed_positions(ctx);

        // First frame where MAIN has a real rect: stack the panels that exist
        // flush below it, and record their slot offsets relative to MAIN.
        // Panels closed at launch have no window yet, so they only get their
        // slot recorded — that is what places them correctly when the user
        // opens them later.
        if self.needs_initial_stack && cur[MAIN].is_some() {
            let base = Pos2::new(60.0, 60.0);
            // Heights are not known from outer_rect alone on the very first
            // frame reliably, so use the panel default heights. Slots are
            // corrected on the next frames from the real rects.
            let heights = [224.0_f32, 300.0, 180.0, 220.0];
            let mut cmds = Vec::new();
            let mut top = base.y;
            for i in 0..N_PANELS {
                let p = Pos2::new(base.x, top);
                self.docked[i] = true;
                self.slot[i] = p - base;
                if cur[i].is_some() {
                    self.pos[i] = Some(p);
                    self.prev[i] = Some(p);
                    cmds.push((viewport_id(i), p));
                }
                top += heights[i];
            }
            self.needs_initial_stack = false;
            self.settle_frames = 6;
            return cmds;
        }

        // Let the initial stack land before trusting position deltas as drags.
        if self.settle_frames > 0 {
            self.settle_frames -= 1;
            self.prev = cur;
            for i in 0..N_PANELS {
                if cur[i].is_some() {
                    self.pos[i] = cur[i];
                }
            }
            return Vec::new();
        }

        // Smooth hand-off when a programmatic group drag just ended: resync to
        // the real rects for one frame so the drag deltas aren't misread as a
        // user drag of an individual panel.
        let was_manual = self.last_manual_group;
        self.last_manual_group = manual_group;
        if was_manual && !manual_group {
            self.prev = cur;
            for i in 0..N_PANELS {
                if cur[i].is_some() {
                    self.pos[i] = cur[i];
                }
            }
            return Vec::new();
        }
        if manual_group {
            // translate_group() owns every panel position this frame.
            return Vec::new();
        }

        // Which panel changed position since last frame? That is the one the
        // user is dragging (programmatic moves below sync `prev` so they are
        // never mistaken for a user drag).
        let moved = cur.iter().enumerate().find_map(|(i, p)| match (p, self.prev[i]) {
            (Some(a), Some(b)) if (*a - b).length() > MOVE_EPS => Some(i),
            _ => None,
        });

        let mut cmds: Vec<(ViewportId, Pos2)> = Vec::new();

        if let Some(i) = moved {
            if i == MAIN {
                // MAIN is moved either by translate_group() (unified user drag)
                // or programmatically. Never re-derive children from it here:
                // a stale read of MAIN's position would snap them back to the
                // old slots. Group dragging is fully handled above.
                self.pos[MAIN] = cur[MAIN];
                self.dragging = None;
                self.quiet_frames = 0;
            } else {
                // A child panel is being dragged by the user.
                self.dragging = Some(i);
                self.quiet_frames = 0;
                self.pos[i] = cur[i];
            }
        } else if let Some(i) = self.dragging {
            self.quiet_frames += 1;
            if self.quiet_frames >= 2 {
                if i == MAIN {
                    // MAIN is the anchor; refresh slots from real rects.
                    let base = self.pos[MAIN].unwrap_or(Pos2::ZERO);
                    for k in 1..N_PANELS {
                        if self.docked[k] {
                            if let Some(p) = cur[k] {
                                self.slot[k] = p - base;
                            }
                        }
                    }
                } else {
                    // A child panel was dragged by the user. It is free to go
                    // anywhere; on release, snap flush to any nearby window
                    // (not only docked ones), otherwise stay floating.
                    let rects: [Option<Rect>; N_PANELS] = std::array::from_fn(|k| {
                        cur[k].map(|p| {
                            let size = ctx
                                .input(|inp| {
                                    inp.raw
                                        .viewports
                                        .get(&viewport_id(k))
                                        .and_then(|v| v.outer_rect)
                                        .map(|r| r.size())
                                })
                                .unwrap_or(Vec2::new(300.0, 160.0));
                            Rect::from_min_size(p, size)
                        })
                    });
                    if let Some(snapped) = Self::compute_snap(i, &rects) {
                        let base = self.pos[MAIN].unwrap_or(Pos2::ZERO);
                        self.pos[i] = Some(snapped);
                        self.prev[i] = Some(snapped);
                        self.slot[i] = snapped - base;
                        self.docked[i] = true;
                        cmds.push((viewport_id(i), snapped));
                    } else {
                        // Dropped away from everything: leave it floating.
                        self.docked[i] = false;
                        self.pos[i] = cur[i];
                        self.prev[i] = cur[i];
                    }
                }
                self.dragging = None;
                self.quiet_frames = 0;
            }
        }

        // Track the real position for panels we are not actively commanding.
        for i in 0..N_PANELS {
            if self.dragging == Some(i) || cur[i].is_none() {
                continue;
            }
            // If we just emitted a command for i, its `prev` is already synced.
            if cmds.iter().any(|(id, _)| *id == viewport_id(i)) {
                continue;
            }
            if cur[i] != self.prev[i] {
                // A programmatic move that already landed (or an external move).
                self.pos[i] = cur[i];
            } else if self.pos[i].is_none() {
                self.pos[i] = cur[i];
            }
        }
        self.prev = cur;
        for (id, p) in &cmds {
            for i in 0..N_PANELS {
                if viewport_id(i) == *id {
                    self.prev[i] = Some(*p);
                }
            }
        }
        cmds
    }

    /// Translate the whole docked group (MAIN + every docked child) by `delta`.
    ///
    /// This is the unified group drag: MAIN itself is not handed to the OS
    /// window-drag, instead we move all panels ourselves on the same frame with
    /// the same delta, so the stack behaves like one rigid body instead of the
    /// children visibly chasing an OS-dragged main window.
    ///
    /// `ppp` is egui's pixels-per-point: every position is quantised onto the
    /// physical-pixel grid before being sent. Fractional positions get rounded
    /// *differently* by each window's move (logical→physical→logical), and that
    /// rounding disagreement is exactly the visible "shaking" of the panels
    /// while the group is being dragged.
    pub fn translate_group(&mut self, delta: Vec2, ppp: f32) -> Vec<(ViewportId, Pos2)> {
        let quant = |p: Pos2| -> Pos2 {
            egui::pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp)
        };
        let mut cmds = Vec::with_capacity(N_PANELS);
        for i in 0..N_PANELS {
            if i == MAIN || self.docked[i] {
                if let Some(p) = self.pos[i] {
                    let np = quant(p + delta);
                    self.pos[i] = Some(np);
                    self.prev[i] = Some(np);
                    cmds.push((viewport_id(i), np));
                }
            }
        }
        cmds
    }

    /// Apply the position commands returned by `begin_frame`.
    pub fn apply_commands(ctx: &egui::Context, cmds: &[(ViewportId, Pos2)]) {
        for (id, p) in cmds {
            ctx.send_viewport_cmd_to(*id, ViewportCommand::OuterPosition(*p));
            #[cfg(feature = "draglog")]
            eprintln!("[apply] {id:?} -> ({:.1},{:.1}) t={:?}", p.x, p.y, std::time::Instant::now());
        }
    }

    /// Position to use as the initial builder position for a viewport.
    pub fn initial_pos(&self, index: usize) -> Pos2 {
        let base = Pos2::new(60.0, 60.0);
        base + self.slot[index]
    }

    /// Last known on-screen position of a panel (kept up to date while the
    /// viewport exists, and preserved while it is hidden), so a re-opened
    /// panel reappears where the user last moved it instead of at the default
    /// stacked spot.
    pub fn last_pos(&self, index: usize) -> Option<Pos2> {
        self.pos[index]
    }

    /// Snapshot the layout for persistence between runs.
    pub fn snapshot(&self) -> ([Option<Pos2>; N_PANELS], [bool; N_PANELS]) {
        (self.pos, self.docked)
    }

    /// Restore a previously saved layout. Skips entries that were never on
    /// screen (`None`), keeps the default initial-stack behaviour when there
    /// is nothing to restore.
    pub fn restore(&mut self, pos: &[Option<Pos2>; N_PANELS], docked: &[bool; N_PANELS]) {
        let base = pos[MAIN];
        self.pos = *pos;
        self.docked = *docked;
        for i in 0..N_PANELS {
            self.prev[i] = pos[i];
            if let (Some(b), Some(p)) = (base, pos[i]) {
                self.slot[i] = p - b;
            }
        }
        if pos.iter().any(|p| p.is_some()) {
            self.needs_initial_stack = false;
            self.settle_frames = 6;
        }
    }

    /// Force a panel to a position (used for the initial stacked layout).
    pub fn set_pos(&mut self, index: usize, pos: Pos2) {
        self.pos[index] = Some(pos);
        self.prev[index] = Some(pos);
    }

    /// Re-merge every panel into the default stacked group.
    /// Returns commands to apply next frame.
    pub fn reset(&mut self) -> Vec<(ViewportId, Pos2)> {
        self.pos = [None; N_PANELS];
        self.prev = [None; N_PANELS];
        self.docked = [true; N_PANELS];
        self.slot = [Vec2::ZERO; N_PANELS];
        self.dragging = None;
        self.quiet_frames = 0;
        self.needs_initial_stack = true;
        Vec::new()
    }

    /// Toggle a child panel between docked and a free floating window.
    pub fn toggle_dock(&mut self, index: usize) -> Vec<(ViewportId, Pos2)> {
        if index == MAIN || index >= N_PANELS {
            return Vec::new();
        }
        if self.docked[index] {
            let p = self.pos[index].unwrap_or(Pos2::ZERO);
            let target = Pos2::new(p.x + 420.0, p.y + 40.0);
            self.pos[index] = Some(target);
            self.prev[index] = Some(target);
            self.docked[index] = false;
            vec![(viewport_id(index), target)]
        } else {
            let base = self.pos[MAIN].unwrap_or(Pos2::ZERO);
            let target = base + self.slot[index];
            self.pos[index] = Some(target);
            self.prev[index] = Some(target);
            self.docked[index] = true;
            vec![(viewport_id(index), target)]
        }
    }

    /// Translate all docked panels by `delta` (pure helper, used in tests).
    fn shifted_positions(
        pos: &[Option<Pos2>; N_PANELS],
        docked: &[bool; N_PANELS],
        delta: Vec2,
    ) -> [Option<Pos2>; N_PANELS] {
        let mut out = *pos;
        for i in 0..N_PANELS {
            if docked[i] {
                out[i] = out[i].map(|p| p + delta);
            }
        }
        out
    }

    pub fn shifted_positions_for_test(
        pos: &[Option<Pos2>; N_PANELS],
        docked: &[bool; N_PANELS],
        delta: Vec2,
    ) -> [Option<Pos2>; N_PANELS] {
        Self::shifted_positions(pos, docked, delta)
    }

    pub fn compute_snap_for_test(i: usize, rects: &[Option<Rect>; N_PANELS]) -> Option<Pos2> {
        Self::compute_snap(i, rects)
    }

    /// Find the closest edge alignment of panel `i` to any *stationary*
    /// (not-dragged) window. Per the interaction spec, the dragged panel only
    /// snaps **below** or to the **right** of a stationary window — never
    /// above or to its left. Returns `None` when no edge is within
    /// `SNAP_DIST`, i.e. the panel should stay floating.
    fn compute_snap(i: usize, rects: &[Option<Rect>; N_PANELS]) -> Option<Pos2> {
        let r = rects[i]?;
        let mut best: Option<(f32, Pos2)> = None;
        for j in 0..N_PANELS {
            if j == i {
                continue;
            }
            let o = match rects[j] {
                Some(o) => o,
                None => continue,
            };
            // Inclusive on the touching edge: two windows stacked flush
            // (ranges meeting exactly) still count as overlapping, otherwise
            // an exactly-aligned drag would never snap sideways.
            let x_overlap = r.min.x <= o.max.x && r.max.x >= o.min.x;
            let y_overlap = r.min.y <= o.max.y && r.max.y >= o.min.y;

            let mut candidates: Vec<(f32, Pos2)> = Vec::new();
            // Below the stationary window: snap the dragged panel's top edge
            // to the neighbour's bottom edge AND align x to its left edge, so
            // panels line up in one column.
            if x_overlap {
                let d = (r.min.y - o.max.y).abs();
                if d < SNAP_DIST {
                    candidates.push((d, Pos2::new(o.min.x, o.max.y)));
                }
            }
            // To the right of the stationary window: snap the dragged panel's
            // left edge to the neighbour's right edge AND align y to its top.
            if y_overlap {
                let d = (r.min.x - o.max.x).abs();
                if d < SNAP_DIST {
                    candidates.push((d, Pos2::new(o.max.x, o.min.y)));
                }
            }
            for (d, p) in candidates {
                if best.as_ref().map_or(true, |(bd, _)| d < *bd) {
                    best = Some((d, p));
                }
            }
        }
        best.map(|(_, p)| p)
    }
}
