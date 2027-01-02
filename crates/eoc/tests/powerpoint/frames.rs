//! Shapes of a slide without a frame of their own, compared with PowerPoint.
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use eoc::export::show::{Options, Output};
use eoc::model::{Drawing, Impact, Location, Model, Object, ObjectId, Shape, Snapshot};
use eoc::text::Fonts;
use eoc::{Conformance, FileFormat, OdfVersion, SaveTarget, Session};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const ANSWERS: &str = include_str!("placeholder_frames.tsv");
const DECK: &[u8] = include_bytes!("../missing/deck.pptx");
const SLIDE: &str = "ppt/slides/slide2.xml";
const LINKS: &str = "ppt/slides/_rels/slide2.xml.rels";
const MASTER: &str = "ppt/slideMasters/slideMaster1.xml";
const TEXT: &str = "Framed where";

type Parts = BTreeMap<String, Vec<u8>>;

fn unpack(bytes: &[u8]) -> Parts {
    let mut source = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..source.len())
        .map(|index| {
            let mut file = source.by_index(index).unwrap();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            (file.name().unwrap().into_owned(), data)
        })
        .collect()
}

fn pack(parts: &Parts) -> Vec<u8> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in parts {
        out.start_file(name.as_str(), SimpleFileOptions::default())
            .unwrap();
        out.write_all(data).unwrap();
    }
    out.finish().unwrap().into_inner()
}

fn change(parts: &mut Parts, name: &str, edit: impl FnOnce(String) -> String) {
    let text = String::from_utf8(parts.remove(name).unwrap()).unwrap();
    parts.insert(name.into(), edit(text).into_bytes());
}

fn between(text: &str, start: &str, end: &str) -> std::ops::Range<usize> {
    let from = text.find(start).unwrap();
    from..from + text[from..].find(end).unwrap() + end.len()
}

