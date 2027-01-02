//! Text at the sides of its box stands where Microsoft PowerPoint 16.0.20625 printed it.
use std::io::{Cursor, Read, Write};

use eoc::model::EMU_PER_PT;
use eoc::render::layout_slide_text;
use eoc::text::Fonts;
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// The start of each line in points from the left side of a shape of 220 by 157.5 pt, in the direction
/// that its text is read.
fn starts(geometry: &str, flips: &str, margins: &str, paragraphs: &[(&str, &str)]) -> Vec<f64> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let blank = session.document(id).unwrap().snapshot().unwrap();
    let bytes = session.encode(&blank, SaveTarget::NewFile).unwrap();
    let text: String = paragraphs
        .iter()
        .map(|(side, text)| {
            format!(
                r#"<a:p><a:pPr algn="{side}"/><a:r><a:rPr lang="zh-CN" sz="4000"/><a:t>{text}</a:t></a:r></a:p>"#
            )
        })
        .collect();
    let shape = format!(
        r#"<p:sp xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><p:nvSpPr><p:cNvPr id="9" name="b"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm{flips}><a:off x="0" y="0"/><a:ext cx="2793992" cy="2000000"/></a:xfrm><a:prstGeom prst="{geometry}"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr{margins}/><a:lstStyle/>{text}</p:txBody></p:sp></p:spTree>"#
    );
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
    let bytes = out.finish().unwrap().into_inner();
    let mut session = Session::default();
    let id = session.open_bytes(&bytes).unwrap();
    let state = session.document(id).unwrap().snapshot().unwrap();
    let model = state.model();
    let id = *model.order().last().unwrap();
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf").as_slice(),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    let layout = layout_slide_text(&mut fonts, &model.effective_box(id).unwrap()).unwrap();
    let lines = layout.lines.iter();
    lines
        .map(|line| line.x as f64 / EMU_PER_PT as f64)
        .collect()
}

fn near(found: &[f64], printed: &[f64], case: &str) {
    let close = found.iter().zip(printed).all(|(a, b)| (a - b).abs() < 0.3);
    assert!(
        close && found.len() == printed.len(),
        "{case}: {found:?}, PowerPoint {printed:?}"
    );
}

#[test]
fn the_room_beside_the_text_of_a_shape_mirrors_and_the_margins_do_not() {
    let (wide, both) = (r#" flipH="1""#, r#" flipH="1" flipV="1""#);
    let (high, own) = (r#" flipV="1""#, r#" lIns="0" rIns="508000""#);
    for (geometry, flips, margins, start) in [
        ("rightArrow", "", "", 7.2),
        ("rightArrow", wide, "", 46.6),
        ("rightArrow", high, "", 46.5),
        ("rightArrow", both, "", 7.2),
        ("rect", wide, own, 0.),
        ("rightArrow", "", own, 0.),
        ("rightArrow", wide, own, 39.4),
        ("rightArrow", high, own, 39.3),
        ("rightArrow", both, own, 0.),
        ("rtTriangle", "", "", 25.5),
    ] {
        let found = starts(geometry, flips, margins, &[("l", "A")]);
        near(&found, &[start], &format!("{geometry}{flips}{margins}"));
    }
}

#[test]
fn centred_text_moves_as_a_whole_when_a_line_is_too_wide() {
    // The mark after five signs hangs out of the box. PowerPoint was asked with a comma, which the test
    // font lacks.
    let wide = "中中中中中。中";
    for (paragraphs, printed) in [
        (&[("ctr", wide)][..], &[-10., 72.9][..]),
        (&[("ctr", wide), ("ctr", "中")], &[-10., 72.9, 72.9]),
        (&[("ctr", wide), ("l", "中")], &[7.2, 90., 7.2]),
        (&[("ctr", wide), ("r", "中")], &[7.2, 90., 172.8]),
        (&[("l", wide)], &[7.2, 7.2]),
        (&[("r", wide)], &[7.2, 172.8]),
        (&[("ctr", "中中中中中中")], &[10., 90.]),
    ] {
        let found = starts("rect", "", "", paragraphs);
        near(&found, printed, &format!("{paragraphs:?}"));
    }
}
