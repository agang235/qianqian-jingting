use std::time::Duration;

#[path = "../src/lyric.rs"]
mod lyric;

use lyric::Lyric;

#[test]
fn parses_ttpplayer_id_tags() {
    // Exact tag syntax found in TTPlayer.exe: [ti:%s] [ar:%s] [al:%s] [by:%s] [offset:
    let lrc = "[ti:Test Song]\n[ar:Some Artist]\n[al:Album]\n[by:editor]\n[offset:500]\n[00:01.00]hello";
    let l = Lyric::parse(lrc);
    assert_eq!(l.meta.title.as_deref(), Some("Test Song"));
    assert_eq!(l.meta.artist.as_deref(), Some("Some Artist"));
    assert_eq!(l.meta.album.as_deref(), Some("Album"));
    assert_eq!(l.meta.by.as_deref(), Some("editor"));
    assert_eq!(l.meta.offset_ms, 500);
    assert_eq!(l.lines.len(), 1);
    // [00:01.00] with [offset:500] => max(0, 1.00 - 0.50) = 0.50s
    assert_eq!(l.lines[0].time, Duration::from_millis(500));
}

#[test]
fn parses_timestamps_and_multiple_tags() {
    let lrc = "[00:00.50]first\n[00:01.25][00:03.00]shared line\n[01:02.999]last";
    let l = Lyric::parse(lrc);
    // 1 line + 2 timestamps on the shared line + 1 line = 4
    assert_eq!(l.lines.len(), 4);
    assert_eq!(l.lines[0].text, "first");
    assert_eq!(l.lines[0].time, Duration::from_millis(500));
    assert_eq!(l.lines[1].time, Duration::from_millis(1250));
    assert_eq!(l.lines[2].time, Duration::from_millis(3000));
    assert_eq!(l.lines[2].text, "shared line");
    assert_eq!(l.lines[3].time, Duration::from_millis(62_999));
    assert_eq!(l.lines[3].text, "last");
}

#[test]
fn negative_offset_shifts_later() {
    let lrc = "[offset:-1000]\n[00:02.00]line";
    let l = Lyric::parse(lrc);
    assert_eq!(l.meta.offset_ms, -1000);
    assert_eq!(l.lines[0].time, Duration::from_millis(3000));
}

#[test]
fn index_at_returns_active_line() {
    let lrc = "[00:00.00]a\n[00:01.00]b\n[00:02.00]c";
    let l = Lyric::parse(lrc);
    assert_eq!(l.index_at(Duration::ZERO), Some(0));
    assert_eq!(l.index_at(Duration::from_millis(999)), Some(0));
    assert_eq!(l.index_at(Duration::from_secs(1)), Some(1));
    assert_eq!(l.index_at(Duration::from_millis(1999)), Some(1));
    assert_eq!(l.index_at(Duration::from_secs(5)), Some(2));
}

#[test]
fn ignores_metadata_and_blank_lines() {
    let lrc = "\r\n[ti:x]\r\n\r\n[00:01.00]real lyric\r\nnot a timestamp\r\n";
    let l = Lyric::parse(lrc);
    assert_eq!(l.lines.len(), 1);
    assert_eq!(l.lines[0].text, "real lyric");
}

#[test]
fn sorts_lines_and_handles_empty() {
    let l = Lyric::parse("[00:05.00]later\n[00:01.00]earlier");
    assert_eq!(l.lines[0].text, "earlier");
    assert_eq!(l.lines[1].text, "later");
    let empty = Lyric::parse("[ti:only meta]");
    assert!(empty.lines.is_empty());
    assert_eq!(empty.index_at(Duration::ZERO), None);
}
