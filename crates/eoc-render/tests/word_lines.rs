//! Underlines, strikes and raised text of Word documents against `word_lines.tsv`, which holds what
//! Word 16.0.20625 printed.
use std::sync::Arc;

use eoc_model::{Format, Script, Strike, TextFormat, Underline};
use eoc_render::{EMU_PER_PT, LineRules, styled_ranges, text_rules, text_style};
use eoc_text::{Fonts, LineBox, Paragraph, TextStyle};

const ANSWERS: &str = include_str!("word_lines.tsv");
const FONT: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const PT: f64 = EMU_PER_PT as f64;
/// Word's PDF output places everything on a grid of 600 dpi.
const STEP: f64 = 0.12;

fn rows(kind: &str) -> Vec<Vec<&'static str>> {
    let rows = ANSWERS.lines().filter(|line| !line.starts_with('#'));
    rows.map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|row| row[0] == kind)
        .collect()
}

fn number(row: &[&str], at: usize) -> f64 {
    row[at].parse().unwrap()
}

/// The test font with values of the measured one. Each entry has a table, a place in it and a value.
fn font(units: f64, east_asian: bool, values: &[([u8; 4], usize, f64)]) -> Vec<u8> {
    let mut data = FONT.to_vec();
    let count = usize::from(u16::from_be_bytes([data[4], data[5]]));
    let start = |data: &[u8], tag: &[u8; 4]| {
        let mut records = (0..count).map(|index| 12 + 16 * index);
        let at = records.find(|&at| &data[at..at + 4] == tag).unwrap();
        u32::from_be_bytes(data[at + 8..at + 12].try_into().unwrap()) as usize
    };
    let mut put = |tag: [u8; 4], at: usize, value: f64| {
        let at = start(&data, &tag) + at;
        data[at..at + 2].copy_from_slice(&(value as i32 as u16).to_be_bytes());
    };
    put(*b"head", 18, units);
    // Chinese is bit 18 of the first code page field. The typographic metrics are switched off.
    put(*b"OS/2", 78, if east_asian { 4. } else { 0. });
    put(*b"OS/2", 80, 1.);
    put(*b"OS/2", 62, 0.);
    for &(tag, at, value) in values {
        put(tag, at, value);
    }
    data
}

fn layout(fonts: &mut Fonts, text: &str, size: f64, formats: &[TextFormat]) -> LineBox {
    let base = TextStyle {
        size_emu: (size * PT) as i64,
        ..TextStyle::default()
    };
    let mut paragraph = Paragraph::new(i64::from(i32::MAX), EMU_PER_PT);
    paragraph.word_metrics = true;
    let ranges = styled_ranges(&base, formats.to_vec());
    let mut found = fonts.layout(text, &base, &ranges, &paragraph).unwrap();
    assert!(found.issues.is_empty(), "{:?}", found.issues);
    found.lines.remove(0)
}

fn run(from: usize, to: usize, format: Format) -> TextFormat {
    TextFormat {
        bytes: from..to,
        format,
    }
}

fn script(script: Script) -> Format {
    Format {
        script: Some(script),
        ..Format::default()
    }
}

