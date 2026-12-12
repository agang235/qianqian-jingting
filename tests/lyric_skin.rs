use std::path::Path;

#[path = "../src/skin.rs"]
mod skin;

#[test]
fn loads_all_lyric_skin_styles() {
    let dir = Path::new(r"C:\Program Files (x86)\千千静听\Skin");
    if !dir.is_dir() {
        eprintln!("skin dir not present, skipping");
        return;
    }
    let mut with_lyric = 0;
    let mut entries = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.extension().and_then(|s| s.to_str()) != Some("skn") { continue; }
        entries += 1;
        match skin::load(&p) {
            Ok(s) => {
                if s.lyric.is_some() {
                    with_lyric += 1;
                    // Every parsed style must expose parseable colors or faces.
                    let ly = s.lyric.as_ref().unwrap();
                    assert!(
                        ly.text.as_ref().and_then(|c| skin::parse_color(c)).is_some()
                            || ly.hilight.as_ref().and_then(|c| skin::parse_color(c)).is_some(),
                        "{} has lyric but no valid colors", p.display()
                    );
                }
            }
            Err(e) => panic!("{} failed: {e}", p.display()),
        }
    }
    assert_eq!(entries, 64, "expected 64 skins");
    assert_eq!(with_lyric, 56, "expected 56 skins with Lyric.xml");
}

#[test]
fn blue_dawn_colors_match_source() {
    let p = Path::new(r"C:\Program Files (x86)\千千静听\Skin\Blue Dawn.skn");
    // 皮肤包是千千静听安装目录里的第三方素材，没有安装就没有，
    // 此时跳过（与同文件其它用例一致），避免在没有该目录的机器上失败。
    if !p.is_file() {
        eprintln!("Blue Dawn skin not present, skipping");
        return;
    }
    let s = skin::load(p).expect("load Blue Dawn");
    let ly = s.lyric.expect("Blue Dawn has Lyric.xml");
    assert_eq!(skin::parse_color(ly.text.as_ref().unwrap()), Some((0x6d, 0x92, 0xba)));
    assert_eq!(skin::parse_color(ly.hilight.as_ref().unwrap()), Some((0xff, 0xff, 0xff)));
    assert_eq!(skin::parse_color(ly.bkgnd.as_ref().unwrap()), Some((0x12, 0x36, 0x79)));
    assert_eq!(ly.font_face.as_deref(), Some("Tahoma"));
}

#[test]
fn chinese_skin_font_parsed() {
    // 图腾-云-红 ships Font="...,宋体" and HilightColor="#ffff00".
    let p = Path::new(r"C:\Program Files (x86)\千千静听\Skin\图腾-云-红.skn");
    if !p.is_file() { return; }
    let s = skin::load(p).expect("load chinese skin");
    let ly = s.lyric.expect("has Lyric.xml");
    assert_eq!(ly.font_face.as_deref(), Some("宋体"));
    assert_eq!(skin::parse_color(ly.hilight.as_ref().unwrap()), Some((0xff, 0xff, 0x00)));
}
