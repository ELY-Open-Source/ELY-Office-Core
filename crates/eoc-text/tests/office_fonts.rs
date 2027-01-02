//! The fonts that Microsoft Office took for missing ones, as frozen in `office_fonts.tsv`.
use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_text::{DeclaredFont, FontKind, Fonts, OfficeApp, OfficeFonts, Paragraph, TextStyle};

const ANSWERS: &str = include_str!("office_fonts.tsv");
const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const HANS: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf");
const HEBREW: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf");

/// What Windows 11 lists under FontSubstitutes for names in the answers.
const SUBSTITUTES: [(&str, &str); 4] = [
    ("Helvetica", "Arial"),
    ("Times", "Times New Roman"),
    ("FangSong_GB2312", "FangSong"),
    ("KaiTi_GB2312", "KaiTi"),
];

fn substitutes() -> impl Iterator<Item = (String, String)> {
    let names = SUBSTITUTES.into_iter();
    names.map(|(name, other)| (name.to_owned(), other.to_owned()))
}

type Row = BTreeMap<&'static str, &'static str>;

fn rows() -> Vec<Row> {
    let mut lines = ANSWERS.lines().skip(1);
    let heads: Vec<_> = lines.next().unwrap().split('\t').collect();
    let rows = lines.map(|line| heads.iter().copied().zip(line.split('\t')).collect());
    rows.collect()
}

fn rule(row: &Row) -> OfficeFonts {
    let kind = match row["family"] {
        "" => None,
        "roman" => Some(FontKind::Serif),
        "swiss" => Some(FontKind::Sans),
        "modern" => Some(FontKind::Fixed),
        _ => Some(FontKind::Other),
    };
    let charset = row["charset"].parse().ok();
    let app = match row["app"] {
        "word" => OfficeApp::Word,
        "excel" => OfficeApp::Excel,
        _ => OfficeApp::PowerPoint,
    };
    // Word keeps an entry for a font in its table, Excel has no place for the panose numbers.
    let entry = kind.is_some() || charset.is_some() || !row["panose"].is_empty();
    let font = DeclaredFont { charset, kind };
    OfficeFonts::new(app, entry.then(|| (row["font"].to_owned(), font)))
}

/// Where a table of a font starts.
fn table(data: &[u8], tag: &[u8; 4]) -> usize {
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let record = (0..count)
        .map(|index| 12 + 16 * index)
        .find(|&at| &data[at..at + 4] == tag)
        .unwrap();
    u32::from_be_bytes(data[record + 8..record + 12].try_into().unwrap()) as usize
}

/// A copy of a test font of its own content, with the code pages of another font.
fn copy(font: &[u8], name: &str, pages: u32) -> Arc<[u8]> {
    let mut data = font.to_vec();
    let start = table(&data, b"OS/2");
    data[start + 78..start + 82].copy_from_slice(&pages.to_be_bytes());
    data.extend_from_slice(name.as_bytes());
    data.into()
}

/// The family that EOC draws Latin text with on a computer that has the font asked for, if Office
/// had it, and the one that Office took.
fn drawn(row: &Row, office: &str) -> Option<String> {
    let mut fonts = Fonts::default();
    let (asked, own) = (row["font"], row["installed"]);
    if !own.is_empty() {
        let pages = u32::from_str_radix(row["pages"], 16).unwrap();
        let data = copy(LATIN, own, pages);
        fonts.add_embedded_as(asked, data.clone()).unwrap();
        fonts.add_embedded_as(own, data).unwrap();
    }
    if own != office {
        fonts
            .add_embedded_as(office, copy(LATIN, office, 1))
            .unwrap();
    }
    fonts.add_embedded_as("Other", HEBREW.into()).unwrap();
    fonts.follow_office(rule(row));
    fonts.set_substitutes(substitutes());
    let style = TextStyle {
        families: vec![asked.to_owned()],
        ..TextStyle::default()
    };
    let &(id, place) = fonts.candidates(&style.families, style.style).first()?;
    // Without a place in the list the face came by chance.
    place?;
    let layout = fonts
        .layout(
            "fonts",
            &style,
            &[],
            &Paragraph::new(i64::from(i32::MAX), 200_000),
        )
        .unwrap();
    let names = &fonts.info(id).unwrap().names;
    let same = names.iter().any(|name| name == asked);
    assert_eq!(layout.issues.is_empty(), same, "{} {asked}", row["app"]);
    if !same {
        assert_eq!(layout.issues[0].used, id);
        assert_eq!(layout.issues[0].requested.as_deref(), Some(asked));
    }
    names.iter().find(|name| *name == office).cloned()
}

