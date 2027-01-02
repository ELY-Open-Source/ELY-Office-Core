//! Lifting and setting the protection of sections and tables in ODT files.
use std::io::{Cursor, Read, Write};

use eoc::model::{Capability, Cell, DiagnosticKind, ModelError, Object, Snapshot};
use eoc::{FileFormat, SaveTarget, Session};
use eoc_io::Conformance;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const MIME: &str = "application/vnd.oasis.opendocument.text";

fn odt(body: &str) -> Vec<u8> {
    let manifest = "urn:oasis:names:tc:opendocument:xmlns:manifest:1.0";
    let parts = [
        ("mimetype", MIME.to_owned()),
        (
            "META-INF/manifest.xml",
            format!(
                r#"<manifest:manifest xmlns:manifest="{manifest}" manifest:version="1.4"><manifest:file-entry manifest:full-path="/" manifest:version="1.4" manifest:media-type="{MIME}"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#
            ),
        ),
        (
            "content.xml",
            format!(
                r#"<office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" office:version="1.4"><office:body><office:text>{body}</office:text></office:body></office:document-content>"#
            ),
        ),
    ];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in parts {
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        zip.start_file(name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn open(bytes: &[u8]) -> (Session<'_>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn content(bytes: &[u8]) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut part = archive.by_name("content.xml").unwrap();
    part.read_to_string(&mut text).unwrap();
    text
}

/// Lifts or sets the protection at this block, and edits the paragraph there if it gets a text.
fn change(
    session: &Session<'_>,
    of: &Snapshot,
    at: usize,
    protect: bool,
    text: Option<&str>,
) -> Result<Snapshot, ModelError> {
    let document = session.document(of.version().document).unwrap();
    let now = document.snapshot()?;
    let object = now.model().order()[at];
    document.edit(now.version(), |tx| {
        tx.protect_part(object, protect)?;
        match text {
            Some(text) => tx.replace(object, Object::Paragraph(text.into())),
            None => Ok(()),
        }
    })
}

fn save(session: &Session<'_>, snapshot: &Snapshot) -> Vec<u8> {
    session.encode(snapshot, SaveTarget::NewFile).unwrap()
}

/// Whether each block of the body is closed by a protection.
fn closed(snapshot: &Snapshot) -> Vec<bool> {
    let model = snapshot.model();
    let state = |&id| model.capability(id).unwrap() == Capability::ReadOnly;
    model.order().iter().map(state).collect()
}

fn converts(session: &Session<'_>, snapshot: &Snapshot) -> bool {
    let target = FileFormat::Docx(Conformance::Transitional);
    match session.plan_conversion(snapshot, target) {
        Ok(plan) => plan.encode_confirmed().is_ok(),
        Err(_) => false,
    }
}

fn section(name: &str, protected: bool, blocks: &str) -> String {
    format!(
        r#"<text:section text:name="{name}" text:protected="{protected}">{blocks}</text:section>"#
    )
}

#[test]
fn a_section_opens_for_edits_saving_and_conversion_and_undo_closes_it() {
    let body = [
        "<text:p>free</text:p>",
        &section("A", true, "<text:p>one</text:p><text:p>two</text:p>"),
        &section("B", true, "<text:p>three</text:p>"),
    ]
    .concat();
    let source = odt(&body);
    let (session, start) = open(&source);
    assert_eq!(closed(&start), [false, true, true, true]);
    assert!(!converts(&session, &start));
    let open_a = change(&session, &start, 2, false, Some("new")).unwrap();
    assert_eq!(closed(&open_a), [false, false, false, true]);
    // The other section still stops a conversion.
    assert!(!converts(&session, &open_a));
    let saved = save(&session, &open_a);
    let xml = content(&saved);
    assert!(xml.contains("<text:p>new</text:p>"), "{xml}");
    assert_eq!(xml.matches(r#"text:protected="true""#).count(), 1, "{xml}");
    assert_eq!(closed(&open(&saved).1), [false, false, false, true]);
    let all = change(&session, &start, 3, false, None).unwrap();
    assert!(converts(&session, &all));
    let document = session.document(start.version().document).unwrap();
    document.undo(all.version()).unwrap();
    let back = document
        .undo(document.snapshot().unwrap().version())
        .unwrap();
    assert_eq!(closed(&back), closed(&start));
    assert_eq!(content(&save(&session, &back)), content(&source));
}

#[test]
fn a_protected_table_and_protected_cells_open_and_close_as_one() {
    let cell = |flag: &str, text: &str| {
        format!("<table:table-cell{flag}><text:p>{text}</text:p></table:table-cell>")
    };
    let on = r#" table:protected="true""#;
    for (table, second) in [(on, ""), ("", on)] {
        let body = format!(
            r#"<text:p>free</text:p><table:table table:name="T"{table}><table:table-column table:number-columns-repeated="2"/><table:table-row>{}{}</table:table-row></table:table>"#,
            cell("", "a"),
            cell(second, "b")
        );
        let source = odt(&body);
        let (session, start) = open(&source);
        assert_eq!(closed(&start), [false, true]);
        let lifted = change(&session, &start, 1, false, None).unwrap();
        assert_eq!(closed(&lifted), [false, false]);
        assert!(converts(&session, &lifted));
        // The table is open for edits, not only for a conversion.
        let id = lifted.model().order()[1];
        let Object::Table(table) = lifted.model().object(id).unwrap() else {
            panic!("no table");
        };
        let mut table = table.clone();
        let text = Cell {
            text: "new".into(),
            ..Cell::default()
        };
        table.set(0, 0, text).unwrap();
        let document = session.document(start.version().document).unwrap();
        let edited = document.edit(lifted.version(), |tx| tx.replace(id, Object::Table(table)));
        let saved = save(&session, &edited.unwrap());
        assert!(content(&saved).contains("<text:p>new</text:p>"));
        assert!(!content(&saved).contains("protected"));
        let (session, free) = open(&saved);
        assert_eq!(closed(&free), [false, false]);
        let shut = change(&session, &free, 1, true, None).unwrap();
        assert_eq!(closed(&shut), [false, true]);
        let saved = save(&session, &shut);
        // The table and each of its cells, because some programs know only the cells.
        assert_eq!(content(&saved).matches(on).count(), 3);
        let (session, again) = open(&saved);
        assert_eq!(closed(&again), [false, true]);
        assert!(!converts(&session, &again));
    }
}

#[test]
fn a_section_is_closed_after_an_edit_and_the_edit_is_saved() {
    let body = [
        "<text:p>free</text:p>".to_owned(),
        section("A", false, "<text:p>one</text:p>"),
    ]
    .concat();
    let source = odt(&body);
    let (session, start) = open(&source);
    let document = session.document(start.version().document).unwrap();
    let ids = [0, 1].map(|at| start.model().order()[at]);
    let edited = document.edit(start.version(), |tx| {
        tx.replace(ids[1], Object::Paragraph("new".into()))?;
        tx.protect_part(ids[1], true)
    });
    let edited = edited.unwrap();
    assert_eq!(closed(&edited), [false, true]);
    let saved = save(&session, &edited);
    let (_, again) = open(&saved);
    assert_eq!(closed(&again), [false, true]);
    assert!(content(&saved).contains("<text:p>new</text:p>"));
    // A paragraph outside of every section has nothing to protect.
    let refused = change(&session, &start, 0, true, None).err();
    assert_eq!(refused, Some(ModelError::InvalidLocation));
}

#[test]
fn a_protection_with_a_key_stays() {
    let body = r#"<text:section text:name="A" text:protected="true" text:protection-key="AAAA"><text:p>one</text:p></text:section>"#;
    let source = odt(body);
    let (session, start) = open(&source);
    let refused = change(&session, &start, 0, false, None).err();
    assert!(matches!(
        refused,
        Some(ModelError::Restricted {
            object: Some(id),
            reason: DiagnosticKind::ProtectedRegion,
            ..
        }) if id == start.model().order()[0]
    ));
}

#[test]
fn a_protected_table_inside_another_one_opens_alone() {
    let inner = r#"<table:table table:name="In" table:protected="true"><table:table-column/><table:table-row><table:table-cell><text:p>inner</text:p></table:table-cell></table:table-row></table:table>"#;
    let body = format!(
        r#"<table:table table:name="Out"><table:table-column/><table:table-row><table:table-cell><text:p>outer</text:p>{inner}<text:p/></table:table-cell></table:table-row></table:table><text:p>after</text:p>"#
    );
    let source = odt(&body);
    let (session, start) = open(&source);
    assert!(!converts(&session, &start));
    let nested = |snapshot: &Snapshot| {
        let model = snapshot.model();
        let tables = model.walk().filter(|&id| {
            matches!(model.object(id), Ok(Object::Table(_))) && model.cell_of(id).is_some()
        });
        tables.collect::<Vec<_>>()
    };
    let ids = nested(&start);
    assert_eq!(ids.len(), 1);
    let document = session.document(start.version().document).unwrap();
    let edit = document.edit(start.version(), |tx| tx.protect_part(ids[0], false));
    let lifted = edit.unwrap();
    assert!(converts(&session, &lifted));
    assert!(!content(&save(&session, &lifted)).contains("protected"));
}
