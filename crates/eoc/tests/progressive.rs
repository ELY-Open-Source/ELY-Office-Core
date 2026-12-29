use std::io::{Cursor, Read, Write};

use eoc::Conformance::{Strict, Transitional};
use eoc::FileFormat::{self, Docx, Odp, Odt, Pptx};
use eoc::OdfVersion::{V1_2, V1_3, V1_4};
use eoc::{CheckProgress, DocumentApp, Input, Progress, SaveTarget, Session};
use eoc_io::{Error, Result};
use eoc_model::{DocumentId, Drawing, Object, Shape, Snapshot};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const ORIGINAL: &str = "初版往返校验文本";
const REVISED: &str = "修订后往返校验文本";

fn textbox(top_emu: i64, text: &str) -> Object {
    Object::Drawing(Drawing {
        left_emu: 360_000,
        top_emu,
        width_emu: 3_600_000,
        height_emu: 360_000,
        shape: Shape::TextBox(text.into()),
    })
}

fn element<'a>(xml: &'a str, tag: &str, attr: Option<(&str, &str)>) -> Result<&'a str> {
    let tree = roxmltree::Document::parse(xml).map_err(|_| Error::InvalidXml)?;
    let node = tree
        .descendants()
        .find(|n| {
            n.tag_name().name() == tag
                && attr.is_none_or(|(key, value)| n.attribute(key) == Some(value))
        })
        .ok_or(Error::InvalidXml)?;
    Ok(&xml[node.range()])
}

