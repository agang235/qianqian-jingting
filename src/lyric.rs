//! .lrc lyric parser, aligned with TTPlayer 6.x.
//!
//! Format evidence extracted from the original TTPlayer.exe (UTF-16 strings):
//!   [ti:%s]  [ar:%s]  [al:%s]  [by:%s]  [offset:
//! The binary also contains `CLyricCtrl::Run`, `.lrc`, `Lyric.xml`,
//! `ttplayer_lyric`, `LYRICSBEGIN`, `LYRICS200` (network lyric protocol).
//! Actual parsing lives in the main executable; `ttp_lrcsh.dll` only downloads.
//!
//! Supported syntax (standard LRC, as used by TTPlayer):
//!   [ti:title] [ar:artist] [al:album] [by:editor] [offset:±milliseconds]
//!   [mm:ss.xx]text          (xx = hundredths, xxx = thousandths of a second)
//!   [00:12.00][00:24.00]text (one line with several timestamps)
//!   [offset:] shifts every timestamp; positive values make lyrics appear earlier.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct LyricMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub by: Option<String>,
    pub offset_ms: i64,
}

#[derive(Debug, Clone)]
pub struct LyricLine {
    pub time: Duration,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct Lyric {
    pub meta: LyricMeta,
    /// Sorted by time, timestamps already adjusted by [offset:].
    pub lines: Vec<LyricLine>,
}

impl Lyric {
    /// Parse LRC text (caller handles file encoding).
    pub fn parse(text: &str) -> Lyric {
        let mut meta = LyricMeta::default();
        let mut raw: Vec<(Duration, String)> = Vec::new();

        for line in text.lines() {
            let line = line.trim_end_matches(['\r', '\n']);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }

            // ID tags: [ti:...] etc. Must be checked before timestamp lines.
            if let Some(rest) = strip_id_tag(line, "ti") {
                meta.title = Some(rest.to_owned());
                continue;
            }
            if let Some(rest) = strip_id_tag(line, "ar") {
                meta.artist = Some(rest.to_owned());
                continue;
            }
            if let Some(rest) = strip_id_tag(line, "al") {
                meta.album = Some(rest.to_owned());
                continue;
            }
            if let Some(rest) = strip_id_tag(line, "by") {
                meta.by = Some(rest.to_owned());
                continue;
            }
            if let Some(rest) = strip_id_tag(line, "offset") {
                meta.offset_ms = rest.trim().parse::<i64>().unwrap_or(0);
                continue;
            }

            // Timestamp line: one or more [mm:ss.xx] followed by the lyric text.
            let mut pos = 0usize;
            let mut stamps: Vec<Duration> = Vec::new();
            let bytes = line.as_bytes();
            while pos < bytes.len() && bytes[pos] == b'[' {
                if let Some(end) = line[pos + 1..].find(']') {
                    let end = pos + 1 + end;
                    if let Some(t) = parse_timestamp(&line[pos + 1..end]) {
                        stamps.push(t);
                        pos = end + 1;
                        continue;
                    }
                }
                break;
            }
            if stamps.is_empty() {
                continue;
            }
            let body = line[pos..].trim().to_owned();
            for t in stamps {
                raw.push((t, body.clone()));
            }
        }

        // Apply [offset:] then sort stably (equal timestamps keep file order).
        let offset = Duration::from_millis(meta.offset_ms.unsigned_abs() as u64);
        let mut lines: Vec<LyricLine> = raw
            .into_iter()
            .map(|(t, text)| {
                let time = if meta.offset_ms >= 0 {
                    t.saturating_sub(offset)
                } else {
                    t.saturating_add(offset)
                };
                LyricLine { time, text }
            })
            .collect();
        lines.sort_by_key(|l| l.time);
        Lyric { meta, lines }
    }

    /// Index of the active lyric line at `pos`: the last line whose time <= pos.
    /// Returns None before the first timestamp.
    pub fn index_at(&self, pos: Duration) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }
        let mut lo = 0usize;
        let mut hi = self.lines.len();
        while lo < hi {
            let mid = (lo + hi) / 2;
            if self.lines[mid].time <= pos {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo == 0 { None } else { Some(lo - 1) }
    }
}

fn strip_id_tag<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    if !line.starts_with('[') {
        return None;
    }
    let end = line.find(']')?;
    let inner = &line[1..end];
    let (k, v) = inner.split_once(':')?;
    if k.eq_ignore_ascii_case(key) {
        // The value lives inside the brackets, after the colon (v), not
        // after the closing bracket.
        Some(v)
    } else {
        None
    }
}

/// Parse `mm:ss.xx` (or `mm:ss:xx`, `m:ss`) into a Duration.
fn parse_timestamp(s: &str) -> Option<Duration> {
    let s = s.trim();
    // Split on ':' and '.'; TTPlayer/LRC commonly uses `[00:12.34]`.
    let colon: Vec<&str> = s.split(':').collect();
    let (min_str, rest) = match colon.len() {
        2 => (colon[0], colon[1]),
        // Some editors use [mm:ss:xx]; treat last field as fraction.
        3 => return parse_timestamp(&format!("{}:{}.{}", colon[0], colon[1], colon[2])),
        _ => return None,
    };
    let mins: u64 = min_str.trim().parse().ok()?;
    let (sec_str, frac_str) = match rest.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (rest, None),
    };
    let secs: u64 = sec_str.trim().parse().ok()?;
    let mut d = Duration::from_secs(mins * 60 + secs);
    if let Some(f) = frac_str {
        let digits: String = f.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let n: u64 = digits.parse().ok()?;
            let denom = 10u64.pow(digits.len() as u32);
            d += Duration::from_micros((n * 1_000_000 / denom) as u64);
        }
    }
    Some(d)
}

/// Locate a sidecar .lrc for an audio file, matching TTPlayer's search habit:
/// same directory, a `Lyrics` subdirectory, or the parent's `Lyrics` folder.
pub fn find_sidecar(audio: &Path) -> Option<PathBuf> {
    let stem = audio.file_stem()?.to_string_lossy();
    let dir = audio.parent()?;
    let mut candidates = Vec::new();
    for name in [format!("{}.lrc", stem), format!("{}.LRC", stem)] {
        candidates.push(dir.join(&name));
        candidates.push(dir.join("Lyrics").join(&name));
        candidates.push(dir.join("lyrics").join(&name));
        if let Some(parent) = dir.parent() {
            candidates.push(parent.join("Lyrics").join(&name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// Load an .lrc file, decoding UTF-8 (with/without BOM), UTF-16 or GBK.
pub fn load(path: &Path) -> Result<Lyric, String> {
    let bytes = fs::read(path).map_err(|e| format!("open lyric: {e}"))?;
    let text = decode(&bytes);
    Ok(Lyric::parse(&text))
}

fn decode(bytes: &[u8]) -> String {
    // BOM checks first.
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.trim_start_matches('\u{feff}').to_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u);
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let u: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u);
    }
    encoding_rs::GBK.decode(bytes).0.into_owned()
}
