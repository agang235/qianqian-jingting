//! Verify the skin loader against the 64 shipped TTPlayer skins.

use std::fs;
use std::path::PathBuf;

#[path = "../src/skin.rs"]
mod skin;

fn skin_dir() -> PathBuf {
    PathBuf::from(r"C:\Program Files (x86)\千千静听\Skin")
}

#[test]
fn loads_all_shipped_skins() {
    let dir = skin_dir();
    if !dir.is_dir() {
        eprintln!("skin directory not present, skipping");
        return;
    }
    let files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|s| s.to_str())
            .map(|s| s.eq_ignore_ascii_case("skn"))
            .unwrap_or(false))
        .collect();
    assert!(files.len() >= 60, "expected 64 skins, found {}", files.len());

    let mut total_controls = 0usize;
    let mut with_background = 0usize;
    for path in &files {
        let loaded = skin::load(path).unwrap_or_else(|e| panic!("failed to load {}: {e}", path.display()));
        assert!(!loaded.name.is_empty(), "{} has empty name", path.display());
        assert!(!loaded.player.controls.is_empty(), "{} has no controls", path.display());
        total_controls += loaded.player.controls.len();
        if let Some(bg) = &loaded.player.image {
            assert!(loaded.asset(bg).is_some(), "{} missing background {bg}", path.display());
            with_background += 1;
        }
        // Every action control should carry a rectangle so it can be clicked.
        for c in &loaded.player.controls {
            if skin::is_action_tag(&c.tag) {
                assert!(c.rect.is_some(), "{} control {} has no position", path.display(), c.tag);
            }
        }
    }
    assert!(with_background >= files.len() / 2, "too few skins with a player background");
    assert!(total_controls > 500, "expected many controls across skins, got {total_controls}");
    println!("OK: {} skins, {} controls, {} with background", files.len(), total_controls, with_background);
}

#[test]
fn blue_dawn_has_expected_controls() {
    let path = skin_dir().join("Blue Dawn.skn");
    if !path.is_file() { return; }
    let s = skin::load(&path).expect("load Blue Dawn");
    assert_eq!(s.name, "BlueDawn");
    let tags: Vec<&str> = s.player.controls.iter().map(|c| c.tag.as_str()).collect();
    for expected in ["play", "pause", "stop", "prev", "next", "volume", "progress"] {
        assert!(tags.contains(&expected), "missing control {expected}");
    }
    // play button in Blue Dawn is at 131,131,180,180.
    let play = s.player.controls.iter().find(|c| c.tag == "play").unwrap();
    let r = play.rect.as_ref().unwrap();
    assert_eq!((r.left, r.top, r.right, r.bottom), (131, 131, 180, 180));
}
