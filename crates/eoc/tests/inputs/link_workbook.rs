#[path = "link_workbook/functions.rs"]
mod functions;
use super::*;
use eoc::model::{CellAddress, CellValue};
use eoc::table::edit;
use eoc::{ExternalKind, SavePlan};

const SOURCE: &str = "https://example.invalid/1.xlsx#Sheet1";
const LINK_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml";
const MAIN: &str = "entry/body.xml";
const MAIN_RELS: &str = "entry/_rels/body.xml.rels";

fn cache(class: Conformance, text: &str) -> String {
    let ns = match class {
        Strict => "http://purl.oclc.org/ooxml/spreadsheetml/main",
        Transitional => "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
    };
    format!(
        r#"<sheetDataSet xmlns="{ns}"><sheetData sheetId="0"><row r="1"><cell r="A1" t="str"><v>{text}</v></cell></row></sheetData></sheetDataSet>"#
    )
}

fn workbook(class: Conformance) -> Result<Vec<u8>> {
    let mime = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";
    let base = openxml(Table, class, mime)?;
    let main = part(&base, MAIN)?.replace(
        "</x:workbook>",
        r#"<x:externalReferences><x:externalReference k:id="a"/><x:externalReference k:id="b"/></x:externalReferences></x:workbook>"#,
    );
    let tree = roxmltree::Document::parse(&main).map_err(|_| Error::InvalidXml)?;
    let root = tree.root_element();
    let ns = root.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let rel = root
        .lookup_namespace_uri(Some("k"))
        .ok_or(Error::InvalidXml)?;
    let types = part(&base, "[Content_Types].xml")?.replace(
        "</m:Types>",
        &format!(
            r#"<m:Override PartName="/links/a.xml" ContentType="{LINK_TYPE}"/>
            <m:Override PartName="/links/b.xml" ContentType="{LINK_TYPE}"/></m:Types>"#
        ),
    );
    let rels = part(&base, MAIN_RELS)?.replace(
        "</k:Relationships>",
        &format!(
            r#"<k:Relationship Id="a" Type="{rel}/externalLink" Target="../links/a.xml"/>
            <k:Relationship Id="b" Type="{rel}/externalLink" Target="../links/b.xml"/></k:Relationships>"#
        ),
    );
    let target = format!(
        r#"<Relationships xmlns="{RELS}"><Relationship Id="p" Type="{rel}/externalLinkPath" Target="{SOURCE}" TargetMode="External"/></Relationships>"#
    );
    let missing = format!(
        r#"<externalLink xmlns="{ns}" xmlns:r="{rel}"><externalBook r:id="p"><sheetNames><sheetName val="Sheet1"/></sheetNames></externalBook></externalLink>"#
    );
    let empty = missing.replace(
        "</externalBook>",
        &format!("{}</externalBook>", cache(class, "")),
    );
    with_parts(
        &base,
        &[
            ("[Content_Types].xml", types.as_bytes()),
            (MAIN, main.as_bytes()),
            (MAIN_RELS, rels.as_bytes()),
            ("links/a.xml", empty.as_bytes()),
            ("links/b.xml", missing.as_bytes()),
            ("links/_rels/a.xml.rels", target.as_bytes()),
            ("links/_rels/b.xml.rels", target.as_bytes()),
        ],
    )
}

#[test]
fn a_link_in_a_sheet_that_loads_later_leaves_the_workbook_editable() -> Result<()> {
    const LATER: &str = "xl/worksheets/sheet2.xml";
    let bytes = include_bytes!("../robust/corpus/xlsx/seed-analysis.xlsx");
    let formula = "<f>[1]Rates!$A$1</f>";
    assert!(part(bytes, LATER)?.contains(formula));
    let (mut package, doc) = Package::open_first_bytes(bytes, 1)?;
    while let Some(batch) = package.prepare_load(1)? {
        package.publish_load(&doc, batch)?;
    }
    let (_, whole) = Package::open(bytes)?;
    let (loaded, whole) = (doc.snapshot()?, whole.snapshot()?);
    let links = |state: &Snapshot| -> Vec<_> {
        let links = state.model().workbook_links();
        links.map(|(a, b)| (a.to_owned(), b.to_owned())).collect()
    };
    assert_eq!(links(&loaded), links(&whole));
    assert!(!links(&loaded).is_empty());
    let issues = |state: &Snapshot| -> Vec<_> {
        let issues = state.model().diagnostics();
        issues.map(|issue| (issue.kind, issue.level)).collect()
    };
    assert_eq!(issues(&loaded), issues(&whole));
    let at = CellAddress {
        table: loaded.model().order()[0],
        row: 30,
        column: 1,
    };
    let next = doc.edit(loaded.version(), |tx| {
        edit::set_value(tx, at, CellValue::Number(57.))
    })?;
    assert!(part(&package.encode(&next)?, LATER)?.contains(formula));
    doc.undo(next.version())?;
    Ok(())
}

