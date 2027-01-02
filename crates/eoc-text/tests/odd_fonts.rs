//! Fonts whose tables once stopped a whole document.
#[path = "support/tables.rs"]
mod tables;

use eoc_text::{Feature, FontIssueKind, Fonts, Ink, Paragraph, Synthesis, TextStyle, is_picture};
use tables::{rebuilt, words};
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
