#[path = "../../tests/support/places.rs"]
mod places;
#[path = "../../tests/support/plain.rs"]
pub(super) mod plain;

#[path = "../../../eoc-text/tests/support/tables.rs"]
mod tables;

use super::*;

fn encode(
    snapshot: &Snapshot,
    fonts: &Fonts,
    pages: &[&OutputPage],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    tracked(|uses| {
        super::encode(
            snapshot,
            fonts,
            pages,
            &PdfOptions::default(),
            uses,
            cancelled,
        )
    })
    .1
    .map(|file| plain::plain(&file.bytes))
}

use eoc_model::{Crop, Document, Drawing, Model, Object, Picture, Shape};
use eoc_render::picture_data;
use eoc_text::{Paragraph, TextStyle};

const FONT: &[u8] = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
const PT: i64 = EMU_PER_PT;

fn sheet(model: Model, fonts: &mut Fonts, text: &str) -> (Snapshot, OutputPage) {
    let object = model.order()[0];
    let doc = Document::new(model).unwrap();
    let mut layout = fonts
        .layout(
            text,
            &TextStyle::default(),
            &[],
            &Paragraph::new(3_000 * PT, 15 * PT),
        )
        .unwrap();
    assert!(layout.issues.is_empty());
    assert_eq!(layout.lines.len(), 1);
    let mut line = layout.lines.pop().unwrap();
    line.offset = 37 * PT;
    let printed = PrintedLine {
        cell: None,
        path: Vec::new(),
        repeated: false,
        hyphens_missing: false,
        issues: Vec::new(),
        clip: false,
        object,
        text: text.into(),
        source: Some(0..text.len()),
        revision: None,
        line,
        x: 12 * PT,
        baseline: 22 * PT,
        turn: Turn::None,
        color: [0, 0, 255],
        rules: Default::default(),
    };
    let page = OutputPage {
        section: Some(object),
        in_section: 1,
        displayed: "1".into(),
        parity_blank: false,
        overflow: Default::default(),
        flow: Default::default(),
        unread: Default::default(),
        fragments: Default::default(),
        review_area: None,
        balloons: Default::default(),
        marker_printer_fallbacks: Default::default(),
        equations: Default::default(),
        unfinished: Default::default(),
        physical: 1,
        width: 3200 * PT,
        height: 200 * PT,
        lines: vec![printed].into(),
        rects: vec![PrintedRect {
            x: PT,
            y: 10 * PT,
            width: 20 * PT,
            height: PT,
            color: [255, 0, 0],
        }]
        .into(),
        images: Default::default(),
    };
    (doc.snapshot().unwrap(), page)
}

fn sample(text: &str, font: &[u8]) -> (Snapshot, Fonts, OutputPage) {
    let mut fonts = Fonts::default();
    fonts.add_embedded(font.into()).unwrap();
    let mut model = Model::default();
    model.insert(Object::Paragraph(text.to_owned())).unwrap();
    let (snapshot, page) = sheet(model, &mut fonts, text);
    (snapshot, fonts, page)
}

fn printable(data: &[u8]) -> &str {
    std::str::from_utf8(&data[15..]).unwrap()
}

fn first_point(pdf: &[u8]) -> (f64, f64) {
    let line = printable(pdf).lines().find(|s| s.ends_with(" m")).unwrap();
    let mut fields = line.split_ascii_whitespace();
    (
        fields.next().unwrap().parse().unwrap(),
        fields.next().unwrap().parse().unwrap(),
    )
}

