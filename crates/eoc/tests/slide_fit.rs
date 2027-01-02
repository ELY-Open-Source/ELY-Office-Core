//! Fitted text of an opened deck keeps the scale of its file, as Microsoft PowerPoint 16.0.20625
//! draws it, until someone changes the text.
use std::io::{Cursor, Read, Write};

use eoc::model::{BoxWriting, Drawing, EMU_PER_PT, EditTarget, ObjectId, Shape, Snapshot};
use eoc::render::layout_slide_text;
use eoc::text::Fonts;
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

/// A text box of 300 by 120 pt with two paragraphs in 20 pt.
fn deck(fit: &str, spacing: &str, place: &str) -> Vec<u8> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let page = start.model().slides()[0];
    let drawing = Drawing {
        left_emu: 0,
        top_emu: 0,
        width_emu: 300 * EMU_PER_PT as u64,
        height_emu: 120 * EMU_PER_PT as u64,
        shape: Shape::TextBox("text".into()),
    };
    let edited = document
        .edit(start.version(), |tx| {
            tx.insert_on_slide(page, drawing).map(drop)
        })
        .unwrap();
    let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let words = "AAA ".repeat(40);
    let paragraph = format!(
        r#"<a:p><a:pPr>{spacing}</a:pPr><a:r><a:rPr sz="2000"/><a:t>{words}</a:t></a:r></a:p>"#
    );
    let mut input = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..input.len() {
        let mut file = input.by_index(index).unwrap();
        let name = file.name().unwrap().into_owned();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if name == "ppt/slides/slide1.xml" {
            let text = String::from_utf8(data).unwrap();
            let from = text.find("<p:txBody").unwrap();
            let to = text.find("</p:txBody>").unwrap();
            let (head, tail) = (&text[..from], &text[to..]);
            data = format!(
                "{head}<p:txBody><a:bodyPr {place}>{fit}</a:bodyPr>{paragraph}{paragraph}{tail}"
            )
            .into_bytes();
        }
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(&data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

struct Shown {
    scale: u32,
    overflows: bool,
    /// Type size, line height and the space between the two paragraphs, in hundredths of a point.
    size: i64,
    line: i64,
    gap: i64,
}

fn shown(state: &Snapshot, id: ObjectId) -> Shown {
    let mut fonts = Fonts::default();
    let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(font.as_slice().into()).unwrap();
    let content = state.model().effective_box(id).unwrap();
    let layout = layout_slide_text(&mut fonts, &content).unwrap();
    let points = |emu: i64| (emu * 100 + EMU_PER_PT / 2) / EMU_PER_PT;
    let second = layout.lines.iter().position(|line| line.paragraph == 1);
    let [last, next] = [second.unwrap() - 1, second.unwrap()].map(|at| &layout.lines[at]);
    Shown {
        scale: layout.scale,
        overflows: layout.overflow.is_some(),
        size: points(last.payload.line.clusters[0].size_emu),
        line: points(last.height as i64),
        gap: points(next.y - last.y - last.height as i64),
    }
}

#[test]
fn an_opened_deck_shows_the_stored_scale_also_where_text_runs_over() {
    let before = r#"<a:spcBef><a:spcPts val="1000"/></a:spcBef>"#;
    let after = r#"<a:spcAft><a:spcPts val="1000"/></a:spcAft>"#;
    let half = r#"<a:spcBef><a:spcPct val="50000"/></a:spcBef>"#;
    let full = "<a:normAutofit/>";
    let scaled = r#"<a:normAutofit fontScale="70000"/>"#;
    let reduced = r#"<a:normAutofit fontScale="70000" lnSpcReduction="20000"/>"#;
    let lines = r#"<a:normAutofit lnSpcReduction="20000"/>"#;
    // Size, line and gap that PowerPoint printed, in hundredths of a point on a grid of 0.12 pt.
    for (fit, spacing, scale, printed) in [
        (full, before, 100_000, [2000, 2400, 999]),
        (scaled, before, 70_000, [1400, 1680, 1008]),
        (reduced, before, 70_000, [1400, 1344, 996]),
        (lines, before, 100_000, [2000, 1920, 996]),
        (reduced, after, 70_000, [1400, 1344, 996]),
        (full, half, 100_000, [2000, 2400, 1203]),
        (scaled, half, 70_000, [1400, 1680, 840]),
        (reduced, half, 70_000, [1400, 1344, 840]),
        (lines, half, 100_000, [2000, 1920, 1200]),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(&deck(fit, spacing, "")).unwrap();
        let state = session.document(id).unwrap().snapshot().unwrap();
        let found = shown(&state, state.model().order()[0]);
        assert_eq!(found.scale, scale, "{fit} {spacing}");
        assert!(found.overflows, "{fit} {spacing}");
        for (own, other) in [found.size, found.line, found.gap].iter().zip(printed) {
            assert!((own - other).abs() <= 12, "{fit} {spacing}: {own} {other}");
        }
    }
}

#[test]
fn a_changed_text_is_fitted_again_and_undo_returns_to_the_file() {
    for (fit, stored) in [
        ("<a:normAutofit/>", 100_000),
        (r#"<a:normAutofit fontScale="90000"/>"#, 90_000),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(&deck(fit, "", "")).unwrap();
        let document = session.document(id).unwrap();
        let opened = document.snapshot().unwrap();
        let text = opened.model().order()[0];
        // A new place on the slide says nothing about the text.
        let moved = document
            .edit(opened.version(), |tx| {
                let object = tx.model().object(text)?.clone();
                let eoc::model::Object::Drawing(mut drawing) = object else {
                    panic!()
                };
                drawing.left_emu += EMU_PER_PT;
                tx.replace(text, eoc::model::Object::Drawing(drawing))
            })
            .unwrap();
        assert_eq!(shown(&moved, text).scale, stored);
        let edited = document
            .edit(moved.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(text), &[(0..1, "B")])
            })
            .unwrap();
        let found = shown(&edited, text);
        assert!(found.scale < stored && !found.overflows, "{}", found.scale);
        let undone = document.undo(edited.version()).unwrap();
        let found = shown(&undone, text);
        assert!(found.scale == stored && found.overflows);
    }
}

/// Where the text begins and ends across its lines, from the upper edge of a horizontal box or from
/// the right edge of a box whose lines run downwards.
#[test]
fn text_that_runs_over_keeps_its_middle_or_its_lower_edge() {
    let inner = [3.6, 120. - 3.6];
    for fit in ["<a:noAutofit/>", "<a:normAutofit/>"] {
        for (anchor, vertical) in [
            ("t", false),
            ("ctr", false),
            ("b", false),
            ("just", false),
            ("dist", false),
            ("ctr", true),
            ("b", true),
        ] {
            let turned = if vertical { r#" vert="vert""# } else { "" };
            let place = format!(r#"anchor="{anchor}"{turned}"#);
            let mut session = Session::default();
            let id = session.open_bytes(&deck(fit, "", &place)).unwrap();
            let state = session.document(id).unwrap().snapshot().unwrap();
            let content = state
                .model()
                .effective_box(state.model().order()[0])
                .unwrap();
            assert_eq!(content.writing != BoxWriting::Horizontal, vertical);
            let mut fonts = Fonts::default();
            let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
            fonts.add_embedded(font.as_slice().into()).unwrap();
            let layout = layout_slide_text(&mut fonts, &content).unwrap();
            let points = |emu: i64| emu as f64 / EMU_PER_PT as f64;
            let edges = layout.lines.iter().map(|line| {
                if vertical {
                    let right = points(line.x + line.width as i64);
                    [300. - right, 300. - points(line.x)]
                } else {
                    [points(line.y), points(line.y + line.height as i64)]
                }
            });
            let edges: Vec<_> = edges.collect();
            let (first, last) = (edges[0][0], edges.last().unwrap()[1]);
            // The insets at the sides are 7.2 pt.
            let [low, high] = if vertical { [7.2, 300. - 7.2] } else { inner };
            if last - first <= high - low {
                assert!(vertical, "the text has to run over");
                continue;
            }
            let found = match anchor {
                "t" => first - low,
                "ctr" => (first + last) / 2. - (low + high) / 2.,
                _ => last - high,
            };
            assert!(found.abs() < 0.01, "{fit} {place}: {first} {last}");
        }
    }
}

fn slide(bytes: &[u8]) -> String {
    let mut text = String::new();
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut part = zip.by_name("ppt/slides/slide1.xml").unwrap();
    part.read_to_string(&mut text).unwrap();
    text
}

/// PowerPoint draws the scale of the file, so a changed text takes the one that EOC shows along.
#[test]
fn a_saved_file_holds_the_scale_that_a_changed_text_was_shown_with() {
    for (fit, reduction) in [
        ("<a:normAutofit/>", "0"),
        (
            r#"<a:normAutofit fontScale="90000" lnSpcReduction="10000"/>"#,
            "10000",
        ),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(&deck(fit, "", "")).unwrap();
        let document = session.document(id).unwrap();
        let opened = document.snapshot().unwrap();
        let text = opened.model().order()[0];
        // Showing the file is no reason to state another scale in it.
        shown(&opened, text);
        let same = session.encode(&opened, SaveTarget::NewFile).unwrap();
        assert!(slide(&same).contains(fit));
        let edited = document
            .edit(opened.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(text), &[(0..1, "B")])
            })
            .unwrap();
        let before = shown(&edited, text);
        let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
        let stated = format!(
            r#"<a:normAutofit fontScale="{}" lnSpcReduction="{reduction}"/>"#,
            before.scale
        );
        assert!(slide(&saved).contains(&stated), "{stated}");
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let state = other.document(id).unwrap().snapshot().unwrap();
        let after = shown(&state, state.model().order()[0]);
        assert_eq!((after.scale, after.size), (before.scale, before.size));
        assert!(!after.overflows);
        // Undo leads back to the scale of the file.
        let undone = document.undo(edited.version()).unwrap();
        shown(&undone, text);
        let saved = session.encode(&undone, SaveTarget::NewFile).unwrap();
        assert!(slide(&saved).contains(fit));
    }
}

#[test]
fn a_text_that_was_saved_small_grows_again_when_most_of_it_goes() {
    let fit = r#"<a:normAutofit fontScale="40000"/>"#;
    let mut session = Session::default();
    let id = session.open_bytes(&deck(fit, "", "")).unwrap();
    let document = session.document(id).unwrap();
    let opened = document.snapshot().unwrap();
    let text = opened.model().order()[0];
    assert_eq!(shown(&opened, text).scale, 40_000);
    let words = EditTarget::Object(text).text(opened.model()).unwrap().len();
    let middle = words / 2;
    let edited = document
        .edit(opened.version(), |tx| {
            // One word stays in each of the two paragraphs.
            let target = EditTarget::Object(text);
            tx.replace_utf8(target, &[(3..middle, ""), (middle + 4..words, "")])
        })
        .unwrap();
    let found = shown(&edited, text);
    assert!(found.scale == 100_000 && !found.overflows && found.size == 2000);
    let saved = session.encode(&edited, SaveTarget::NewFile).unwrap();
    let mut other = Session::default();
    let id = other.open_bytes(&saved).unwrap();
    let state = other.document(id).unwrap().snapshot().unwrap();
    assert_eq!(shown(&state, state.model().order()[0]).size, 2000);
}
