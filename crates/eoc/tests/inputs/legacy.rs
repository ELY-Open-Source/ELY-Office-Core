use super::*;
use eoc::{ImportFormat, Progress, probe, probe_file};
use eoc_model::{Alignment, Format, ParagraphFormat};

fn paragraphs(snapshot: &Snapshot) -> Vec<&str> {
    let model = snapshot.model();
    model
        .order()
        .iter()
        .map(|&id| {
            let Object::Paragraph(text) = model.object(id).unwrap() else {
                panic!("{id:?}")
            };
            text.as_str()
        })
        .collect()
}

fn encodings(value: &str) -> Vec<Vec<u8>> {
    let mut inputs = vec![
        value.as_bytes().to_vec(),
        format!("\u{feff}{value}").into_bytes(),
    ];
    for encode in [u16::to_le_bytes as fn(u16) -> [u8; 2], u16::to_be_bytes] {
        inputs.push(
            std::iter::once(0xfeff)
                .chain(value.encode_utf16())
                .flat_map(encode)
                .collect(),
        );
    }
    inputs
}

#[test]
fn text_input_recognizes_the_byte_order_and_preserves_lines_and_whitespace() -> Result<()> {
    let content = format!("\r\n{ORIGINAL} \t🙂\rA\n B  \u{2029}\n");
    let first = format!("{ORIGINAL} \t🙂");
    for bytes in encodings(&content) {
        with_file(&bytes, |file| {
            let known = probe_file(file, Some(".tXt"))?;
            assert_eq!(known.input, Input::Import(ImportFormat::Txt));
            assert_eq!(known.content_type, "text/plain");
            assert!(!known.extension_conflict);
            assert!(probe(&bytes, Some(".docx"))?.extension_conflict);
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            assert!(session.source(id)?.is_none());
            let before = session.document(id)?.snapshot()?;
            let values = ["", &first, "A", " B  ", "", ""];
            assert_eq!(paragraphs(&before), values);
            assert_eq!(
                session.encode(&before, SaveTarget::Original),
                Err(Error::NeedsNewFile)
            );
            assert_eq!(
                session.prepare_save(&before, SaveTarget::Original).err(),
                Some(Error::NeedsNewFile)
            );
            let default = session.encode(&before, SaveTarget::NewFile)?;
            assert_eq!(
                probe(&default, None)?.input,
                Input::Document(Doc.default_format())
            );
            for format in [
                Docx(Strict),
                Docx(Transitional),
                Odt(OdfVersion::V1_2),
                Odt(OdfVersion::V1_3),
                Odt(OdfVersion::V1_4),
                Odt(OdfVersion::V1_4Extended),
            ] {
                let plan = session.plan_conversion(&before, format)?;
                assert!(!plan.requires_confirmation());
                let (package, reopened) = Package::open(&plan.encode()?)?;
                assert_eq!(package.input(), Input::Document(format));
                assert_eq!(paragraphs(&reopened.snapshot()?), values);
            }
            let (package, _) = Package::open_file(file)?;
            package.check_source(file)?;
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn imported_text_appends_without_replacing_an_edited_first_block_or_its_history() -> Result<()> {
    for bytes in encodings(&format!("{ORIGINAL}\r\nB\nC")) {
        let mut session = Session::default();
        let id = session.open_first_bytes(&bytes, 1)?;
        assert_eq!(
            session.load_progress(id)?.body,
            Progress {
                loaded: 1,
                total: 3
            }
        );
        let doc = session.document(id)?;
        let before = doc.snapshot()?;
        let p = before.model().order()[0];
        let batch = session.prepare_load(id, 1)?.unwrap();
        let stale = session.prepare_load(id, 1)?.unwrap();
        let first = doc.edit(before.version(), |tx| {
            tx.replace(p, Object::Paragraph(REVISED.into()))
        })?;
        assert_eq!(
            session.encode(&first, SaveTarget::NewFile),
            Err(Error::Incomplete)
        );
        session.publish_load(id, batch)?;
        assert_eq!(session.publish_load(id, stale), Err(Error::StaleLoad));
        let last = session.prepare_load(id, 5)?.unwrap();
        session.publish_load(id, last)?;
        assert!(session.prepare_load(id, 1)?.is_none());
        let doc = session.document(id)?;
        let complete = doc.snapshot()?;
        assert_eq!(paragraphs(&complete), [REVISED, "B", "C"]);
        assert_eq!(complete.model().order()[0], p);
        let undone = doc.undo(complete.version())?;
        assert_eq!(paragraphs(&undone), [ORIGINAL, "B", "C"]);
        let redone = doc.redo(undone.version())?;
        assert_eq!(paragraphs(&redone), [REVISED, "B", "C"]);
        let encoded = session.encode(&redone, SaveTarget::NewFile)?;
        assert_eq!(
            paragraphs(&Package::open(&encoded)?.1.snapshot()?),
            paragraphs(&redone)
        );
    }
    Ok(())
}

#[test]
fn malformed_text_and_other_containers_do_not_become_empty_documents() {
    for bytes in [
        &b"A\0B"[..],
        b"\xef\xbb\xbf\xc0\x80",
        b"\xff\xfeA",
        b"\xfe\xff\xd8\x00",
        b"\xff\xfe\x00\xdc",
        b"\xff\xfe\x00\x00",
        b"\x00\x00\xfe\xff",
        b"PK\x03\x04",
        b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",
        b"%PDF-1.7",
        br"{\rtf1\ansi",
        br"{\rtf2 A}",
        b"<\x01>",
    ] {
        assert!(probe(bytes, Some("txt")).is_err(), "{bytes:?}");
        assert!(Package::open(bytes).is_err(), "{bytes:?}");
        assert!(Package::open_first_bytes(bytes, 1).is_err(), "{bytes:?}");
    }
}

#[test]
fn imported_text_edits_reach_both_native_property_encoders() -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(b"abc")?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let p = base.model().order()[0];
    let paragraph = ParagraphFormat {
        heading_level: std::num::NonZeroU32::new(2),
        alignment: Some(Alignment::Center),
    };
    let edit = doc.edit(base.version(), |tx| {
        tx.set_paragraph_format(p, paragraph)?;
        tx.set_text_format(
            p,
            1..2,
            Format {
                bold: Some(true),
                color_rgb: Some([11, 22, 33]),
                ..Format::default()
            },
        )
    })?;
    for target in [Docx(Strict), Docx(Transitional), Odt(OdfVersion::V1_4)] {
        let bytes = session.plan_conversion(&edit, target)?.encode()?;
        let (package, doc) = Package::open(&bytes)?;
        let after = doc.snapshot()?;
        assert_eq!(paragraphs(&after), ["abc"]);
        assert_eq!(
            after.model().paragraph_format(after.model().order()[0])?,
            paragraph
        );
        let (path, color, marker) = match target {
            Docx(_) => ("word/document.xml", "0B1621", "w:b"),
            _ => ("content.xml", "#0B1621", "bold"),
        };
        let xml = std::str::from_utf8(package.part(path)?).unwrap();
        assert!(xml.to_ascii_uppercase().contains(color), "{xml}");
        assert!(xml.contains(marker), "{xml}");
    }
    Ok(())
}
