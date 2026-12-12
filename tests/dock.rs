use eframe::egui::{pos2, vec2, Rect};

#[path = "../src/dock.rs"]
mod dock;

fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}

#[test]
fn snaps_below_stationary_when_close() {
    let mut rects: [Option<Rect>; dock::N_PANELS] = [None, None, None, None];
    // Stationary playlist on top (bottom = 550); MAIN dragged to 4px below it.
    rects[dock::PLAYLIST] = Some(rect(40.0, 250.0, 300.0, 300.0));
    rects[dock::MAIN] = Some(rect(44.0, 554.0, 300.0, 200.0));
    let snapped = dock::DockManager::compute_snap_for_test(dock::MAIN, &rects);
    let p = snapped.expect("should snap");
    assert!((p.y - 550.0).abs() < 0.01, "y was {}", p.y);
    assert!((p.x - 40.0).abs() < 0.01, "x was {}", p.x);
}

#[test]
fn no_snap_above_stationary() {
    // Dragged ABOVE the stationary window: per spec it must NOT snap there.
    let mut rects: [Option<Rect>; dock::N_PANELS] = [None, None, None, None];
    rects[dock::PLAYLIST] = Some(rect(40.0, 550.0, 300.0, 300.0)); // top = 550
    rects[dock::MAIN] = Some(rect(40.0, 546.0, 300.0, 200.0)); // bottom = 746, 4px overlap zone
    assert!(dock::DockManager::compute_snap_for_test(dock::MAIN, &rects).is_none());
}

#[test]
fn snaps_right_of_stationary_when_close() {
    let mut rects: [Option<Rect>; dock::N_PANELS] = [None, None, None, None];
    // Stationary playlist on the left (right = 340); MAIN dragged to 4px right.
    rects[dock::PLAYLIST] = Some(rect(40.0, 50.0, 300.0, 200.0));
    rects[dock::MAIN] = Some(rect(344.0, 60.0, 300.0, 200.0));
    let p = dock::DockManager::compute_snap_for_test(dock::MAIN, &rects).unwrap();
    assert!((p.x - 340.0).abs() < 0.01, "x was {}", p.x);
    assert!((p.y - 50.0).abs() < 0.01, "y was {}", p.y);
}

#[test]
fn no_snap_when_far_apart() {
    let mut rects: [Option<Rect>; dock::N_PANELS] = [None, None, None, None];
    rects[dock::MAIN] = Some(rect(0.0, 0.0, 300.0, 200.0));
    rects[dock::PLAYLIST] = Some(rect(0.0, 500.0, 300.0, 200.0));
    assert!(dock::DockManager::compute_snap_for_test(dock::MAIN, &rects).is_none());
}

#[test]
fn group_drag_moves_docked_panels_but_not_torn_off_ones() {
    // MAIN and PLAYLIST are docked; LYRIC was torn off; EQUALIZER docked.
    let pos: [Option<_>; dock::N_PANELS] = [
        Some(pos2(40.0, 40.0)),
        Some(pos2(40.0, 290.0)),
        Some(pos2(400.0, 100.0)), // torn off
        Some(pos2(40.0, 590.0)),
    ];
    let docked = [true, true, false, true];
    let delta = vec2(25.0, -10.0);

    let out = dock::DockManager::shifted_positions_for_test(&pos, &docked, delta);

    // Docked panels translate by exactly delta.
    assert_eq!(out[dock::MAIN], Some(pos2(65.0, 30.0)));
    assert_eq!(out[dock::PLAYLIST], Some(pos2(65.0, 280.0)));
    assert_eq!(out[dock::EQUALIZER], Some(pos2(65.0, 580.0)));
    // Torn-off panel does NOT move with the group.
    assert_eq!(out[dock::LYRIC], Some(pos2(400.0, 100.0)));
}

#[test]
fn whole_group_moves_together_when_all_docked() {
    let pos: [Option<_>; dock::N_PANELS] = [
        Some(pos2(40.0, 40.0)),
        Some(pos2(40.0, 290.0)),
        Some(pos2(40.0, 590.0)),
        Some(pos2(40.0, 770.0)),
    ];
    let docked = [true; dock::N_PANELS];
    let out = dock::DockManager::shifted_positions_for_test(&pos, &docked, vec2(0.0, 100.0));
    for i in 0..dock::N_PANELS {
        assert_eq!(out[i].unwrap().y - pos[i].unwrap().y, 100.0);
        assert_eq!(out[i].unwrap().x, pos[i].unwrap().x);
    }
}
