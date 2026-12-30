use super::*;
use eoc::model::{Capability, DiagnosticKind, ExternalId};
use eoc::{ExternalKind, SavePlan};

const CONTENT: &str = "content.xml";
const TABLE_SOURCE: &str = r#"<table:table-source xlink:type="simple" xlink:href="../1.ods" table:table-name="Sheet1" table:refresh-delay="PT1M"/>"#;
const SECTION_SOURCE: &str =
    r#"<text:section-source xlink:type="simple" xlink:href="../1.odt#A"/>"#;

fn linked_formats() -> impl Iterator<Item = FileFormat> {
    formats().filter(|f| matches!(f, Ods(_) | Odt(_)))
}

fn linked_document(format: FileFormat, protected: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let blank = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
    let content = part(&blank, CONTENT)?;
    let (head, rest) = content
        .split_once("<office:body>")
        .ok_or(Error::InvalidXml)?;
    let (_, tail) = rest.split_once("</office:body>").ok_or(Error::InvalidXml)?;
    let body = match format {
        Ods(_) => format!(
            r#"<office:spreadsheet>
            <table:table table:name="Sheet1" table:protected="{protected}">{TABLE_SOURCE}
            <table:table-column/><table:table-row>
            <table:table-cell office:value-type="string" office:string-value=""><text:p/></table:table-cell>
            </table:table-row></table:table>
            <table:table table:name="{ORIGINAL}">{TABLE_SOURCE}
            <table:table-column/><table:table-row><table:table-cell/></table:table-row>
            </table:table></office:spreadsheet>"#
        ),
        Odt(_) => format!(
            r#"<office:text>
            <text:section text:name="A" text:protected="{protected}">{SECTION_SOURCE}<text:p/></text:section>
            <text:section text:name="B">{SECTION_SOURCE}</text:section>
            </office:text>"#
        ),
        _ => return Err(Error::InvalidPackage),
    };
    let xml = format!(
        r#"{head}<office:body xmlns:xlink="http://www.w3.org/1999/xlink">{body}</office:body>{tail}"#
    );
    with_parts(&blank, &[(CONTENT, xml.as_bytes())])
}

fn check_links(
    session: &Session<'_>,
    snapshot: &Snapshot,
    format: FileFormat,
    expected: [Option<&str>; 2],
) -> Result<[ExternalId; 2]> {
    let (kind, source) = match format {
        Ods(_) => (ExternalKind::Workbook, "../1.ods"),
        Odt(_) => (ExternalKind::Field, "../1.odt#A"),
        _ => return Err(Error::InvalidPackage),
    };
    let links = session.external_links(snapshot)?;
    assert_eq!(links.len(), 2);
    assert_ne!(links[0].id, links[1].id);
    for (link, value) in links.iter().zip(expected) {
        assert_eq!(link.kind, kind);
        assert_eq!(link.source, source);
        assert_eq!(link.part, CONTENT);
        assert_eq!(link.cache, value.map(str::as_bytes));
    }
    Ok([links[0].id, links[1].id])
}

fn check_reopened(bytes: &[u8], format: FileFormat, expected: [Option<&str>; 2]) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    assert_eq!(session.input(id)?, Input::Document(format));
    let doc = session.document(id)?;
    assert!(!doc.is_modified()?);
    let snapshot = doc.snapshot()?;
    check_links(&session, &snapshot, format, expected)?;
    let model = snapshot.model();
    let mut objects = model.order().iter();
    let source = match format {
        Ods(_) => {
            for value in expected {
                let &sheet = objects.next().ok_or(Error::InvalidPackage)?;
                let Object::Table(table) = model.object(sheet)? else {
                    return Err(Error::InvalidPackage);
                };
                assert_eq!(table.cell(0, 0).map(|cell| cell.text.as_str()), value);
            }
            TABLE_SOURCE
        }
        Odt(_) => {
            for value in expected.into_iter().flatten() {
                let &p = objects.next().ok_or(Error::InvalidPackage)?;
                assert_eq!(model.object(p)?, &Object::Paragraph(value.into()));
            }
            SECTION_SOURCE
        }
        _ => return Err(Error::InvalidPackage),
    };
    assert!(objects.next().is_none());
    assert_eq!(part(bytes, CONTENT)?.matches(source).count(), 2);
    Ok(())
}