#[test]
fn underlines_turn_with_their_text() {
    let (snapshot, fonts, mut page) = sample("AA", FONT);
    let corners = [(0, -1), (10, -1), (10, -2), (0, -2)];
    let corners = corners.map(|(x, y)| [(x * PT) as f64, (y * PT) as f64]);
    page.lines[0].rules = [eoc_render::TextRule {
        corners: corners.into(),
        rgb: None,
    }]
    .into();
    let y = height(&page, 0).parse::<f64>().unwrap();
    for (turn, expected) in [
        (
            Turn::None,
            [(12., y - 1.), (22., y - 1.), (22., y - 2.), (12., y - 2.)],
        ),
        (
            Turn::Clockwise,
            [(11., 178.), (11., 168.), (10., 168.), (10., 178.)],
        ),
        (
            Turn::Counterclockwise,
            [(13., 178.), (13., 188.), (14., 188.), (14., 178.)],
        ),
    ] {
        page.lines[0].turn = turn;
        let pdf = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
        let points: Vec<_> = printable(&pdf)
            .lines()
            // The outlines of the letters come before the page.
            .skip_while(|line| *line != "/Artifact BMC")
            .filter(|line| line.ends_with(" m") || line.ends_with(" l"))
            .take(4)
            .map(|line| {
                let mut fields = line.split(' ').map(|v| v.parse::<f64>());
                [(); 2].map(|()| fields.next().unwrap().unwrap())
            })
            .collect();
        assert_eq!(points.len(), 4);
        for ([x, y], expected) in points.into_iter().zip(expected) {
            let apart = (x - expected.0).abs().max((y - expected.1).abs());
            assert!(apart < 1e-6, "{turn:?} {x} {y}");
        }
    }
}