#[test]
fn workbook_refresh_and_undo_are_scoped_to_each_reference_at_the_same_uri() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = workbook(class)?;
        let empty = cache(class, "");
        let a = cache(class, ORIGINAL);
        let b = cache(class, "2");
        let saved = with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let links = session.external_links(&initial)?;
            assert_eq!(links.len(), 2);
            for link in &links {
                assert_eq!(link.kind, ExternalKind::Workbook);
                assert_eq!(link.source, SOURCE);
            }
            assert_ne!(links[0].id, links[1].id);
            assert_eq!(links[0].part, "links/a.xml");
            assert_eq!(links[0].cache, Some(empty.as_bytes()));
            assert_eq!(links[1].part, "links/b.xml");
            assert_eq!(links[1].cache, None);

            let first = session.authorize_external(id, links[0].id)?;
            let event = first.notify_changed()?;
            assert_eq!((event.id, event.version), (links[0].id, initial.version()));
            assert_eq!(doc.snapshot()?.version(), initial.version());
            assert_eq!(
                session.prepare_save(&initial, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let one = first.update(initial.version(), a.as_bytes())?;
            assert_eq!(one.version().external, initial.version().external + 1);
            assert_eq!(one.version().revision, initial.version().revision + 1);
            assert_eq!(one.changes().external, [links[0].id].into());
            assert_eq!(session.external_links(&one)?[0].cache, Some(a.as_bytes()));
            assert_eq!(session.external_links(&one)?[1].cache, None);

            let second = session.authorize_external(id, links[1].id)?;
            assert_eq!(second.notify_changed()?.version, one.version());
            assert_eq!(
                second.update(initial.version(), b.as_bytes()).err(),
                Some(Error::SourceChanged)
            );
            assert_eq!(doc.snapshot()?.version(), one.version());
            let both = second.update(one.version(), b.as_bytes())?;
            assert_eq!(both.changes().external, [links[1].id].into());
            assert_eq!(session.external_links(&both)?[1].cache, Some(b.as_bytes()));
            let undo = doc.undo(both.version())?;
            assert_eq!(undo.version().external, both.version().external + 1);
            assert_eq!(session.external_links(&undo)?[0].cache, Some(a.as_bytes()));
            assert_eq!(session.external_links(&undo)?[1].cache, None);
            let restored = doc.undo(undo.version())?;
            assert_eq!(
                session.external_links(&restored)?[0].cache,
                Some(empty.as_bytes())
            );
            assert!(!doc.is_modified()?);
            assert_eq!(
                session.prepare_save(&restored, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            let redo = doc.redo(restored.version())?;
            assert_eq!(redo.version().external, restored.version().external + 1);
            let current = doc.redo(redo.version())?;
            assert_eq!(first.notify_changed()?.version, current.version());
            assert!(doc.is_modified()?);
            let plan = session.prepare_save(&current, SaveTarget::Original)?;
            let SavePlan::Write(output) = plan else {
                return Err(Error::InvalidPackage);
            };
            Ok(output)
        })?;
        with_file(&saved, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
            let reopened = session.document(id)?.snapshot()?;
            let links = session.external_links(&reopened)?;
            assert_eq!(links.len(), 2);
            for (link, value) in links.iter().zip([&a, &b]) {
                assert_eq!(link.source, SOURCE);
                assert_eq!(link.cache, Some(value.as_bytes()));
            }
            for path in [
                MAIN,
                MAIN_RELS,
                "grid/z.xml",
                "grid/b.xml",
                "grid/s.xml",
                "links/_rels/a.xml.rels",
                "links/_rels/b.xml.rels",
            ] {
                assert_eq!(session.part(id, path)?, part(&bytes, path)?.as_bytes());
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn workbook_rejects_foreign_grants_and_invalid_values_without_publishing() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = workbook(class)?;
        with_file(&bytes, |file| {
            let mut session = Session::default();
            let id = session.open(Source {
                file,
                credential: None,
            })?;
            let other = session.open_bytes(&bytes)?;
            let doc = session.document(id)?;
            let initial = doc.snapshot()?;
            let foreign = session.document(other)?.snapshot()?;
            let key = session.external_links(&initial)?[1].id;
            let wrong = Error::Model(ModelError::WrongDocument);
            assert_eq!(session.authorize_external(other, key).err(), Some(wrong));
            let grant = session.authorize_external(id, key)?;
            let valid = cache(class, ORIGINAL);
            assert_eq!(
                grant.update(foreign.version(), valid.as_bytes()).err(),
                Some(wrong)
            );
            assert_eq!(
                session.document(other)?.snapshot()?.version(),
                foreign.version()
            );
            assert_eq!(doc.snapshot()?.version(), initial.version());
            for (data, error) in [
                ("<sheetDataSet>".to_owned(), Error::InvalidXml),
                (valid.replace("<v>", "<f>1</f><v>"), Error::Unrepresentable),
                (valid.replace("A1", "A2"), Error::Unrepresentable),
            ] {
                assert_eq!(
                    grant.update(initial.version(), data.as_bytes()).err(),
                    Some(error)
                );
                assert_eq!(doc.snapshot()?.version(), initial.version());
            }
            assert_eq!(session.external_links(&doc.snapshot()?)?[1].cache, None);
            assert_eq!(
                doc.undo(initial.version()).err(),
                Some(ModelError::NothingToUndo)
            );
            assert_eq!(
                session.prepare_save(&initial, SaveTarget::Original)?,
                SavePlan::Unchanged
            );
            Ok(())
        })?;
    }
    Ok(())
}