fn three_slides(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut source = ZipArchive::new(Cursor::new(bytes))?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for i in 0..source.len() {
        let mut part = source.by_index(i)?;
        let path = part.name()?.into_owned();
        let mut xml = String::new();
        part.read_to_string(&mut xml)?;
        match path.as_str() {
            "ppt/presentation.xml" => {
                let first = element(&xml, "sldId", None)?;
                let blank = first.replace("256", "257").replace("rId2", "rId5");
                let last = first.replace("256", "258").replace("rId2", "rId4");
                xml = xml.replace(first, &format!("{first}{blank}{last}"));
            }
            "ppt/_rels/presentation.xml.rels" | "[Content_Types].xml" => {
                let first = if path == "[Content_Types].xml" {
                    element(
                        &xml,
                        "Override",
                        Some(("PartName", "/ppt/slides/slide1.xml")),
                    )?
                } else {
                    element(&xml, "Relationship", Some(("Id", "rId2")))?
                };
                let second = first
                    .replace("slide1.xml", "slide2.xml")
                    .replace("rId2", "rId4");
                let third = first
                    .replace("slide1.xml", "slide3.xml")
                    .replace("rId2", "rId5");
                xml = xml.replace(first, &format!("{first}{second}{third}"));
            }
            "ppt/slides/_rels/slide1.xml.rels" => {
                for name in ["slide2.xml", "slide3.xml"] {
                    zip.start_file(path.replace("slide1.xml", name), options)?;
                    zip.write_all(xml.as_bytes())?;
                }
            }
            "ppt/slides/slide1.xml" | "content.xml" => {
                let odp = path == "content.xml";
                let page = if odp {
                    element(&xml, "page", None)?
                } else {
                    &xml
                };
                let first = element(&xml, if odp { "frame" } else { "sp" }, None)?;
                let second = first
                    .replace("TextBox 1", "2")
                    .replace(r#"id="2""#, r#"id="3""#)
                    .replace(r#" y="360000""#, r#" y="1080000""#)
                    .replace(r#"svg:y="1.000000cm""#, r#"svg:y="3.000000cm""#);
                let blank = page.replace(first, "").replace("Slide 1", "2");
                let front = page.replace(first, &format!("{first}{second}"));
                let last = front.replace("Slide 1", "3").replacen(ORIGINAL, REVISED, 1);
                if odp {
                    xml = xml.replace(page, &format!("{front}{blank}{last}"));
                } else {
                    zip.start_file("ppt/slides/slide2.xml", options)?;
                    zip.write_all(last.as_bytes())?;
                    zip.start_file("ppt/slides/slide3.xml", options)?;
                    zip.write_all(blank.as_bytes())?;
                    xml = front;
                }
            }
            _ => {}
        }
        zip.start_file(path, options)?;
        zip.write_all(xml.as_bytes())?;
    }
    Ok(zip.finish()?.into_inner())
}

fn check_objects(snapshot: &Snapshot, expected: &[Object]) -> Result<()> {
    let model = snapshot.model();
    assert_eq!(model.order().len(), expected.len());
    for (&id, object) in model.order().iter().zip(expected) {
        assert_eq!(model.object(id)?, object);
    }
    Ok(())
}

fn check_stage(
    session: &Session,
    id: DocumentId,
    format: FileFormat,
    loaded: usize,
    expected: &[Object],
) -> Result<Snapshot> {
    assert_eq!(session.input(id)?, Input::Document(format));
    let progress = session.load_progress(id)?;
    let body = Progress { loaded, total: 3 };
    assert_eq!(progress.body, body);
    let pending = if loaded < 3 {
        CheckProgress::Loading(body)
    } else {
        CheckProgress::Pending
    };
    assert_eq!(progress.search, pending);
    assert_eq!(progress.formulas, CheckProgress::NotApplicable);
    if format.app() == DocumentApp::Show {
        assert_eq!(progress.page_count, CheckProgress::Complete);
    } else {
        assert_eq!(progress.page_count, pending);
    }
    if matches!(format, Pptx(_)) {
        for (index, number) in [1, 3, 2].into_iter().enumerate() {
            let path = format!("ppt/slides/slide{number}.xml");
            let slide = session
                .parts(id)?
                .find(|part| part.name == path)
                .ok_or(Error::InvalidPackage)?;
            assert_eq!(slide.loaded, index < loaded);
        }
    }
    let snapshot = session.document(id)?.snapshot()?;
    check_objects(&snapshot, expected)?;
    Ok(snapshot)
}

fn round_trip(
    format: FileFormat,
    bytes: &[u8],
    original: &[Object],
    replacement: Object,
    ends: [usize; 3],
) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_first_bytes(bytes, 1)?;
    let first = check_stage(&session, id, format, 1, &original[..ends[0]])?;
    let entries = ZipArchive::new(Cursor::new(bytes))?.len();
    assert_eq!(session.load_progress(id)?.parts.total, entries);
    let front = first.model().order()[0];
    let mut expected = original.to_vec();
    expected[0] = replacement.clone();
    let early = session
        .document(id)?
        .edit(first.version(), |tx| tx.replace(front, replacement))?;
    let mut current = early.clone();
    for loaded in 2..=3 {
        assert_eq!(
            session.encode(&current, SaveTarget::NewFile),
            Err(Error::Incomplete)
        );
        let batch = session.prepare_load(id, 1)?.ok_or(Error::Incomplete)?;
        assert_eq!(session.load_progress(id)?.body.loaded, loaded - 1);
        session.publish_load(id, batch)?;
        let next = check_stage(&session, id, format, loaded, &expected[..ends[loaded - 1]])?;
        assert!(next.model().order().starts_with(current.model().order()));
        assert!(next.version().external > current.version().external);
        assert_eq!(next.version().revision, early.version().revision);
        assert_eq!(next.content_id(), early.content_id());
        current = next;
    }
    assert!(session.prepare_load(id, 1)?.is_none());
    check_objects(&first, &original[..ends[0]])?;
    check_objects(&early, &expected[..ends[0]])?;
    assert_eq!(
        session.encode(&early, SaveTarget::NewFile),
        Err(Error::Incomplete)
    );
    let doc = session.document(id)?;
    assert!(doc.is_modified()?);
    let undone = doc.undo(current.version())?;
    assert!(!doc.is_modified()?);
    assert_eq!(undone.model().order(), current.model().order());
    check_objects(&undone, original)?;
    let redone = doc.redo(undone.version())?;
    assert!(doc.is_modified()?);
    check_objects(&redone, &expected)?;
    let saved = session.encode(&redone, SaveTarget::NewFile)?;
    let reopened = session.open_first_bytes(&saved, 1)?;
    for (index, end) in ends.into_iter().enumerate() {
        if index > 0 {
            let batch = session
                .prepare_load(reopened, 1)?
                .ok_or(Error::Incomplete)?;
            session.publish_load(reopened, batch)?;
        }
        check_stage(&session, reopened, format, index + 1, &expected[..end])?;
        assert!(!session.document(reopened)?.is_modified()?);
    }
    Ok(())
}

#[test]
fn paragraphs_include_empty_units_without_claiming_layout() -> Result<()> {
    for format in [
        Docx(Strict),
        Docx(Transitional),
        Odt(V1_2),
        Odt(V1_3),
        Odt(V1_4),
    ] {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let paragraphs = [ORIGINAL, "", REVISED].map(|s| Object::Paragraph(s.into()));
        let source = doc.edit(initial.version(), |tx| {
            tx.replace(initial.model().order()[0], paragraphs[0].clone())?;
            tx.insert(paragraphs[1].clone())?;
            tx.insert(paragraphs[2].clone())?;
            Ok(())
        })?;
        let bytes = session.encode(&source, SaveTarget::NewFile)?;
        round_trip(
            format,
            &bytes,
            &paragraphs,
            Object::Paragraph(REVISED.into()),
            [1, 2, 3],
        )?;
    }
    Ok(())
}

#[test]
fn slides_follow_page_order_including_an_empty_middle_page() -> Result<()> {
    for format in [
        Pptx(Strict),
        Pptx(Transitional),
        Odp(V1_2),
        Odp(V1_3),
        Odp(V1_4),
    ] {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let boxes = [
            textbox(360_000, ORIGINAL),
            textbox(1_080_000, ORIGINAL),
            textbox(360_000, REVISED),
            textbox(1_080_000, ORIGINAL),
        ];
        let source = doc.edit(doc.snapshot()?.version(), |tx| {
            tx.insert(boxes[0].clone())?;
            Ok(())
        })?;
        let bytes = three_slides(&session.encode(&source, SaveTarget::NewFile)?)?;
        round_trip(format, &bytes, &boxes, textbox(360_000, REVISED), [2, 2, 4])?;
    }
    Ok(())
}