/// Size and rise come from the font, and the line keeps the height of plain text.
#[test]
fn raised_and_lowered_text_has_the_size_and_place_of_word() {
    let rows = rows("script");
    assert_eq!(rows.len(), 111);
    let mut exact = 0;
    for row in rows {
        let value = |at| number(&row, at);
        let values = [
            (*b"OS/2", 74, value(4)),
            (*b"OS/2", 76, value(5)),
            (*b"hhea", 4, value(6)),
            (*b"hhea", 6, value(7)),
            (*b"hhea", 8, value(8)),
            (*b"OS/2", 20, value(9)),
            (*b"OS/2", 24, value(10)),
            (*b"OS/2", 12, value(11)),
            (*b"OS/2", 16, value(12)),
        ];
        let mut fonts = Fonts::default();
        let data = font(value(3), row[13] == "1", &values);
        fonts.add_embedded(Arc::from(data)).unwrap();
        let formats = [
            run(1, 2, script(Script::Superscript)),
            run(2, 3, script(Script::Subscript)),
        ];
        let line = layout(&mut fonts, "HHH", value(2), &formats);
        let [_, high, low] = &line.clusters[..] else {
            panic!("{row:?}");
        };
        let found = [
            high.size_emu as f64,
            high.rise_emu as f64,
            low.size_emu as f64,
            -low.rise_emu as f64,
        ];
        for (at, found) in found.into_iter().enumerate() {
            let (found, answer) = (found / PT, value(14 + at));
            let off = (found - answer).abs();
            // A rise that misses Word's is one half point away, and both are on the grid of the PDF.
            let near = if at % 2 == 0 { STEP } else { 0.57 };
            assert!(off < near, "{row:?} {at} {found}");
            exact += usize::from(at % 2 == 1 && off < 0.07);
        }
        let plain = layout(&mut fonts, "HHH", value(2), &[]);
        assert_eq!(line.metrics, plain.metrics, "{row:?}");
        let alone = [run(0, 3, script(Script::Superscript))];
        let alone = layout(&mut fonts, "HHH", value(2), &alone);
        assert_eq!(alone.metrics, plain.metrics, "{row:?}");
    }
    assert!(exact >= 190, "{exact} of 222");
}

/// A rise in points makes the line higher by as much, also for text that is smaller.
#[test]
fn a_stated_rise_adds_to_the_line() {
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(FONT)).unwrap();
    let plain = layout(&mut fonts, "HHH", 12., &[]).metrics;
    for (position, above, below) in [(6, 3, 0), (-6, 0, 3), (18, 9, 0)] {
        for kind in [None, Some(Script::Superscript)] {
            let format = Format {
                position: Some(position),
                script: kind,
                ..Format::default()
            };
            let line = layout(&mut fonts, "HHH", 12., &[run(1, 2, format)]).metrics;
            assert_eq!(line.ascent - plain.ascent, above * EMU_PER_PT);
            assert_eq!(line.descent - plain.descent, below * EMU_PER_PT);
        }
    }
}

fn kind(name: &str) -> Format {
    let mut format = Format::default();
    match name {
        "strike" => format.strike = Some(Strike::Single),
        "dstrike" => format.strike = Some(Strike::Double),
        _ => {
            format.underline = Some(match name {
                "single" => Underline::Single,
                "double" => Underline::Double,
                "thick" => Underline::Heavy,
                "words" => Underline::Words,
                "dotted" => Underline::Dotted,
                "dottedHeavy" => Underline::DottedHeavy,
                "dash" => Underline::Dash,
                "dashedHeavy" => Underline::DashHeavy,
                "dashLong" => Underline::DashLong,
                "dashLongHeavy" => Underline::DashLongHeavy,
                "dotDash" => Underline::DotDash,
                "dashDotHeavy" => Underline::DotDashHeavy,
                "dotDotDash" => Underline::DotDotDash,
                "dashDotDotHeavy" => Underline::DotDotDashHeavy,
                name => panic!("{name}"),
            });
        }
    }
    format
}

/// Left, right, upper and lower edge of a piece in points, downwards from the baseline.
fn edges(corners: &[[f64; 2]]) -> [f64; 4] {
    let side = |axis: usize, sign: f64| {
        let all = corners.iter().map(|corner| sign * corner[axis] / PT);
        sign * all.fold(f64::INFINITY, f64::min)
    };
    [side(0, 1.), side(0, -1.), -side(1, -1.), -side(1, 1.)]
}

