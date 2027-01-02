//! Fonts whose tables once stopped a whole document.
#[path = "support/tables.rs"]
mod tables;

use eoc_text::{
    Feature, FontIssueKind, Fonts, Ink, OfficeApp, OfficeFonts, Paragraph, Synthesis, TextStyle,
    is_picture,
};
use tables::{rebuilt, renamed, words};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

const HEBREW: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf");
const ARABIC: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Arab/font.ttf");
const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");

#[test]
fn right_to_left_text_keeps_its_order_without_kerning_from_an_old_table() {
    let text = "\u{5d0}\u{5d1}\u{5d2}";
    let face = Face::parse(HEBREW, 0).unwrap();
    let glyph = |c| face.glyph_index(c).unwrap().0;
    let [first, second, third] = ['\u{5d0}', '\u{5d1}', '\u{5d2}'].map(glyph);
    // One pair in each order, so that kerning would show whatever the order is.
    let mut pairs = [[first, second], [second, first]];
    pairs.sort_unstable();
    let pairs = pairs.map(|[left, right]| [left, right, 100]).concat();
    let mut table = words(&[0, 1, 0, 26, 1, 2, 12, 1, 0]);
    table.extend(words(&pairs));
    let font = rebuilt(
        HEBREW,
        &[b"GPOS", b"fvar", b"gvar", b"HVAR"],
        &[(b"kern", &table)],
    );
    let mut fonts = Fonts::default();
    fonts.add_embedded(font.into()).unwrap();
    let mut lay = |features: Vec<Feature>| {
        let style = TextStyle {
            features,
            ..TextStyle::default()
        };
        let page = Paragraph::new(i64::from(i32::MAX), 200_000);
        fonts
            .layout(text, &style, &[], &page)
            .unwrap()
            .lines
            .remove(0)
    };
    let kerned = lay(Vec::new());
    let plain = lay(vec![Feature {
        tag: *b"kern",
        value: 0,
    }]);
    for line in [&kerned, &plain] {
        let drawn: Vec<_> = (line.clusters.iter())
            .map(|cluster| (cluster.bytes.start, cluster.glyphs[0].id))
            .collect();
        assert_eq!(drawn, [(4, third), (2, second), (0, first)]);
    }
    // Marks without a letter that run from left to right before these letters.
    let style = TextStyle {
        features: vec![Feature {
            tag: *b"kern",
            value: 0,
        }],
        ..TextStyle::default()
    };
    let mut page = Paragraph::new(i64::from(i32::MAX), 200_000);
    page.rtl = Some(false);
    let marked = format!("- {text}");
    let line = fonts.layout(&marked, &style, &[], &page).unwrap();
    let order = line.lines[0].clusters.iter().map(|c| c.bytes.start);
    assert!(order.eq([0, 1, 6, 4, 2]));
    let advance = |c| i64::from(face.glyph_hor_advance(GlyphId(glyph(c))).unwrap());
    let sum: i64 = text.chars().map(advance).sum();
    let size = TextStyle::default().size_emu;
    let units = i64::from(face.units_per_em());
    assert!((plain.advance - sum * size / units).abs() <= 3);
    assert!((kerned.advance - (sum + 100) * size / units).abs() <= 3);
}

#[test]
fn only_joined_scripts_keep_their_ligatures_on_a_page_of_excel() {
    let glyphs = |font: &[u8], text: &str, percent: u16| {
        let mut fonts = Fonts::default();
        fonts.add_embedded(font.into()).unwrap();
        let mut page = Paragraph::new(i64::from(i32::MAX), 200_000);
        page.print_percent = std::num::NonZeroU16::new(percent);
        let layout = fonts.layout(text, &TextStyle::default(), &[], &page);
        let line = layout.unwrap().lines.remove(0);
        let clusters = line.clusters.iter();
        clusters.map(|cluster| cluster.glyphs.len()).sum::<usize>()
    };
    let word = "\u{627}\u{644}\u{644}\u{651}\u{670}\u{647}";
    assert_eq!(
        [0, 100].map(|percent| glyphs(ARABIC, word, percent)),
        [1, 1]
    );
    assert_eq!(
        [0, 100].map(|percent| glyphs(LATIN, "ffi", percent)),
        [1, 3]
    );
}

#[derive(Default)]
struct Count(usize);

impl OutlineBuilder for Count {
    fn move_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }
    fn line_to(&mut self, _: f32, _: f32) {}
    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {}
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {}
    fn close(&mut self) {}
}