#[test]
fn repeated_glyphs_with_distinct_advances_keep_two_codes_for_one_unicode_value() {
    let (snapshot, fonts, mut page) = sample("AA", FONT);
    let line = &mut page.lines[0].line;
    let (first, rest) = line.clusters.split_first_mut().unwrap();
    let second = &mut rest[0];
    assert_eq!(first.glyphs[0].id, second.glyphs[0].id);
    first.glyphs.clone_from(&second.glyphs);
    first.advance = second.advance + 3 * PT;
    second.start = first.advance;
    line.advance = second.start + second.advance;
    let data = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let text = printable(&data);
    assert!(text.contains("<01> <0041>\n<02> <0041>"));
    let widths: Vec<f64> = text
        .lines()
        .filter(|s| s.ends_with(" d1"))
        .map(|row| {
            row.split_ascii_whitespace()
                .next()
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    assert_eq!(widths.len(), 2);
    assert!((widths[0] - widths[1] - 250.0).abs() < 1e-5);
    let origins: Vec<f64> = text
        .lines()
        .filter(|s| s.ends_with(" Tj"))
        .map(|row| {
            row.split_ascii_whitespace()
                .nth(4)
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    assert_eq!(origins.len(), 2);
    let second = &page.lines[0].line.clusters[1];
    assert!((second.start as f64 / PT as f64 - widths[0] * 0.012).abs() < 1e-5);
    let letters = page.lines[0].line.clusters.iter().map(|letter| {
        let drawn = letter.glyphs.iter().map(|glyph| glyph.x_advance).sum();
        let place = [
            12 * PT + letter.start,
            letter.advance,
            letter.x_size_emu,
            drawn,
        ];
        (place, "A", (), false)
    });
    let starts = places::starts(page.width, letters);
    for (origin, start) in origins.into_iter().zip(starts) {
        assert!((origin - start as f64 / PT as f64).abs() < 1e-6);
    }
}

#[test]
fn a_combining_mark_uses_the_first_advance_and_second_offset_without_an_extra_text_character() {
    let (snapshot, fonts, mut page) = sample("q\u{301}", FONT);
    let run = &page.lines[0].line.clusters[0];
    assert_eq!(run.glyphs.len(), 2);
    assert_ne!(run.glyphs[1].x_offset, 0);
    let before = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let run = &mut page.lines[0].line.clusters[0];
    run.glyphs[0].x_advance += 3 * PT;
    run.glyphs[1].x_offset -= PT;
    let shifted = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let mark = |data: &[u8]| -> f64 {
        let source = printable(data);
        assert_eq!(source.matches("> Tj").count(), 1);
        assert!(source.contains("<01> <00710301>"));
        source
            .split_once("\nf\n")
            .unwrap()
            .1
            .lines()
            .find(|s| s.ends_with(" m"))
            .unwrap()
            .split_ascii_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    assert_eq!(first_point(&before), first_point(&shifted));
    assert!((mark(&shifted) - mark(&before) - 1000.0 / 6.0).abs() < 1e-5);
}

/// 100 dots, where a line that starts at 12 pt is written.
const LEFT: &str = "12";

/// The baseline of a line from the bottom of its page, as the file states it.
fn height(page: &OutputPage, index: usize) -> String {
    let (item, line) = (&page.lines[index], &page.lines[index].line);
    let (baseline, height) = (item.baseline, page.height);
    pt(height - places::baseline(baseline, line.ascent, line.thickness, height))
}

#[test]
fn distinct_horizontal_em_and_glyph_offsets_use_the_printed_baseline_once() {
    let (snapshot, fonts, mut page) = sample("A", FONT);
    page.lines[0].line.clusters[0].x_size_emu = 9 * PT;
    let before = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let glyph = &mut page.lines[0].line.clusters[0].glyphs[0];
    glyph.x_offset += 9 * PT / 4;
    glyph.y_offset -= 12 * PT / 5;
    let after = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let data = printable(&after);
    let y = height(&page, 0);
    assert!(data.contains(&format!("9 0 0 12 {LEFT} {y} Tm <01> Tj")));
    let rect = &page.rects[0];
    let place = [rect.x, rect.y, rect.width, rect.height];
    let [x, y, width, height] = places::rectangle(place, [page.width, page.height]).map(pt);
    assert!(data.contains(&format!("1 0 0 rg\n{x} {y} {width} {height} re f")));
    let (x, y) = first_point(&before);
    let (moved_x, moved_y) = first_point(&after);
    assert!((moved_x - x - 250.0).abs() < 1e-5);
    assert!((moved_y - y + 200.0).abs() < 1e-5);
}

fn permissions(value: u16) -> Vec<u8> {
    set_permissions(FONT, value)
}

fn set_permissions(font: &[u8], value: u16) -> Vec<u8> {
    let mut data = font.to_vec();
    let count = u16::from_be_bytes([data[4], data[5]]) as usize;
    let table = data[12..]
        .as_chunks::<16>()
        .0
        .iter()
        .take(count)
        .find(|record| &record[..4] == b"OS/2")
        .unwrap();
    let offset = u32::from_be_bytes(table[8..12].try_into().unwrap()) as usize;
    data[offset + 8..offset + 10].copy_from_slice(&value.to_be_bytes());
    data
}

#[test]
fn restricted_bitmap_and_no_subsetting_fonts_cannot_emit_outlines() {
    for flags in [0x0002, 0x0100, 0x0200, 0x0104, 0x0204] {
        let (snapshot, fonts, page) = sample("A", &permissions(flags));
        let id = page.lines[0].line.clusters[0].font;
        assert_eq!(
            encode(&snapshot, &fonts, &[&page], &mut || false),
            Err(PdfError::EmbeddingDenied(id))
        );
    }
    // "The font may be embedded ... for purposes of viewing or printing the document."
    for flags in [0x0004, 0x0008] {
        let (snapshot, fonts, page) = sample("A", &permissions(flags));
        assert!(encode(&snapshot, &fonts, &[&page], &mut || false).is_ok());
    }
}

#[test]
fn missing_font_glyph_bad_mapping_and_unsupported_geometry_do_not_discard_visible_text() {
    let (snapshot, fonts, mut page) = sample("A", FONT);
    let object = page.lines[0].object;
    let font = page.lines[0].line.clusters[0].font;
    assert_eq!(
        encode(&snapshot, &Fonts::default(), &[&page], &mut || false),
        Err(PdfError::Font {
            font,
            source: LayoutError::MissingFont
        })
    );
    page.lines[0].line.clusters[0].sideways = true;
    assert_eq!(
        encode(&snapshot, &fonts, &[&page], &mut || false),
        Err(PdfError::Unsupported(object))
    );
    page.lines[0].line.clusters[0].sideways = false;
    page.lines[0].source = Some(0..2);
    assert_eq!(
        encode(&snapshot, &fonts, &[&page], &mut || false),
        Err(PdfError::InvalidText(object))
    );
    page.lines[0].source = Some(0..1);
    page.lines[0].line.clusters[0].glyphs[0].id = 0;
    assert_eq!(
        encode(&snapshot, &fonts, &[&page], &mut || false),
        Err(PdfError::UnsupportedGlyph { font, glyph: 0 })
    );
}

#[test]
fn subsets_split_after_255_codes_and_cmaps_after_100_mappings() {
    let (snapshot, fonts, mut page) = sample(&"A".repeat(256), FONT);
    let clusters = &mut page.lines[0].line.clusters;
    assert_eq!(clusters.len(), 256);
    for (index, item) in clusters.iter_mut().enumerate() {
        item.x_size_emu += index as i64;
    }
    let data = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let text = printable(&data);
    assert_eq!(text.matches("/Subtype /Type3").count(), 2);
    assert_eq!(text.matches("100 beginbfchar").count(), 2);
    assert_eq!(text.matches("55 beginbfchar").count(), 1);
    assert_eq!(text.matches("\n1 beginbfchar").count(), 1);
    assert_eq!(text.matches("> <0041>").count(), 256);
    assert_eq!(text.matches("> Tj").count(), 256);
}

fn occurrences(data: &[u8], pattern: &[u8]) -> usize {
    data.windows(pattern.len())
        .filter(|s| *s == pattern)
        .count()
}

#[test]
fn pictures_are_cropped_before_embedding_with_alpha_and_correct_stacking_order() {
    let bytes = br##"<svg xmlns="http://www.w3.org/2000/svg" width="4" height="1"><rect width="1" height="1" fill="#ff0000"/><rect x="1" width="1" height="1" fill="#0000ff"/><rect x="3" width="1" height="1" fill="#00ff00"/></svg>"##;
    let picture = Picture {
        data: picture_data(bytes.as_slice().into()).unwrap(),
        crop: Crop::new(25_000, 0, 25_000, 0).unwrap(),
        alt_text: "EOC".into(),
    };
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into()).unwrap();
    let mut model = Model::default();
    model.insert(Object::Paragraph("A".into())).unwrap();
    let object = model
        .insert(Object::Drawing(Drawing {
            left_emu: 0,
            top_emu: 0,
            width_emu: 254_000,
            height_emu: 127_000,
            shape: Shape::Picture(picture),
        }))
        .unwrap();
    let (snapshot, mut page) = sheet(model, &mut fonts, "A");
    for behind in [true, false] {
        page.images.push(PrintedImage {
            object,
            x: 0,
            y: PT,
            width: 20 * PT,
            height: 10 * PT,
            bounds: eoc_doc::WrapRect {
                left: 0,
                top: PT,
                right: 20 * PT,
                bottom: 11 * PT,
            },
            behind,
            repeated: false,
        });
    }
    let data = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    // Drawn behind and before the text, but stored once: its samples and their mask.
    assert_eq!(occurrences(&data, b" Do\n"), 2);
    assert_eq!(occurrences(&data, b"/Width 2 /Height 1"), 2);
    assert_eq!(occurrences(&data, b"/SMask "), 1);
    assert_eq!(occurrences(&data, b"/Alt <FEFF0045004F0043>"), 2);
    assert_eq!(
        occurrences(&data, b"stream\n\x00\x00\xff\x00\x00\x00\nendstream"),
        1
    );
    assert_eq!(occurrences(&data, b"stream\n\xff\x00\nendstream"), 1);
    assert_eq!(occurrences(&data, b"<svg"), 0);
    let content = String::from_utf8_lossy(&data);
    let rect = content.find(" re f\n").unwrap();
    let text = content.find(" Tm <").unwrap();
    assert!(
        content.find(" Do\n").unwrap() < rect
            && rect < text
            && text < content.rfind(" Do\n").unwrap()
    );
    page.images.truncate(1);
    page.images[0].x = -10 * PT;
    let clipped = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    assert_eq!(occurrences(&clipped, b"/Width 1 /Height 1"), 2);
    // The clear sample is one black bit, and its mask one byte.
    assert_eq!(occurrences(&clipped, b"/BitsPerComponent 1 "), 1);
    assert_eq!(occurrences(&clipped, b"stream\n\x00\nendstream"), 2);
}

#[test]
fn only_a_visible_notdef_with_a_matching_diagnostic_can_reuse_a_character_program() {
    use eoc_text::FontIssueKind;

    let mut fonts = Fonts::default();
    let actual = fonts.add_embedded(FONT.into()).unwrap()[0];
    let mut model = Model::default();
    model
        .insert(Object::Paragraph("\u{10ffff}".into()))
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let page = eoc_doc::paginate(&snapshot, &mut fonts, &eoc_doc::PrintOptions::default())
        .unwrap()
        .pop()
        .unwrap();
    let line = &page.lines[0];
    assert_eq!(line.line.clusters[0].glyphs[0].id, 0);
    let diagnostic = line
        .issues
        .iter()
        .find(|i| i.kind == FontIssueKind::MissingGlyph)
        .unwrap();
    assert_eq!(diagnostic.used, actual);
    let mut second = page.clone();
    second.physical = 2;
    let bytes = encode(&snapshot, &fonts, &[&page, &second], &mut || false).unwrap();
    let data = printable(&bytes);
    assert!(data.contains("<01> <DBFFDFFF>"));
    assert!(data.contains("h\nf\n"));
    assert_eq!(data.matches(" d1\n").count(), 1);
    assert_eq!(data.matches("> Tj\n").count(), 2);

    for change in 0..4 {
        let mut issue = diagnostic.clone();
        match change {
            0 => issue.kind = FontIssueKind::MissingFont,
            1 => issue.used.index += 1,
            2 => issue.bytes.end -= 1,
            _ => issue.bytes.start += 1,
        }
        second.lines[0].issues = vec![issue];
        assert_eq!(
            encode(&snapshot, &fonts, &[&page, &second], &mut || false),
            Err(PdfError::UnsupportedGlyph {
                font: actual,
                glyph: 0
            })
        );
    }
}

/// SimSun and other fonts have an empty box. Office prints a blank for it and goes on.
#[test]
fn a_missing_character_whose_box_is_empty_is_blank_and_keeps_its_text() {
    let mut bytes = FONT.to_vec();
    let table = |tag: &[u8]| {
        let count = usize::from(u16::from_be_bytes([FONT[4], FONT[5]]));
        let directory = FONT[12..12 + count * 16].as_chunks::<16>().0;
        let entry = directory.iter().find(|entry| &entry[..4] == tag).unwrap();
        u32::from_be_bytes(entry[8..12].try_into().unwrap()) as usize
    };
    let (loca, head) = (table(b"loca"), table(b"head"));
    let size = if FONT[head + 51] == 0 { 2 } else { 4 };
    bytes.copy_within(loca + size..loca + 2 * size, loca);
    let mut fonts = Fonts::default();
    fonts.add_embedded(bytes.into()).unwrap();
    let mut model = Model::default();
    model
        .insert(Object::Paragraph("A\u{10ffff}".into()))
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let page = eoc_doc::paginate(&snapshot, &mut fonts, &eoc_doc::PrintOptions::default())
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(page.lines[0].issues.len(), 1);
    let bytes = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let data = printable(&bytes);
    assert_eq!(data.matches("h\nf\n").count(), 1);
    assert!(data.contains("<02> <DBFFDFFF>"));
}

/// Word prints an emoji as a picture, Excel as its black outline.
#[test]
fn a_glyph_in_colour_becomes_a_picture_except_in_workbooks() {
    use eoc_text::{OfficeApp, OfficeFonts};
    let face = ttf_parser::Face::parse(FONT, 0).unwrap();
    let glyph = |c| face.glyph_index(c).unwrap().0;
    let data = tables::colored(FONT, glyph('a'), [glyph('H'), glyph('I')]);
    for (app, pictures) in [(OfficeApp::Word, 1), (OfficeApp::Excel, 0)] {
        let mut fonts = Fonts::default();
        fonts.add_embedded(data.clone().into()).unwrap();
        fonts.follow_office(OfficeFonts::new(app, None));
        let mut model = Model::default();
        model.insert(Object::Paragraph("aHa".into())).unwrap();
        let snapshot = Document::new(model).unwrap().snapshot().unwrap();
        let page = eoc_doc::paginate(&snapshot, &mut fonts, &eoc_doc::PrintOptions::default())
            .unwrap()
            .pop()
            .unwrap();
        let bytes = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
        let data = String::from_utf8_lossy(&bytes);
        // One picture and its opacity serve both letters.
        assert_eq!(data.matches("/Subtype /Image").count(), 2 * pictures);
        assert_eq!(data.matches(" 0 d0\n").count(), pictures);
        assert_eq!(data.matches(" d1\n").count(), 2 - pictures);
        assert!(data.contains("<01> <0061>"));
    }
}

#[test]
fn formula_only_pages_check_font_permissions_baseline_and_missing_resources() {
    use eoc_model::Equation;

    let mut model = Model::default();
    model
        .insert(Object::Equation(Equation::Fraction {
            numerator: Equation::Atom("1".into()).into(),
            denominator: Equation::Atom("2".into()).into(),
        }))
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    for flags in [0x0002, 0x0004, 0x0100, 0x0200, 0x0008] {
        let mut fonts = Fonts::default();
        let id = fonts.add_embedded(permissions(flags).into()).unwrap()[0];
        let mut page = eoc_doc::paginate(&snapshot, &mut fonts, &eoc_doc::PrintOptions::default())
            .unwrap()
            .pop()
            .unwrap();
        assert!(page.lines.is_empty());
        assert_eq!(page.equations.len(), 1);
        let result = encode(&snapshot, &fonts, &[&page], &mut || false);
        if !matches!(flags, 4 | 8) {
            assert_eq!(result, Err(PdfError::EmbeddingDenied(id)));
            continue;
        }
        assert!(printable(&result.unwrap()).contains("/S /Formula "));
        assert_eq!(
            encode(&snapshot, &Fonts::default(), &[&page], &mut || false),
            Err(PdfError::Font {
                font: id,
                source: LayoutError::MissingFont
            })
        );
        page.equations[0].baseline += 1;
        assert_eq!(
            encode(&snapshot, &fonts, &[&page], &mut || false),
            Err(PdfError::InvalidPage(1))
        );
    }
}

#[test]
fn formula_checks_the_actual_fallback_face_of_a_superscript() {
    use eoc_model::Equation;

    let mut model = Model::default();
    model
        .insert(Object::Equation(Equation::Power {
            base: Equation::Atom("x".into()).into(),
            exponent: Equation::Atom("一".into()).into(),
        }))
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into()).unwrap();
    let hans = include_bytes!("../../../../tests/fixtures/fonts/Hans/font.ttf");
    let restricted = fonts.add_embedded(set_permissions(hans, 2).into()).unwrap()[0];
    let options = eoc_doc::PrintOptions {
        default_style: TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        },
        ..eoc_doc::PrintOptions::default()
    };
    let page = eoc_doc::paginate(&snapshot, &mut fonts, &options)
        .unwrap()
        .pop()
        .unwrap();
    let (tree_path, issue) = &page.equations[0].layout.font_issues()[0];
    assert_eq!(tree_path, &[1]);
    assert_eq!(issue.used, restricted);
    assert_eq!(
        encode(&snapshot, &fonts, &[&page], &mut || false),
        Err(PdfError::EmbeddingDenied(restricted))
    );
}

#[test]
fn exact_line_clips_only_its_text_at_the_measured_ascent() {
    let (snapshot, fonts, mut page) = sample("A", FONT);
    let line = &mut page.lines[0];
    line.line.thickness = 6 * PT;
    line.line.ascent = 4 * PT;
    line.clip = true;
    let mut next = line.clone();
    next.clip = false;
    next.baseline += 6 * PT;
    page.lines.push(next);
    let bytes = encode(&snapshot, &fonts, &[&page], &mut || false).unwrap();
    let data = printable(&bytes);
    assert_eq!(data.matches(" re W n\n").count(), 1);
    assert!(data.contains("\nq\n0 176 3200 6 re W n\n0 0 1 rg\nBT\n"));
    let [first, second] = [0, 1].map(|index| height(&page, index));
    assert!(data.contains(&format!("{LEFT} {first} Tm <01> Tj\nET\nQ\nEMC\n/P ")));
    assert!(data.contains(&format!("{LEFT} {second} Tm <01> Tj\nET\nEMC\n")));
    let object = page.lines[0].object;
    page.lines[0].line.ascent = i64::MAX;
    assert_eq!(
        encode(&snapshot, &fonts, &[&page], &mut || false),
        Err(PdfError::InvalidText(object))
    );
}

#[test]
fn continued_table_header_is_the_original_outline_without_an_extra_tag_or_character() {
    use eoc_model::{Cell, Page, ParagraphProperties, Section, Table, TableLayout};

    let mut table = Table::new(3, 1).unwrap();
    for (row, text) in ["H", "A", "B"].into_iter().enumerate() {
        table
            .set(
                row as u32,
                0,
                Cell {
                    text: text.into(),
                    ..Cell::default()
                },
            )
            .unwrap();
    }
    table
        .set_document_layout(TableLayout {
            header_rows: 1,
            ..TableLayout::default()
        })
        .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(table)).unwrap();
    let end = model.insert(Object::Paragraph("C".into())).unwrap();
    model
        .set_paragraph_properties(
            end,
            ParagraphProperties {
                section: Some(Box::new(Section {
                    page: Page {
                        width: 3440,
                        height: 2094,
                        top: 720,
                        bottom: 720,
                        left: 720,
                        right: 720,
                        header: 240,
                        footer: 240,
                        ..Page::default()
                    },
                    ..Section::default()
                })),
                ..ParagraphProperties::default()
            },
        )
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into()).unwrap();
    let pages =
        eoc_doc::paginate(&snapshot, &mut fonts, &eoc_doc::PrintOptions::default()).unwrap();
    assert_eq!(pages.len(), 3);
    assert_eq!(pages[0].lines[0].object, id);
    let header = &pages[1].lines[0];
    assert!(header.repeated && header.cell.is_none() && header.source.is_none());
    let bytes = encode(&snapshot, &fonts, &[&pages[0], &pages[1]], &mut || false).unwrap();
    let source = printable(&bytes);
    assert_eq!(source.matches("/Subtype /Form ").count(), 1);
    assert_eq!(
        source
            .matches("/Artifact << /Type /Pagination /Subtype /Header >> BDC")
            .count(),
        1
    );
    assert_eq!(source.matches("> Tj").count(), 3);
    assert_eq!(source.matches("/MCID ").count(), 3);
    assert_eq!(source.matches("/S /P ").count(), 3);
    assert_eq!(source.matches("> <0048>").count(), 1);
    let first = source
        .split_once(" d1\n")
        .unwrap()
        .1
        .split_once("\nendstream")
        .unwrap()
        .0;
    let form = source
        .split_once("/Subtype /Form ")
        .unwrap()
        .1
        .split_once("\nstream\n")
        .unwrap()
        .1
        .split_once("\nendstream")
        .unwrap()
        .0;
    assert!(first.contains(" m\n") && first.contains("f\n"));
    assert_eq!(first, form);
    let copied = encode(&snapshot, &fonts, &[&pages[1]], &mut || false).unwrap();
    let copied = printable(&copied);
    assert!(copied.contains("/Subtype /Form ") && copied.contains(" Do Q\n"));
    assert_eq!(copied.matches("> Tj").count(), 1);
    assert!(copied.contains("> <0042>") && !copied.contains("> <0048>"));
}