#[test]
fn odf_links_distinguish_missing_and_empty_caches_through_refresh_undo_and_reopen() -> Result<()> {
    for format in linked_formats() {
        let bytes = linked_document(format, false)?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            assert_eq!(session.input(id)?, Input::Document(format));
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let original = [Some(""), None];
            let updated = [Some(REVISED), None];
            let filled = [Some(REVISED), Some("")];
            let keys = check_links(&session, &initial, format, original)?;
            let first = session.authorize_external(id, keys[0])?;
            let notice = first.notify_changed()?;
            assert_eq!((notice.id, notice.version), (keys[0], initial.version()));
            let same = first.update(initial.version(), b"")?;
            assert_eq!(same.version(), initial.version());
            assert!(!doc.is_modified()?);
            let one = first.update(initial.version(), REVISED.as_bytes())?;
            assert_eq!(one.changes().external, [keys[0]].into());
            assert_eq!(check_links(&session, &one, format, updated)?, keys);

            let second = session.authorize_external(id, keys[1])?;
            assert_eq!(second.notify_changed()?.version, one.version());
            assert_eq!(
                second.update(initial.version(), b"").err(),
                Some(Error::SourceChanged)
            );
            let both = second.update(one.version(), b"")?;
            assert_eq!(both.changes().external, [keys[1]].into());
            assert_eq!(both.version().external, one.version().external + 1);
            assert_eq!(check_links(&session, &both, format, filled)?, keys);
            assert_eq!(check_links(&session, &initial, format, original)?, keys);
            let undo = doc.undo(both.version())?;
            assert_eq!(check_links(&session, &undo, format, updated)?, keys);
            let restored = doc.undo(undo.version())?;
            assert_eq!(check_links(&session, &restored, format, original)?, keys);
            assert!(!doc.is_modified()?);
            assert_eq!(
                session.prepare_save(&restored, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let redo = doc.redo(restored.version())?;
            let current = doc.redo(redo.version())?;
            assert!(doc.is_modified()?);
            for (snapshot, expected) in
                [(&restored, original), (&redo, updated), (&current, filled)]
            {
                let target = if format.app() == Table && snapshot.version() != current.version() {
                    assert!(matches!(
                        session.encode(snapshot, SaveTarget::Original),
                        Err(Error::Model(ModelError::StaleRevision { .. }))
                    ));
                    SaveTarget::NewFile
                } else {
                    SaveTarget::Original
                };
                let saved = session.encode(snapshot, target)?;
                check_reopened(&saved, format, expected)?;
                for path in ["mimetype", "META-INF/manifest.xml"] {
                    assert_eq!(part(&saved, path)?, part(&bytes, path)?);
                }
            }
            assert_eq!(
                session.part(id, CONTENT)?,
                part(&bytes, CONTENT)?.as_bytes()
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn odf_links_reject_protected_and_malformed_updates_without_publishing() -> Result<()> {
    for format in linked_formats() {
        for protected in [false, true] {
            let bytes = linked_document(format, protected)?;
            let mut session = Session::default();
            let id = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let expected = [Some(""), None];
            let keys = check_links(&session, &initial, format, expected)?;
            let grant = session.authorize_external(id, keys[0])?;
            if protected {
                let error = Error::Model(ModelError::Restricted {
                    object: Some(initial.model().order()[0]),
                    level: Capability::ReadOnly,
                    reason: DiagnosticKind::ProtectedRegion,
                });
                assert_eq!(
                    grant.update(initial.version(), REVISED.as_bytes()).err(),
                    Some(error)
                );
                let saved = session.encode(&initial, SaveTarget::NewFile)?;
                assert_eq!(part(&saved, CONTENT)?, part(&bytes, CONTENT)?);
            } else {
                let malformed: &[u8] = match format {
                    Ods(_) => b"\"1",
                    Odt(_) => b"1\r2",
                    _ => return Err(Error::InvalidPackage),
                };
                for value in [malformed, b"\xff"] {
                    assert_eq!(
                        grant.update(initial.version(), value).err(),
                        Some(Error::Unrepresentable)
                    );
                }
                let saved = session.encode(&doc.snapshot()?, SaveTarget::NewFile)?;
                assert_eq!(part(&saved, CONTENT)?, part(&bytes, CONTENT)?);
            }
            let after = doc.snapshot()?;
            assert_eq!(after.version(), initial.version());
            assert_eq!(check_links(&session, &after, format, expected)?, keys);
            assert!(!doc.is_modified()?);
            assert_eq!(
                doc.undo(after.version()).err(),
                Some(ModelError::NothingToUndo)
            );
        }
    }
    Ok(())
}