#[test]
fn every_kind_of_line_lies_where_word_prints_it() {
    let rows = rows("line");
    assert_eq!(rows.len(), 134);
    for row in rows {
        let value = |at| number(&row, at);
        let values = [
            (*b"OS/2", 76, value(4)),
            (*b"post", 8, value(5)),
            (*b"post", 10, value(6)),
            (*b"OS/2", 28, value(7)),
            (*b"OS/2", 26, value(8)),
        ];
        let mut fonts = Fonts::default();
        let data = font(value(3), row[9] == "1", &values);
        fonts.add_embedded(Arc::from(data)).unwrap();
        let text = "HHHHHHHHHH";
        let formats = [run(0, text.len(), kind(row[10]))];
        let line = layout(&mut fonts, text, value(2), &formats);
        let found = text_rules(&fonts, &line, &formats, LineRules::default()).unwrap();
        let pieces: Vec<_> = found.iter().map(|rule| edges(&rule.corners)).collect();
        for band in row[11].split(' ') {
            let (top, bottom) = band.split_once('/').unwrap();
            let [top, bottom]: [f64; 2] = [top, bottom].map(|v| v.parse().unwrap());
            let near =
                |piece: &[f64; 4]| (piece[2] - top).abs() < 0.3 && (piece[3] - bottom).abs() < 0.3;
            assert!(pieces.iter().any(near), "{row:?} {pieces:?}");
        }
        if row[12].is_empty() {
            let count = row[11].split(' ').count();
            assert_eq!(pieces.len(), count, "{row:?}");
            continue;
        }
        let [a, b, c] = [pieces[0], pieces[1], pieces[2]];
        let lengths = [a[1] - a[0], b[0] - a[1], b[1] - b[0], c[0] - b[1]];
        for (found, answer) in lengths.iter().zip(row[12].split(' ')) {
            let answer: f64 = answer.parse().unwrap();
            assert!((found - answer).abs() < 0.05, "{row:?} {lengths:?}");
        }
    }
}

/// Word draws one line under neighbours of different size or height, and a strike through each.
#[test]
fn neighbours_share_an_underline_but_not_a_strike() {
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(FONT)).unwrap();
    let mut rules = |parts: &[(&str, Format)], rules: LineRules| {
        let mut text = String::new();
        let mut formats = Vec::new();
        for (part, format) in parts {
            formats.push(run(text.len(), text.len() + part.len(), format.clone()));
            text.push_str(part);
        }
        let line = layout(&mut fonts, &text, 18., &formats);
        let found = text_rules(&fonts, &line, &formats, rules).unwrap();
        let pieces: Vec<_> = found.iter().map(|rule| edges(&rule.corners)).collect();
        (pieces, found, line.advance as f64 / PT)
    };
    let word = LineRules::default();
    let lined = |format: Format| Format {
        underline: Some(Underline::Single),
        ..format
    };
    let (plain, ..) = rules(&[("HHHH", lined(Format::default()))], word);
    let position = |position| Format {
        position: Some(position),
        ..Format::default()
    };
    for raised in [script(Script::Superscript), position(12)] {
        let parts = [
            ("HH", lined(Format::default())),
            ("HH", lined(raised.clone())),
        ];
        let (pieces, ..) = rules(&parts, word);
        assert_eq!(pieces.len(), 1);
        assert!((pieces[0][2] - plain[0][2]).abs() < 0.01);
        let (pieces, ..) = rules(&[("HH", lined(raised))], word);
        assert!(pieces[0][2] < plain[0][2] - 3.);
    }
    let parts = [
        ("HH", lined(Format::default())),
        ("HH", lined(position(-12))),
    ];
    assert_eq!(rules(&parts, word).0.len(), 2);

    let large = Format {
        font_size_hundredths_pt: std::num::NonZeroU32::new(3_600),
        ..Format::default()
    };
    let parts = [
        ("HH", lined(Format::default())),
        ("HH", lined(large.clone())),
    ];
    let (pieces, ..) = rules(&parts, word);
    assert_eq!(pieces.len(), 1);
    // One third of the width has 18 points and two thirds have 36.
    let mean = plain[0][2] * (1. + 2. * 2.) / 3.;
    assert!((pieces[0][2] - mean).abs() < 0.05, "{pieces:?} {plain:?}");
    let struck = |format: Format| Format {
        strike: Some(Strike::Single),
        ..format
    };
    let parts = [("HH", struck(Format::default())), ("HH", struck(large))];
    assert_eq!(rules(&parts, word).0.len(), 2);

    // The line has a color of its own or that of the text. Spaces at the end have a line on request.
    let colored = Format {
        color_rgb: Some([0, 0, 255]),
        underline_rgb: Some([255, 0, 0]),
        ..struck(lined(Format::default()))
    };
    let (_, found, _) = rules(&[("HH", colored)], word);
    let colors: Vec<_> = found.iter().map(|rule| rule.rgb).collect();
    assert_eq!(colors, [Some([255, 0, 0]), Some([0, 0, 255])]);
    let parts = [("HH  ", lined(Format::default()))];
    let (short, _, width) = rules(&parts, word);
    let trailing = LineRules::Word {
        trailing_spaces: true,
        asian: Default::default(),
    };
    let (long, ..) = rules(&parts, trailing);
    assert!(short[0][1] < width - 1. && (long[0][1] - width).abs() < 0.01);
}