#[test]
fn repeated_rtl_ink_keeps_combining_offsets_clipping_and_scale_when_only_copies_are_selected() {
    let (snapshot, fonts, mut page) = sample("q\u{301}", FONT);
    let line = &mut page.lines[0];
    line.source = None;
    line.repeated = true;
    line.line.thickness = 6 * PT;
    line.line.ascent = 4 * PT;
    line.clip = true;
    let cluster = &mut line.line.clusters[0];
    assert_eq!(cluster.glyphs.len(), 2);
    cluster.rtl = true;
    cluster.x_size_emu = 9 * PT;
    cluster.glyphs[1].x_offset += PT;
    let mut second = page.clone();
    second.physical = 2;
    second.lines[0].baseline += 6 * PT;
    let data = encode(&snapshot, &fonts, &[&page, &second], &mut || false).unwrap();
    let source = printable(&data);
    for token in [
        " Tj",
        "/ToUnicode",
        "/MCID ",
        "/ActualText",
        "/Subtype /Type3",
        "/S /P ",
    ] {
        assert!(!source.contains(token));
    }
    assert_eq!(source.matches("/Subtype /Form ").count(), 1);
    assert_eq!(source.matches("/Matrix [0.001 0 0 0.001 0 0]").count(), 1);
    assert_eq!(source.matches("\nf\n").count(), 2);
    assert_eq!(source.matches(" Do Q\nQ\nEMC\n").count(), 2);
    for (bottom, page) in [(176, &page), (170, &second)] {
        let y = height(page, 0);
        assert!(source.contains(&format!(
            "\nq\n0 {bottom} 3200 6 re W n\n0 0 1 rg\nq 9 0 0 12 12 {y} cm /G"
        )));
    }
    let mut wrong = second.clone();
    wrong.lines[0].line.clusters[0].bytes.start = 1;
    assert_eq!(
        encode(&snapshot, &fonts, &[&wrong], &mut || false),
        Err(PdfError::InvalidText(wrong.lines[0].object))
    );
}

