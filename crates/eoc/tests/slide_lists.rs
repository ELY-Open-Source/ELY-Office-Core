//! Numbers of lists on slides as Microsoft PowerPoint 16.0.20625 printed them.
use std::io::{Cursor, Read, Write};

use eoc::model::{EMU_PER_PT, Snapshot};
use eoc::{
    Conformance, FileFormat, OdfVersion, SaveTarget, Session, render::layout_slide_text,
    text::Fonts,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// What stands before a paragraph. Every paragraph has the text "q", or none.
enum Item {
    /// The kind of number and where it starts.
    Number(&'static str, Option<u32>),
    Bullet,
    Plain,
    EmptyNumber,
    EmptyPlain,
}
use Item::*;

const DOT: &str = "arabicPeriod";
const N: Item = Number(DOT, None);
const FOUR: Item = Number(DOT, Some(4));

fn deck(items: &[(u8, Item)]) -> Vec<u8> {
    let text: String = items
        .iter()
        .map(|(level, item)| {
            let number = |kind: &str, start: &Option<u32>| {
                let start = start.map_or_else(String::new, |n| format!(r#" startAt="{n}""#));
                format!(r#"<a:buAutoNum type="{kind}"{start}/>"#)
            };
            let (mark, run) = match item {
                Number(kind, start) => (number(kind, start), true),
                Bullet => (r#"<a:buChar char="•"/>"#.into(), true),
                Plain => ("<a:buNone/>".into(), true),
                EmptyNumber => (number(DOT, &None), false),
                EmptyPlain => ("<a:buNone/>".into(), false),
            };
            let run = if run { "<a:r><a:t>q</a:t></a:r>" } else { "" };
            let start = 342_900 * (u32::from(*level) + 1);
            format!(
                r#"<a:p><a:pPr marL="{start}" lvl="{level}" indent="-342900">{mark}</a:pPr>{run}</a:p>"#
            )
        })
        .collect();
    around(&text)
}

/// A deck with one text box that holds these paragraphs.
fn around(text: &str) -> Vec<u8> {
    let shape = format!(
        r#"<p:sp xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:nvSpPr><p:cNvPr id="9" name="b"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="3600000" cy="3600000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/>{text}</p:txBody></p:sp></p:spTree>"#
    );
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let bytes = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut file = input.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name == "ppt/slides/slide1.xml" {
            let slide = String::from_utf8(data).unwrap();
            assert_eq!(slide.matches("</p:spTree>").count(), 1);
            data = slide.replace("</p:spTree>", &shape).into_bytes();
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> (Session<'_>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    (session, state)
}

/// The marks before the paragraphs, without those that show none.
fn marks(state: &Snapshot) -> String {
    let model = state.model();
    let content = model.effective_box(*model.order().last().unwrap()).unwrap();
    let labels = content.list_labels(&mut 10_000).unwrap();
    let shown: Vec<_> = labels
        .into_iter()
        .filter(|label| !label.is_empty())
        .collect();
    shown.join(" ")
}

#[test]
fn lists_count_as_in_powerpoint_and_keep_their_numbers_in_odp() {
    let roman = || Number("romanUcPeriod", None);
    for (items, printed) in [
        (vec![(0, FOUR), (0, FOUR)], "4. 5."),
        (
            vec![
                (0, FOUR),
                (0, FOUR),
                (0, Number(DOT, Some(7))),
                (0, Number(DOT, Some(7))),
            ],
            "4. 5. 7. 8.",
        ),
        (vec![(0, FOUR), (0, N), (0, FOUR)], "4. 1. 4."),
        (vec![(0, N), (0, FOUR), (0, N)], "1. 4. 1."),
        (
            vec![(0, Number(DOT, Some(1))), (0, N), (0, Number(DOT, Some(1)))],
            "1. 2. 3.",
        ),
        (vec![(0, N), (0, N), (0, Plain), (0, N)], "1. 2. 1."),
        (vec![(0, N), (0, Bullet), (0, N)], "1. • 1."),
        (vec![(0, N), (0, EmptyNumber), (0, N)], "1. 2."),
        (vec![(0, N), (0, EmptyPlain), (0, N)], "1. 1."),
        (
            vec![(0, N), (1, N), (1, N), (0, N), (1, N)],
            "1. 1. 2. 2. 1.",
        ),
        (vec![(0, N), (1, Bullet), (0, N)], "1. • 2."),
        (vec![(0, N), (1, Plain), (0, N)], "1. 2."),
        (vec![(1, N), (0, N), (1, N)], "1. 1. 1."),
        (vec![(1, N), (0, Plain), (1, N)], "1. 1."),
        (vec![(0, N), (0, roman()), (0, N)], "1. I. 1."),
        (
            vec![(0, N), (2, N), (1, N), (2, N), (0, N)],
            "1. 1. 1. 1. 2.",
        ),
        (vec![(0, FOUR), (1, N), (0, FOUR)], "4. 1. 5."),
        (vec![(0, FOUR), (0, Plain), (0, FOUR)], "4. 4."),
        (
            vec![
                (0, N),
                (1, Number(DOT, Some(3))),
                (0, N),
                (1, Number(DOT, Some(3))),
            ],
            "1. 3. 2. 3.",
        ),
        (
            vec![(0, N), (0, Number("arabicParenR", None)), (0, N)],
            "1. 1) 1.",
        ),
    ] {
        let bytes = deck(&items);
        let (session, state) = open(&bytes);
        assert_eq!(marks(&state), printed);
        let plan = session
            .plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_4))
            .unwrap();
        let saved = plan.encode_confirmed().unwrap();
        let (_, copy) = open(&saved);
        assert_eq!(marks(&copy), printed, "ODP");
    }
}

/// A number takes all of its look from the first run that has text, and never the font of the list. A
/// bullet takes size and color, and the font when it has none of its own.
#[test]
fn the_mark_of_a_list_looks_like_the_first_run() {
    let number = r#"<a:buFont typeface="EOC-Hans"/><a:buAutoNum type="arabicPeriod"/>"#;
    let bullet = r#"<a:buFont typeface="EOC-Hans"/><a:buChar char="中"/>"#;
    let run = |own: &str, inner: &str, text: &str| {
        format!(
            r#"<a:r><a:rPr lang="en-US" {own}>{inner}<a:latin typeface="EOC-Latn"/></a:rPr><a:t>{text}</a:t></a:r>"#
        )
    };
    let red = r#"<a:solidFill><a:srgbClr val="FF0000"/></a:solidFill>"#;
    let rest = run(r#"sz="1800""#, "", "B");
    for (mark, first, size, color, bold) in [
        (number, run(r#"sz="1800""#, "", "A"), 18, None, None),
        (
            number,
            run(r#"sz="2800" b="1""#, red, "A"),
            28,
            Some([255, 0, 0]),
            Some(true),
        ),
        (
            bullet,
            run(r#"sz="2800" b="1""#, red, "A"),
            28,
            Some([255, 0, 0]),
            Some(true),
        ),
        (
            number,
            run(r#"sz="1800" baseline="30000""#, "", "A"),
            18,
            None,
            None,
        ),
        (number, run(r#"sz="2800" b="1""#, red, ""), 18, None, None),
    ] {
        let text = format!(
            r#"<a:p><a:pPr marL="457200" indent="-457200">{mark}</a:pPr>{first}{rest}</a:p>"#
        );
        let bytes = around(&text);
        let (_session, state) = open(&bytes);
        let model = state.model();
        let content = model.effective_box(*model.order().last().unwrap()).unwrap();
        let paragraph = &content.paragraphs[0];
        let color = color.or(paragraph.format.color_rgb);
        assert_eq!(paragraph.mark_color(), color, "{first}");
        assert_eq!(paragraph.lead.as_ref().unwrap().bold, bold, "{first}");
        let mut fonts = Fonts::default();
        for data in [
            include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
            include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
        ] {
            fonts.add_embedded(data.into()).unwrap();
        }
        let layout = layout_slide_text(&mut fonts, &content).unwrap();
        let line = &layout.lines[0].payload;
        let label = &line.label.as_ref().unwrap().clusters[0];
        assert_eq!(label.size_emu, size * EMU_PER_PT, "{first}");
        assert_eq!(label.rise_emu, 0);
        let same = label.font == line.line.clusters[0].font;
        assert_eq!(same, mark == number, "{first}");
    }
}