#[test]
fn missing_fonts_are_replaced_as_each_office_program_replaces_them() {
    let rows = rows();
    assert_eq!(rows.len(), 858);
    let mut wrong = Vec::new();
    for row in &rows {
        let (office, _) = row["latin"].rsplit_once(':').unwrap();
        if drawn(row, office).as_deref() != Some(office) {
            wrong.push(format!("{} {} {office}", row["app"], row["font"]));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn chinese_text_in_a_latin_font_takes_the_helper_of_each_program() {
    for (app, helper) in [
        (OfficeApp::Word, "SimSun"),
        (OfficeApp::Excel, "Noto Sans SC"),
        (OfficeApp::PowerPoint, "Noto Sans SC"),
    ] {
        let mut fonts = Fonts::default();
        for name in ["SimSun", "Noto Sans SC", "Aaa"] {
            // Three files that differ only behind their last table.
            let mut data = HANS.to_vec();
            data.extend_from_slice(name.as_bytes());
            fonts.add_embedded_as(name, data.into()).unwrap();
        }
        fonts.add_embedded_as("Calibri", LATIN.into()).unwrap();
        fonts.follow_office(OfficeFonts::new(app, []));
        let style = TextStyle {
            families: vec!["Calibri".into()],
            ..TextStyle::default()
        };
        let layout = fonts
            .layout(
                "中",
                &style,
                &[],
                &Paragraph::new(i64::from(i32::MAX), 200_000),
            )
            .unwrap();
        let used = fonts.info(layout.issues[0].used).unwrap();
        assert!(
            used.names.iter().any(|name| name == helper),
            "{app:?} {:?}",
            used.names
        );
    }
}

/// Word draws an accented Greek letter that SimSun lacks with Cambria and leaves the others alone.
#[test]
fn only_the_missing_letters_of_a_word_change_the_font() {
    // The character table of the font with its second range from U+00F0 on, so without an acute e.
    let ranges = [0, 0, 0, 0x20, 0, 0xa0, 1, 0x31];
    let at = LATIN.windows(8).position(|part| part == ranges).unwrap();
    let mut plain = LATIN.to_vec();
    plain[at + 5] = 0xf0;
    let mut fonts = Fonts::default();
    fonts.add_embedded_as("KaiTi", plain.into()).unwrap();
    fonts
        .add_embedded_as("Times New Roman", LATIN.into())
        .unwrap();
    let style = TextStyle {
        families: vec!["KaiTi".into()],
        ..TextStyle::default()
    };
    let paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
    let drawn = |fonts: &mut Fonts| {
        let layout = fonts.layout("caf\u{e9}s", &style, &[], &paragraph).unwrap();
        let clusters = layout.lines[0].clusters.iter();
        let names = clusters.map(|c| fonts.info(c.font).unwrap().names.last().unwrap().clone());
        names.collect::<Vec<_>>()
    };
    let helper = "Times New Roman";
    assert_eq!(drawn(&mut fonts), [helper; 5]);
    fonts.follow_office(OfficeFonts::new(OfficeApp::Word, []));
    let own = "KaiTi";
    assert_eq!(drawn(&mut fonts), [own, own, own, helper, own]);
}

/// Excel prints the missing Aptos Narrow as Arial in cells and as Calibri in charts and shapes.
#[test]
fn drawings_of_a_workbook_take_the_fonts_of_powerpoint() {
    let mut fonts = Fonts::default();
    for name in ["Arial", "Calibri"] {
        fonts.add_embedded_as(name, copy(LATIN, name, 1)).unwrap();
    }
    fonts.follow_office(OfficeFonts::new(OfficeApp::Excel, []));
    let paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
    for (drawing, office) in [(false, "Arial"), (true, "Calibri"), (false, "Arial")] {
        let style = TextStyle {
            families: vec!["Aptos Narrow".into()],
            drawing,
            ..TextStyle::default()
        };
        let layout = fonts.layout("fonts", &style, &[], &paragraph).unwrap();
        let used = fonts.info(layout.issues[0].used).unwrap();
        assert_eq!(used.names.last().unwrap(), office);
    }
}

/// Office 16.0.20625.20254 with Consolas and KaiTi, which both have letters of one width. Eight more
/// such fonts give the same answers by their code pages.
#[test]
fn hebrew_in_a_font_of_one_width_takes_the_helper_of_each_program() {
    const CONSOLAS: u32 = 0x6000_019f;
    const KAITI: u32 = 0x4_0000;
    for (app, pages, helper) in [
        (OfficeApp::Word, CONSOLAS, "Times New Roman"),
        (OfficeApp::Word, KAITI, "Courier New"),
        (OfficeApp::Excel, CONSOLAS, "Courier New"),
        (OfficeApp::Excel, KAITI, "Courier New"),
        (OfficeApp::PowerPoint, CONSOLAS, "Courier New"),
        (OfficeApp::PowerPoint, KAITI, "Courier New"),
    ] {
        let mut fonts = Fonts::default();
        let mut font = copy(LATIN, "One width", pages).to_vec();
        let at = table(&font, b"OS/2") + 32;
        font[at..at + 10].copy_from_slice(&[2, 11, 6, 9, 2, 2, 4, 3, 2, 4]);
        fonts.add_embedded_as("One width", font.into()).unwrap();
        for name in ["Arial", "Courier New", "Times New Roman"] {
            let data = copy(HEBREW, name, 0x20);
            fonts.add_embedded_as(name, data).unwrap();
        }
        // The file names a character set, because Excel passes over KaiTi without one.
        let font = DeclaredFont {
            charset: Some(134),
            kind: None,
        };
        fonts.follow_office(OfficeFonts::new(app, [("One width".to_owned(), font)]));
        let style = TextStyle {
            families: vec!["One width".into()],
            ..TextStyle::default()
        };
        let paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
        let layout = fonts.layout("\u{5d0}", &style, &[], &paragraph).unwrap();
        let used = fonts.info(layout.issues[0].used).unwrap();
        assert_eq!(used.names.last().unwrap(), helper, "{app:?} {pages:x}");
    }
}

/// Word and PowerPoint 16.0.20625.20254 draw a digit with U+20E3 alone as the digit with the box for a missing
/// sign over it. With U+FE0F it is a key, which has colors in Word and none in PowerPoint.
#[test]
fn a_key_needs_its_selector_and_is_black_on_slides() {
    for (app, slide) in [(OfficeApp::Word, false), (OfficeApp::PowerPoint, true)] {
        let mut fonts = Fonts::default();
        fonts.add_embedded_as("Calibri", LATIN.into()).unwrap();
        // Another font that could help out, as Segoe UI Emoji does on Windows.
        fonts
            .add_embedded_as("Segoe UI Emoji", copy(LATIN, "Segoe UI Emoji", 1))
            .unwrap();
        fonts.follow_office(OfficeFonts::new(app, None));
        let style = TextStyle {
            families: vec!["Calibri".into()],
            ..TextStyle::default()
        };
        let mut paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
        paragraph.slide = slide;
        let mut line = |text: &str| {
            let layout = fonts.layout(text, &style, &[], &paragraph).unwrap();
            (layout.lines[0].clone(), layout.issues.len())
        };
        let (digit, _) = line("1");
        let (marked, issues) = line("1\u{20e3}");
        assert_eq!((marked.clusters.len(), issues), (1, 1), "{app:?}");
        assert_eq!(marked.advance, digit.advance, "{app:?}");
        let glyphs = &marked.clusters[0].glyphs;
        assert_eq!(glyphs[0].id, digit.clusters[0].glyphs[0].id);
        assert_eq!((glyphs.len(), glyphs[1].id, glyphs[1].x_advance), (2, 0, 0));
        assert!(!digit.clusters[0].synthesis.black);
        let (key, _) = line("1\u{fe0f}\u{20e3}");
        assert_eq!(key.clusters[0].synthesis.black, slide);
    }
}

/// A copy of the Latin font that has this sign in the place of its ellipsis.
fn signed(name: &str, sign: char) -> Arc<[u8]> {
    const ELLIPSIS: u16 = 0x2026;
    let sign = u16::try_from(u32::from(sign)).unwrap();
    let mut data = copy(LATIN, name, 1).to_vec();
    let cmap = table(&data, b"cmap");
    let word = |data: &[u8], at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
    for record in 0..usize::from(word(&data, cmap + 2)) {
        let at = cmap + 4 + 8 * record + 4;
        let at = cmap + u32::from_be_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let segments = usize::from(word(&data, at + 6) / 2);
        for end in (0..segments).map(|segment| at + 14 + 2 * segment) {
            let start = end + 2 * segments + 2;
            let delta = start + 2 * segments;
            if (word(&data, start), word(&data, end)) == (ELLIPSIS, ELLIPSIS) {
                let moved = word(&data, delta).wrapping_add(ELLIPSIS).wrapping_sub(sign);
                for (at, value) in [(start, sign), (end, sign), (delta, moved)] {
                    data[at..at + 2].copy_from_slice(&value.to_be_bytes());
                }
            }
        }
    }
    data.into()
}

/// 64 cases in each program, 16.0.20625.20254: Word takes four emoji from East Asian fonts, black, and the
/// others do so with the signs alone.
#[test]
fn four_emoji_come_from_east_asian_fonts() {
    let signs = ["\u{3297}", "\u{3299}", "\u{3030}", "\u{303d}"];
    let east_asian = [
        "MS PGothic",
        "MS PGothic",
        "Microsoft YaHei",
        "Microsoft YaHei",
    ];
    for (app, selector, ours) in [
        (OfficeApp::Word, "\u{fe0f}", east_asian),
        (OfficeApp::Word, "", east_asian),
        (OfficeApp::PowerPoint, "\u{fe0f}", ["Segoe UI Emoji"; 4]),
        (OfficeApp::PowerPoint, "", ["Noto Sans SC"; 4]),
        (OfficeApp::Excel, "\u{fe0f}", ["Segoe UI Emoji"; 4]),
        (OfficeApp::Excel, "", ["Noto Sans SC"; 4]),
    ] {
        for (sign, expected) in signs.into_iter().zip(ours) {
            let mut fonts = Fonts::default();
            fonts.add_embedded_as("Calibri", LATIN.into()).unwrap();
            for name in [
                "MS PGothic",
                "Microsoft YaHei",
                "Noto Sans SC",
                "Segoe UI Emoji",
                "Segoe UI Symbol",
            ] {
                fonts
                    .add_embedded_as(name, signed(name, sign.chars().next().unwrap()))
                    .unwrap();
            }
            fonts.follow_office(OfficeFonts::new(app, None));
            let style = TextStyle {
                families: vec!["Calibri".into()],
                ..TextStyle::default()
            };
            let paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
            let text = format!("{sign}{selector}");
            let layout = fonts.layout(&text, &style, &[], &paragraph).unwrap();
            let used = fonts.info(layout.lines[0].clusters[0].font).unwrap();
            assert_eq!(used.names.last().unwrap(), expected, "{app:?} {sign}");
        }
    }
}