#[test]
fn a_repeated_fragment_never_registers_a_second_destination_or_link() {
    use eoc_model::{ParagraphProperties, ReferenceKind, TextReference};

    let mut model = Model::default();
    let object = model.insert(Object::Paragraph("A".into())).unwrap();
    model
        .set_paragraph_properties(
            object,
            ParagraphProperties {
                references: vec![
                    TextReference {
                        bytes: 0..1,
                        kind: ReferenceKind::Bookmark("P1".into()),
                    },
                    TextReference {
                        bytes: 0..1,
                        kind: ReferenceKind::Hyperlink("#P1".into()),
                    },
                ],
                ..ParagraphProperties::default()
            },
        )
        .unwrap();
    let mut fonts = Fonts::default();
    fonts.add_embedded(FONT.into()).unwrap();
    let (snapshot, first) = sheet(model, &mut fonts, "A");
    let mut second = first.clone();
    second.physical = 2;
    second.lines[0].repeated = true;
    let bytes = encode(&snapshot, &fonts, &[&first, &second], &mut || false).unwrap();
    let source = printable(&bytes);
    assert_eq!(source.matches("/Title <FEFF00500031>").count(), 1);
    assert_eq!(source.matches("/Subtype /Link ").count(), 1);
    assert_eq!(source.matches("/S /Link ").count(), 1);
    assert_eq!(source.matches("> Tj").count(), 1);
    let selected = encode(&snapshot, &fonts, &[&second], &mut || false).unwrap();
    let selected = printable(&selected);
    assert!(!selected.contains("/Outlines ") && !selected.contains("/Subtype /Link "));
    assert!(selected.contains("/Subtype /Form "));
}

