//! What Microsoft Office drew for a bold or italic that a font lacks, as frozen in
//! `office_styles.tsv`.
use std::collections::BTreeSet;
use std::num::NonZeroU16;
use std::sync::Arc;

use eoc_text::{Cluster, FontStyle, Fonts, OfficeApp, OfficeFonts, Paragraph, TextStyle};

const ANSWERS: &str = include_str!("office_styles.tsv");
const LATIN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
/// EMU in 1/600 inch.
const UNIT: f64 = 1524.0;

fn rows<const N: usize>() -> impl Iterator<Item = [&'static str; N]> {
    let lines = ANSWERS
        .lines()
        .filter(|line| !line.starts_with('#') && !line.starts_with("app\t"));
    lines.filter_map(|line| line.split('\t').collect::<Vec<_>>().try_into().ok())
}

fn app(name: &str) -> OfficeApp {
    match name {
        "word" => OfficeApp::Word,
        "excel" => OfficeApp::Excel,
        "powerpoint" => OfficeApp::PowerPoint,
        _ => panic!("{name}"),
    }
}

/// A copy of the test font without its axes, with another weight and slant.
struct Face(Vec<u8>);

impl Face {
    fn new(weight: u16, italic: bool) -> Self {
        let mut face = Self(LATIN.to_vec());
        let record = face.record(b"fvar");
        face.0[record + 3] = b'q';
        let os2 = face.table(b"OS/2");
        face.put(os2 + 4, weight);
        face.put(os2 + 62, if italic { 1 } else { 0x40 });
        face
    }

    fn record(&self, tag: &[u8; 4]) -> usize {
        let count = usize::from(u16::from_be_bytes([self.0[4], self.0[5]]));
        let mut records = (0..count).map(|index| 12 + 16 * index);
        records.find(|&at| &self.0[at..at + 4] == tag).unwrap()
    }

    fn table(&self, tag: &[u8; 4]) -> usize {
        let at = self.record(tag) + 8;
        u32::from_be_bytes(self.0[at..at + 4].try_into().unwrap()) as usize
    }

    fn put(&mut self, at: usize, value: u16) {
        self.0[at..at + 2].copy_from_slice(&value.to_be_bytes());
    }

    /// Gives the letter n the width that it has in another font.
    fn measure(mut self, units: u16, advance: u16) -> Self {
        let glyph = ttf_parser::Face::parse(&self.0, 0)
            .unwrap()
            .glyph_index('n')
            .unwrap();
        let (head, hmtx) = (self.table(b"head"), self.table(b"hmtx"));
        self.put(head + 18, units);
        self.put(hmtx + 4 * usize::from(glyph.0), advance);
        self
    }
}

/// A style as the answers write it: the weight, with an i for an italic.
fn style(text: &str) -> (u16, bool) {
    let weight = text.trim_end_matches('i');
    (weight.parse().unwrap(), weight.len() < text.len())
}

fn first(fonts: &mut Fonts, text: &str, style: &TextStyle, app: OfficeApp) -> (Cluster, i64) {
    let mut paragraph = Paragraph::new(i64::from(i32::MAX), 200_000);
    paragraph.slide = app == OfficeApp::PowerPoint;
    if app == OfficeApp::Excel {
        paragraph.print_percent = NonZeroU16::new(100);
    }
    let layout = fonts.layout(text, style, &[], &paragraph).unwrap();
    (layout.lines[0].clusters[0].clone(), layout.lines[0].advance)
}

#[test]
fn a_missing_style_takes_the_face_the_stroke_and_the_slant_of_office() {
    let mut seen = BTreeSet::new();
    for [program, name, faces, asked, drawn, stroke, slant] in rows() {
        let mut fonts = Fonts::default();
        for (weight, italic) in faces.split(',').map(style) {
            let data: Arc<[u8]> = Face::new(weight, italic).0.into();
            fonts.add_embedded_as(name, data).unwrap();
        }
        fonts.follow_office(OfficeFonts::new(app(program), None));
        let wanted = TextStyle {
            families: vec![name.to_owned()],
            style: FontStyle {
                weight: if asked.contains('b') { 700 } else { 400 },
                italic: asked.contains('i'),
                ..FontStyle::default()
            },
            ..TextStyle::default()
        };
        let (cluster, _) = first(&mut fonts, "n", &wanted, app(program));
        let face = fonts.info(cluster.font).unwrap().style;
        let case = format!("{program} {name} {asked}");
        assert_eq!((face.weight, face.italic), style(drawn), "{case}");
        assert_eq!(cluster.synthesis.bold, !stroke.is_empty(), "{case}");
        assert_eq!(cluster.synthesis.italic, !slant.is_empty(), "{case}");
        assert!(["", "35"].contains(&stroke) && ["", "0.33"].contains(&slant));
        seen.insert((faces, asked));
    }
    assert!(seen.len() >= 24, "{}", seen.len());
}

#[test]
fn a_drawn_bold_is_as_much_wider_as_in_office() {
    let mut seen = 0;
    for [program, name, units, advance, size, letters, plain, bold] in rows() {
        let app = app(program);
        // The instructions of this font change its widths, those of the others do not.
        let uneven = name == "Calibri Light";
        let mut face =
            Face::new(400, false).measure(units.parse().unwrap(), advance.parse().unwrap());
        let head = face.table(b"head");
        face.put(head + 16, if uneven { 0x1b } else { 0xb });
        let mut fonts = Fonts::default();
        fonts.add_embedded_as(name, face.0.into()).unwrap();
        fonts.follow_office(OfficeFonts::new(app, None));
        let count: usize = letters.parse().unwrap();
        let text = "n".repeat(count);
        let [plain, bold] = [(plain, 400), (bold, 700)].map(|(office, weight)| {
            let wanted = TextStyle {
                families: vec![name.to_owned()],
                size_emu: (size.parse::<f64>().unwrap() * 12_700.0) as i64,
                style: FontStyle {
                    weight,
                    ..FontStyle::default()
                },
                ..TextStyle::default()
            };
            let (_, width) = first(&mut fonts, &text, &wanted, app);
            (width as f64 / UNIT, office.parse::<f64>().unwrap())
        });
        let case = format!("{program} {name} {size}");
        if app == OfficeApp::PowerPoint {
            // Its PDF places letters less exactly than the 1/576 inch of its layout.
            for (ours, office) in [plain, bold] {
                let steps = |width: f64| (width / count as f64 * 0.96).round();
                assert_eq!(steps(ours), steps(office), "{case} {ours} {office}");
            }
        } else {
            if app == OfficeApp::Excel {
                assert!((plain.0 - plain.1).abs() < 0.3, "{case} {plain:?}");
            }
            // Word rounds the end of a text to 1/600 inch, up to three units in all. In Excel the bold
            // of an uneven font is right to one unit in each letter at 8 and 9 points.
            let close = match app {
                OfficeApp::Word => 3.0,
                OfficeApp::Excel if uneven && plain.1 < 40.0 * count as f64 => count as f64 + 0.3,
                _ => 0.3,
            };
            let (ours, office) = (bold.0 - plain.0, bold.1 - plain.1);
            assert!((ours - office).abs() < close, "{case} {ours} {office}");
        }
        seen += 1;
    }
    assert_eq!(seen, 240);
}