/// The scripts of documents without Word's metrics stay as the font states them.
#[test]
fn other_documents_keep_their_scripts() {
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(FONT)).unwrap();
    let base = TextStyle::default();
    let style = text_style(&base, &script(Script::Superscript));
    let paragraph = Paragraph::new(i64::from(i32::MAX), EMU_PER_PT);
    let found = fonts.layout("H", &style, &[], &paragraph).unwrap();
    let face = ttf_parser::Face::parse(FONT, 0).unwrap();
    let metrics = face.superscript_metrics().unwrap();
    let units = f64::from(face.units_per_em());
    let size = base.size_emu as f64 * f64::from(metrics.y_size) / units;
    assert!((found.lines[0].clusters[0].size_emu as f64 - size).abs() <= 1.);
}

/// Word makes letters and every space smaller, and leaves capitals, digits and marks as they are.
#[test]
fn small_capitals_have_small_spaces() {
    let mut fonts = Fonts::default();
    fonts.add_embedded(Arc::from(FONT)).unwrap();
    let format = Format {
        small_caps: Some(true),
        ..Format::default()
    };
    let line = layout(&mut fonts, "Ha A a", 24., &[run(0, 6, format)]);
    let sizes: Vec<_> = line
        .clusters
        .iter()
        .map(|c| c.size_emu as f64 / PT)
        .collect();
    assert_eq!(sizes, [24., 19., 19., 24., 19., 19.]);
}

/// Word 16.0.20625: the signs stand over or under the middle of each letter, and spaces have none. The line
/// says on which side it needs room for them.
#[test]
fn signs_of_emphasis_stand_at_the_middle_of_each_letter() {
    use eoc_model::Emphasis::{Circle, Comma, Dot, UnderDot};
    use eoc_render::AsianText;
    use eoc_text::Marks;

    let mut fonts = Fonts::default();
    fonts
        .add_embedded(Arc::from(font(1000., false, &[])))
        .unwrap();
    // Lowest and highest place of each sign in parts of the type size.
    for (emphasis, language, low, high) in [
        (Dot, "zh-CN", -0.373, -0.243),
        (Dot, "ja-JP", 1.207, 1.333),
        (Dot, "ko-KR", 0.992, 1.088),
        (Dot, "zh-TW", 0.804, 1.004),
        (UnderDot, "ja-JP", -0.373, -0.243),
        (Comma, "zh-CN", 1.205, 1.441),
        (Circle, "zh-CN", 0.966, 1.166),
    ] {
        let format = Format {
            emphasis: Some(emphasis),
            color_rgb: Some([1, 2, 3]),
            ..Format::default()
        };
        let formats = [run(0, 3, format)];
        let line = layout(&mut fonts, "H HH", 10., &formats);
        let under = emphasis == UnderDot;
        let beside = !under;
        assert_eq!(line.marks, Marks { under, beside });
        let rules = LineRules::Word {
            trailing_spaces: false,
            asian: AsianText::of(Some(language)),
        };
        let found = text_rules(&fonts, &line, &formats, rules).unwrap();
        assert_eq!(found.len(), 2, "{emphasis:?}");
        for (rule, letter) in found.iter().zip([0, 2]) {
            assert_eq!(rule.rgb, Some([1, 2, 3]));
            let cluster = &line.clusters[letter];
            let edge = |axis: usize, side: f64| {
                let places = rule.corners.iter().map(|corner| side * corner[axis]);
                side * places.fold(f64::MIN, f64::max)
            };
            let size = cluster.size_emu as f64;
            let middle = cluster.start as f64 + cluster.advance as f64 / 2.;
            let aside = (edge(0, 1.) + edge(0, -1.)) / 2. - middle;
            assert!(aside.abs() < 0.06 * size, "{emphasis:?} {language}");
            assert!((edge(1, -1.) / size - low).abs() < 0.002);
            assert!((edge(1, 1.) / size - high).abs() < 0.002);
        }
    }
}