#[test]
fn repeated_outlines_require_font_permissions_and_each_missing_glyph_diagnostic() {
    let (snapshot, fonts, mut page) = sample("A", &permissions(2));
    let font = page.lines[0].line.clusters[0].font;
    page.lines[0].repeated = true;
    assert_eq!(
        encode(&snapshot, &fonts, &[&page], &mut || false),
        Err(PdfError::EmbeddingDenied(font))
    );
    let mut fonts = Fonts::default();
    let font = fonts.add_embedded(FONT.into()).unwrap()[0];
    let mut model = Model::default();
    model
        .insert(Object::Paragraph("\u{10ffff}".into()))
        .unwrap();
    let snapshot = Document::new(model).unwrap().snapshot().unwrap();
    let mut first = eoc_doc::paginate(&snapshot, &mut fonts, &eoc_doc::PrintOptions::default())
        .unwrap()
        .pop()
        .unwrap();
    first.lines[0].repeated = true;
    let mut second = first.clone();
    second.physical = 2;
    let data = encode(&snapshot, &fonts, &[&first, &second], &mut || false).unwrap();
    assert_eq!(printable(&data).matches("/Subtype /Form ").count(), 1);
    second.lines[0].issues.clear();
    assert_eq!(
        encode(&snapshot, &fonts, &[&first, &second], &mut || false),
        Err(PdfError::UnsupportedGlyph { font, glyph: 0 })
    );
}
