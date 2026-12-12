//! .skn skin loader, reverse engineered from TTPlayer 6.x shipped skins.
//! Extracts the <player_window> background and its control rectangles from
//! Skin.xml, plus the referenced BMP/ICO assets, so the UI can draw a faithful
//! skin and map clicks on control rectangles to playback actions.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use quick_xml::events::Event;
use quick_xml::Reader;

#[derive(Debug, Clone)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[allow(dead_code)]
impl Rect {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(1)
    }
    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(1)
    }
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // the .skn format holds more than the UI renders
pub struct Control {
    pub tag: String,
    pub rect: Option<Rect>,
    pub image: Option<String>,
    pub thumb_image: Option<String>,
    pub fill_image: Option<String>,
    /// e.g. "left", "right", "center" for text alignment.
    pub align: Option<String>,
    pub color: Option<String>,
    pub font: Option<String>,
    pub font_size: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // the .skn format holds more than the UI renders
pub struct PlayerWindow {
    pub image: Option<String>,
    pub rect: Option<Rect>,
    pub transparent_color: Option<String>,
    pub controls: Vec<Control>,
}

/// Colors and font from Lyric.xml (root <ttplayer_lyric><Lyric .../>).
/// Reverse engineered from all 56 shipped skins that include this file.
#[derive(Debug, Clone)]
#[allow(dead_code)] // the .skn format holds more than the UI renders
pub struct LyricStyle {
    pub text: Option<String>,
    pub hilight: Option<String>,
    pub bkgnd: Option<String>,
    /// Last comma field of the Windows LOGFONT string, e.g. "Tahoma" / "宋体".
    pub font_face: Option<String>,
    /// First field of LOGFONT is height in points (negative = pixel height).
    pub font_size: Option<f32>,
}

/// Parse a "#rrggbb" value into an (r,g,b) triple.
pub fn parse_color(s: &str) -> Option<(u8, u8, u8)> {
    let s = s.trim().strip_prefix('#')?;
    if s.len() != 6 { return None; }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some((r, g, b))
}

#[derive(Debug, Clone)]
#[allow(dead_code)] // the .skn format holds more than the UI renders
pub struct Skin {
    pub name: String,
    pub author: String,
    pub transparent_color: Option<String>,
    pub player: PlayerWindow,
    /// Lyrics window colors, when the skin ships a Lyric.xml.
    pub lyric: Option<LyricStyle>,
    /// Lowercase basename -> raw bytes, for every file in the archive.
    pub assets: BTreeMap<String, Vec<u8>>,
}

/// Control tags that produce a clickable playback action.
pub fn is_action_tag(tag: &str) -> bool {
    matches!(
        tag.to_ascii_lowercase().as_str(),
        "open"
            | "prev"
            | "previous"
            | "play"
            | "pause"
            | "next"
            | "stop"
            | "mute"
            | "playlist"
            | "equalizer"
            | "lyric"
            | "minimize"
            | "minimode"
            | "exit"
            | "close"
    )
}

pub fn load(path: &Path) -> Result<Skin, String> {
    let file = File::open(path).map_err(|e| format!("open skin: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("open zip: {e}"))?;

    // Read all assets, keyed by lowercase basename for case-insensitive lookup.
    let mut assets = BTreeMap::new();
    let mut skin_xml: Option<String> = None;
    let mut lyric_xml: Option<String> = None;
    for i in 0..archive.len() {
        let mut zf = archive.by_index(i).map_err(|e| format!("zip entry {i}: {e}"))?;
        let full = zf.name().to_owned();
        let base = full.rsplit('/').next().unwrap_or(&full).to_ascii_lowercase();
        if base == "skin.xml" && skin_xml.is_none() {
            skin_xml = Some(full.clone());
        }
        if base == "lyric.xml" && lyric_xml.is_none() {
            lyric_xml = Some(base.clone());
        }
        let mut bytes = Vec::new();
        zf.read_to_end(&mut bytes).map_err(|e| format!("read {full}: {e}"))?;
        assets.insert(base, bytes);
    }
    let skin_xml_name = skin_xml.ok_or("no Skin.xml in archive")?;
    let xml_bytes = assets
        .get(&skin_xml_name.rsplit('/').next().unwrap_or(&skin_xml_name).to_ascii_lowercase())
        .ok_or("Skin.xml bytes missing")?;

    let text = decode_xml(xml_bytes);
    let root = parse_tree(&text)?;
    if !root.tag.eq_ignore_ascii_case("skin") {
        return Err(format!("expected <skin> root, got <{}>", root.tag));
    }

    let attr = |n: &Node, key: &str| -> Option<String> {
        n.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
    };

    let name = attr(&root, "name").unwrap_or_else(|| "Untitled".into());
    let author = attr(&root, "author").unwrap_or_default();
    let transparent_color = attr(&root, "transparent_color");

    let player_node = root
        .children
        .iter()
        .find(|n| n.tag.eq_ignore_ascii_case("player_window"))
        .ok_or("no <player_window> in Skin.xml")?;

    let player = PlayerWindow {
        image: attr(player_node, "image"),
        rect: attr(player_node, "position").and_then(|s| parse_rect(&s)),
        transparent_color: attr(player_node, "transparent_color"),
        controls: player_node
            .children
            .iter()
            .map(|n| Control {
                tag: n.tag.clone(),
                rect: attr(n, "position").and_then(|s| parse_rect(&s)),
                image: attr(n, "image"),
                thumb_image: attr(n, "thumb_image"),
                fill_image: attr(n, "fill_image"),
                align: attr(n, "align"),
                color: attr(n, "color"),
                font: attr(n, "font"),
                font_size: attr(n, "font_size"),
            })
            .collect(),
    };

    // Parse Lyric.xml if present: <ttplayer_lyric><Lyric Font TextColor
    // HilightColor BkgndColor /></ttplayer_lyric>. Tolerant of missing fields.
    let lyric = lyric_xml.and_then(|key| assets.get(&key)).and_then(|bytes| {
        let text = decode_xml(bytes);
        let root = parse_tree(&text).ok()?;
        let node = if root.tag.eq_ignore_ascii_case("ttplayer_lyric") {
            root.children.iter().find(|n| n.tag.eq_ignore_ascii_case("lyric"))?
        } else if root.tag.eq_ignore_ascii_case("lyric") {
            &root
        } else {
            return None;
        };
        let a = |key: &str| -> Option<String> {
            node.attrs
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.clone())
        };
        let font = a("font").unwrap_or_default();
        let fields: Vec<&str> = font.split(',').map(str::trim).collect();
        let font_face = fields.last().filter(|s| !s.is_empty()).map(|s| s.to_string());
        let font_size = fields.first().and_then(|s| s.parse::<f32>().ok()).map(|h| h.abs());
        Some(LyricStyle {
            text: a("textcolor"),
            hilight: a("hilightcolor"),
            bkgnd: a("bkgndcolor"),
            font_face,
            font_size,
        })
    });

    Ok(Skin {
        name,
        author,
        transparent_color,
        player,
        lyric,
        assets,
    })
}

impl Skin {
    /// Fetch an asset by its (possibly differently-cased) name from the archive.
    pub fn asset(&self, name: &str) -> Option<&[u8]> {
        let key = name.trim().rsplit(['/', '\\']).next().unwrap_or(name).to_ascii_lowercase();
        self.assets.get(&key).map(|v| v.as_slice())
    }
}

fn decode_xml(bytes: &[u8]) -> String {
    let bytes = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .or_else(|| bytes.strip_prefix(&[0xFF, 0xFE]))
        .or_else(|| bytes.strip_prefix(&[0xFE, 0xFF]))
        .unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => encoding_rs::GBK.decode(bytes).0.into_owned(),
    }
}

#[derive(Debug)]
struct Node {
    tag: String,
    attrs: BTreeMap<String, String>,
    children: Vec<Node>,
}

fn parse_tree(text: &str) -> Result<Node, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().check_end_names = false;
    reader.config_mut().trim_text(true);
    let mut doc = Node { tag: "#doc".into(), attrs: BTreeMap::new(), children: Vec::new() };
    let mut stack: Vec<Node> = Vec::new();
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let mut attrs = BTreeMap::new();
                for a in e.attributes().flatten() {
                    attrs.insert(
                        String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                        String::from_utf8_lossy(&a.value).into_owned(),
                    );
                }
                stack.push(Node { tag, attrs, children: Vec::new() });
            }
            Ok(Event::Empty(e)) => {
                let tag = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                let mut attrs = BTreeMap::new();
                for a in e.attributes().flatten() {
                    attrs.insert(
                        String::from_utf8_lossy(a.key.as_ref()).into_owned(),
                        String::from_utf8_lossy(&a.value).into_owned(),
                    );
                }
                let node = Node { tag, attrs, children: Vec::new() };
                if let Some(p) = stack.last_mut() { p.children.push(node); } else { doc.children.push(node); }
            }
            Ok(Event::End(_)) => {
                if let Some(node) = stack.pop() {
                    if let Some(p) = stack.last_mut() { p.children.push(node); } else { doc.children.push(node); }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("xml error: {e}")),
            _ => {}
        }
    }
    while let Some(node) = stack.pop() {
        if let Some(p) = stack.last_mut() { p.children.push(node); } else { doc.children.push(node); }
    }
    doc.children.into_iter().next().ok_or("empty XML".into())
}

fn parse_rect(s: &str) -> Option<Rect> {
    let parts: Vec<&str> = s.split(',').map(str::trim).collect();
    if parts.len() != 4 { return None; }
    let n: Option<Vec<i32>> = parts.iter().map(|p| p.parse().ok()).collect();
    let n = n?;
    Some(Rect { left: n[0], top: n[1], right: n[2], bottom: n[3] })
}