/// Word and PowerPoint 16.0.20625 leave "fi" apart and join the letters of an Arabic word.
#[test]
fn optional_ligatures_that_are_off_stay_on_in_arabic_text_of_word_and_slides() {
    let mut fonts = Fonts::default();
    fonts.add_embedded(ARABIC.into()).unwrap();
    let off = [*b"liga", *b"clig", *b"calt"].map(|tag| Feature { tag, value: 0 });
    // Alef, two times lam, shadda, superscript alef and heh.
    let text = "\u{627}\u{644}\u{644}\u{651}\u{670}\u{647}";
    let mut letters = |features: &[Feature], word: bool, slide: bool| {
        let style = TextStyle {
            features: features.to_vec(),
            ..TextStyle::default()
        };
        let mut page = Paragraph::new(i64::from(i32::MAX), 200_000);
        page.word_metrics = word;
        page.slide = slide;
        let line = fonts
            .layout(text, &style, &[], &page)
            .unwrap()
            .lines
            .remove(0);
        let glyphs = line.clusters.iter().map(|cluster| cluster.glyphs.len());
        glyphs.sum::<usize>()
    };
    let joined = letters(&[], false, false);
    let apart = letters(&off, false, false);
    assert!(joined < apart, "{joined} {apart}");
    assert_eq!(letters(&off, true, false), joined);
    assert_eq!(letters(&off, false, true), joined);
}

#[test]
fn a_glyph_that_is_only_a_picture_becomes_a_box_and_is_reported() {
    let face = Face::parse(LATIN, 0).unwrap();
    let space = face.glyph_index(' ').unwrap();
    let glyphs = usize::from(face.number_of_glyphs());
    // One strike of sbix with a PNG for the space, which has no outline.
    let mut strike = words(&[20, 72]);
    let data = 4 + 4 * (glyphs + 1);
    let picture = [
        &[0; 4],
        b"png ".as_slice(),
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0",
    ]
    .concat();
    for index in 0..=glyphs {
        let behind = index > usize::from(space.0);
        let at = data + if behind { picture.len() } else { 0 };
        strike.extend((at as u32).to_be_bytes());
    }
    strike.extend(&picture);
    let mut table = words(&[1, 1, 0, 1, 0, 12]);
    table.extend(strike);
    let font = rebuilt(LATIN, &[b"fvar", b"gvar", b"HVAR"], &[(b"sbix", &table)]);
    let drawn = |data: &[u8], glyph| {
        let face = Face::parse(data, 0).unwrap();
        let mut count = Count::default();
        let ink = Synthesis::default().draw(&face, glyph, &mut count);
        (is_picture(&face, glyph), ink, count.0 > 0)
    };
    let letter = face.glyph_index('n').unwrap();
    assert_eq!(drawn(LATIN, space), (false, Ink::Blank, false));
    assert_eq!(drawn(&font, space), (true, Ink::Box, true));
    assert_eq!(drawn(&font, letter), (false, Ink::Outline, true));

    let mut fonts = Fonts::default();
    fonts.add_embedded(font.into()).unwrap();
    let page = Paragraph::new(i64::from(i32::MAX), 200_000);
    let found = fonts
        .layout("n n", &TextStyle::default(), &[], &page)
        .unwrap();
    let [issue] = found.issues.as_slice() else {
        panic!("{:?}", found.issues);
    };
    assert_eq!(issue.kind, FontIssueKind::MissingGlyph);
    assert_eq!(issue.bytes, 1..2);
}

/// The fonts that Word, Excel and PowerPoint 16.0.20625 took for a check mark as an emoji with an
/// aeroplane right behind it, and for the aeroplane alone.
#[test]
fn a_sign_right_behind_an_emoji_is_one_too_except_on_slides() {
    let emoji = renamed(LATIN, &[('\u{2714}', 'a'), ('\u{2708}', 'b')]);
    let symbol = renamed(LATIN, &[('\u{2714}', 'c'), ('\u{2708}', 'd')]);
    for app in [OfficeApp::Word, OfficeApp::Excel, OfficeApp::PowerPoint] {
        let mut fonts = Fonts::default();
        fonts.add_embedded_as("Calibri", LATIN.into()).unwrap();
        let emoji = fonts.add_embedded_as("Segoe UI Emoji", emoji.clone().into());
        let symbol = fonts.add_embedded_as("Segoe UI Symbol", symbol.clone().into());
        let (emoji, symbol) = (emoji.unwrap()[0], symbol.unwrap()[0]);
        fonts.follow_office(OfficeFonts::new(app, None));
        let style = TextStyle {
            families: vec!["Calibri".into()],
            ..TextStyle::default()
        };
        let mut page = Paragraph::new(i64::from(i32::MAX), 200_000);
        page.slide = app == OfficeApp::PowerPoint;
        let mut used = |text: &str| -> Vec<_> {
            let layout = fonts.layout(text, &style, &[], &page).unwrap();
            let clusters = layout.lines[0].clusters.iter();
            clusters.map(|cluster| cluster.font).collect()
        };
        let behind = if page.slide { symbol } else { emoji };
        assert_eq!(used("\u{2714}\u{fe0f}\u{2708}"), [emoji, behind], "{app:?}");
        assert_eq!(used("\u{2708}"), [symbol], "{app:?}");
        assert_eq!(used("a\u{2708}")[1], symbol, "{app:?}");
    }
}