/// The deck of one row, built like bench/office/placeholder_frames.py builds it for PowerPoint.
fn deck(row: &[&str]) -> Parts {
    let mut parts = unpack(DECK);
    let own = |field: &str, default: &str| match field {
        "-" => default.to_owned(),
        value => value.to_owned(),
    };
    change(&mut parts, LINKS, |text| {
        text.replace("slideLayout6.xml", &format!("slideLayout{}.xml", row[1]))
    });
    change(&mut parts, SLIDE, |mut text| {
        text.replace_range(between(&text, "<p:graphicFrame>", "</p:graphicFrame>"), "");
        text.replace(r#"<p:ph type="title"/>"#, &own(row[2], ""))
            .replace("<a:bodyPr/>", &own(row[4], "<a:bodyPr/>"))
            .replace(
                "<p:spPr/>",
                &format!("<p:spPr>{}</p:spPr>", own(row[5], "")),
            )
            .replace("Title two", TEXT)
    });
    if let Some((what, kind)) = row[3].split_once(':') {
        change(&mut parts, MASTER, |mut text| {
            let mark = text.find(&format!(r#"<p:ph type="{kind}""#)).unwrap();
            let start = text[..mark].rfind("<p:sp>").unwrap();
            let end = mark + text[mark..].find("</p:sp>").unwrap() + "</p:sp>".len();
            let frame = between(&text[start..end], "<a:xfrm>", "</a:xfrm>");
            match what {
                "remove" => text.replace_range(start..end, ""),
                _ => text.replace_range(start + frame.start..start + frame.end, ""),
            }
            text
        });
    }
    parts
}

fn open(bytes: &[u8], case: &str) -> (Session<'static>, Snapshot) {
    let mut session = Session::default();
    let id = session
        .open_bytes(bytes)
        .unwrap_or_else(|error| panic!("{case}: {error:?}"));
    let state = session.document(id).unwrap().snapshot().unwrap();
    (session, state)
}

fn shape(model: &Model) -> ObjectId {
    let mut found = model.order().iter().copied().filter(|&id| {
        matches!(model.object(id), Ok(Object::Drawing(d))
            if matches!(&d.shape, Shape::TextBox(text) if text.starts_with(TEXT)))
    });
    found.next().unwrap()
}

fn frame(model: &Model, id: ObjectId) -> [f64; 4] {
    let Ok(Object::Drawing(d)) = model.object(id) else {
        panic!("a text box");
    };
    let points = |emu: f64| (emu / 12.7).round() / 1000.0;
    [
        points(d.left_emu as f64),
        points(d.top_emu as f64),
        points(d.width_emu as f64),
        points(d.height_emu as f64),
    ]
}

/// The places in the report where the slide keeps something that it does not show.
fn off_slide(model: &Model, slide: usize) -> usize {
    let page = model.slides()[slide];
    model
        .diagnostics()
        .filter(|issue| issue.impact == Impact::NotOnSlide && issue.source_slide == Some(page))
        .filter(
            |issue| matches!(&issue.location, Location::Source { part, .. } if part.starts_with("ppt/slides/")),
        )
        .count()
}

#[test]
fn a_shape_without_a_frame_lies_where_powerpoint_has_it() {
    let mut wrong = Vec::new();
    for line in ANSWERS.lines().filter(|line| !line.starts_with('#')) {
        let row: Vec<_> = line.split('\t').collect();
        let case = row[0];
        let parts = deck(&row);
        let (session, state) = open(&pack(&parts), case);
        let model = state.model();
        let id = shape(model);
        let place = row[6..10].iter().map(|v| v.parse::<f64>().unwrap());
        let near = frame(model, id)
            .iter()
            .zip(place)
            .all(|(own, office)| (own - office).abs() < 0.01);
        let shown = model.slide_object_visible(id).unwrap();
        let drawn = row[10] == "drawn";
        if !near || shown != drawn || off_slide(model, 1) != usize::from(!drawn) {
            wrong.push(format!(
                "{case}: {:?} shown={shown} named={}",
                frame(model, id),
                off_slide(model, 1)
            ));
        }
        let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
        assert!(unpack(&saved) == parts, "{case}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The row of a case, and its deck.
fn case(name: &str) -> Vec<u8> {
    let line = ANSWERS
        .lines()
        .find(|line| line.split('\t').next() == Some(name))
        .unwrap();
    pack(&deck(&line.split('\t').collect::<Vec<_>>()))
}

#[test]
fn a_shape_without_a_frame_is_printed_by_nobody_and_stays_without_one() {
    for name in ["title-not-in-layout", "body-filled", "text-box"] {
        let (session, start) = open(&case(name), name);
        let mut fonts = Fonts::default();
        let data = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
        fonts.add_embedded(data.as_slice().into()).unwrap();
        let pages = start.model().slides();
        let output = Output::new(&start, pages, &mut fonts, &Options::default()).unwrap();
        let page = Some(pages[1]);
        let unfinished = output
            .unfinished()
            .filter(|issue| issue.source_slide == page);
        assert_eq!(unfinished.count(), 0, "{name}");

        // New words leave it where it is. A new place shows it.
        let document = session.document(start.version().document).unwrap();
        let id = shape(start.model());
        let edit = |before: &Snapshot, place: Option<i64>| {
            let Ok(Object::Drawing(drawing)) = before.model().object(id) else {
                panic!("a text box");
            };
            let mut next = drawing.clone();
            match place {
                Some(side) => {
                    next.left_emu = side;
                    next.width_emu = 3_000_000;
                    next.height_emu = 1_000_000;
                }
                None => next.shape = Shape::TextBox(format!("{TEXT} now")),
            }
            document
                .edit(before.version(), |tx| tx.replace(id, Object::Drawing(next)))
                .unwrap()
        };
        let worded = edit(&start, None);
        let saved = session.encode(&worded, SaveTarget::NewFile).unwrap();
        let slide = String::from_utf8(unpack(&saved).remove(SLIDE).unwrap()).unwrap();
        // The group of all shapes has a frame, the shape has none.
        let own = &slide[between(&slide, "<p:sp>", "</p:sp>")];
        assert!(own.contains(&format!("{TEXT} now")), "{name}");
        assert!(!own.contains("xfrm"), "{name}");
        let (_, again) = open(&saved, name);
        assert!(
            !again
                .model()
                .slide_object_visible(shape(again.model()))
                .unwrap()
        );

        let placed = edit(&worded, Some(1_000_000));
        assert!(placed.model().slide_object_visible(id).unwrap(), "{name}");
        let saved = session.encode(&placed, SaveTarget::NewFile).unwrap();
        let (_, again) = open(&saved, name);
        let model = again.model();
        assert!(model.slide_object_visible(shape(model)).unwrap(), "{name}");
        assert_eq!(frame(model, shape(model))[2], 236.22, "{name}");
        assert_eq!(off_slide(model, 1), 0, "{name}");
    }
}

/// OpenDocument has no shape without a place, so it is hidden there.
#[test]
fn a_shape_without_a_frame_is_hidden_in_open_document() {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let start = document.snapshot().unwrap();
    let page = start.model().slides()[0];
    let state = document
        .edit(start.version(), |tx| {
            let drawing = Drawing {
                left_emu: 360_000,
                top_emu: 360_000,
                width_emu: 1_440_000,
                height_emu: 720_000,
                shape: Shape::TextBox(TEXT.into()),
            };
            tx.insert_on_slide(page, drawing).map(drop)
        })
        .unwrap();
    let mut parts = unpack(&session.encode(&state, SaveTarget::NewFile).unwrap());
    change(&mut parts, "ppt/slides/slide1.xml", |mut text| {
        let own = between(&text, "<p:sp ", "</p:sp>");
        let frame = between(&text[own.clone()], "<a:xfrm>", "</a:xfrm>");
        text.replace_range(own.start + frame.start..own.start + frame.end, "");
        text
    });
    let (session, state) = open(&pack(&parts), "created");
    assert!(
        !state
            .model()
            .slide_object_visible(shape(state.model()))
            .unwrap()
    );
    let plan = session
        .plan_conversion(&state, FileFormat::Odp(OdfVersion::V1_3))
        .unwrap();
    // The shape is named as kept but not shown, so the conversion asks first.
    assert!(plan.requires_confirmation());
    let (_, again) = open(&plan.encode_confirmed().unwrap(), "converted");
    let model = again.model();
    assert!(!model.slide_object_visible(shape(model)).unwrap());

    // The other class of the same format can say it, so the shape stays without a frame.
    let strict = session
        .plan_conversion(&state, FileFormat::Pptx(Conformance::Strict))
        .unwrap();
    let (_, again) = open(&strict.encode_confirmed().unwrap(), "strict");
    let model = again.model();
    assert!(!model.slide_object_visible(shape(model)).unwrap());
    assert_eq!(off_slide(model, 0), 1);
}
