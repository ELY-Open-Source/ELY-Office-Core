use super::*;
use crate::Conformance::{Strict, Transitional};
use crate::opc::{self, relationship};
use crate::{DocumentApp, Package, sheet};

const MAIN: &str = "book/main.xml";
const PART: &str = "links/0.xml";
const LINK_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml";
const SOURCE: &str = "../%E6%95%B0.xlsx?x=1&n=2#Rates";
const MC: &str = ALTERNATE.0;
const EMPTY: &str = r#"<x:externalBook r:id="source"/>"#;
const NUMBER: &str = r#"<cell r="A1" t="n"><v>7</v></cell>"#;

fn package(class: Conformance, books: &[&str]) -> Result<Parts> {
    let ns = class.sheet();
    let rel = class.rel();
    let mut parts = opc::build(DocumentApp::Table, class, |b| {
        let mut refs = String::new();
        for (index, data) in books.iter().enumerate() {
            let part = format!("links/{index}.xml");
            let id = format!("ref{index}");
            refs.push_str(&format!(r#"<externalReference r:id="{id}"/>"#));
            b.rel(MAIN, &id, "externalLink", &part)?;
            b.part(
                &part,
                LINK_TYPE,
                format!(
                    r#"<x:externalLink xmlns:x="{ns}" xmlns="{ns}" xmlns:r="{rel}" xmlns:mc="{MC}" xmlns:u="urn:unknown">{data}</x:externalLink>"#
                ),
            )?;
        }
        b.main(
            MAIN,
            format!(
                r#"<workbook xmlns="{ns}" xmlns:r="{rel}" xmlns:mc="{MC}" xmlns:u="urn:unknown">
                <sheets><sheet name="Table" sheetId="4" r:id="local"/></sheets>
                <externalReferences>{refs}</externalReferences></workbook>"#
            ),
        )?;
        b.part(
            "book/grid.xml",
            sheet::WORKSHEET,
            format!(r#"<worksheet xmlns="{ns}"><sheetData/></worksheet>"#),
        )?;
        b.rel(MAIN, "local", "worksheet", "book/grid.xml")
    })?;
    for index in 0..books.len() {
        parts.add(
            &relationship::path(&format!("links/{index}.xml")),
            format!(
                r#"<Relationships xmlns="{}">
                <Relationship Id="decoy" Type="{rel}/externalLinkPath" Target="other.xlsx" TargetMode="External"/>
                <Relationship Id="source" Type="{rel}/externalLinkPath" Target="{}" TargetMode="External"/>
                </Relationships>"#,
                relationship::NS, escape(SOURCE)?
            ),
        )?;
    }
    Ok(parts)
}

fn links(parts: &Parts) -> Result<Vec<Candidate>> {
    let mut found = Vec::new();
    read(parts, &Opc::open(parts)?, &mut found)?;
    Ok(found)
}

fn data(class: Conformance, cells: &str) -> String {
    format!(
        r#"<sheetDataSet xmlns="{}"><sheetData sheetId="0"><row r="1">{cells}</row></sheetData></sheetDataSet>"#,
        class.sheet()
    )
}

#[test]
fn grant_replaces_the_selected_book_only_and_undo_restores_the_original_xml() -> Result<()> {
    for class in [Strict, Transitional] {
        let old = r#"<x:sheetDataSet>
            <x:sheetData sheetId='0'><x:row r='1'><x:cell r='A1'><x:v>7</x:v></x:cell></x:row></x:sheetData>
            </x:sheetDataSet>"#;
        let body = format!(
            r#"<externalBook r:id="source"><sheetNames><sheetName val="Rates"/></sheetNames>
            <definedNames><definedName name="Cost" refersTo="Rates!A1"/></definedNames>
            <!--kept-->{old}</externalBook><extLst><ext uri="preserve"><u:item/></ext></extLst>"#
        );
        let original = package(class, &[&body, EMPTY])?;
        let (file, doc) = Package::open(&original.encode()?)?;
        let initial = doc.snapshot()?;
        let first = file.external_links(&initial)?;
        assert_eq!(first.len(), 2);
        assert_eq!(first[0].kind, ExternalKind::Workbook);
        assert_eq!(first[0].part, PART);
        assert_eq!(first[0].source, SOURCE);
        assert_eq!(first[0].cache, Some(data(class, NUMBER).as_bytes()));
        assert_eq!(first[1].source, SOURCE);
        assert_ne!(first[0].id, first[1].id);
        assert_eq!(first[1].cache, None);
        let grant = file.authorize_external(&doc, first[0].id)?;
        let invalid = data(class, r#"<cell r="A1" t="n"><f>1+1</f><v>2</v></cell>"#);
        assert!(grant.update(initial.version(), invalid.as_bytes()).is_err());
        assert_eq!(doc.snapshot()?.version(), initial.version());
        let replacement = data(
            class,
            r#"<cell r="A1" t="n"><v>-42.5E+2</v></cell><cell r="C1" t="b"><v>1</v></cell><cell r="D1" t="str"><v> A&amp;B&lt;新值&gt; </v></cell><cell r="XFD1" t="e"><v>#N/A</v></cell>"#,
        );
        let changed = grant.update(initial.version(), replacement.as_bytes())?;
        let bytes = file.encode(&changed)?;
        let saved = Parts::read(&bytes)?;
        assert_eq!(
            saved.text(PART)?,
            original.text(PART)?.replace(old, &replacement)
        );
        assert_eq!(saved.entries().len(), original.entries().len());
        for part in original.names().filter(|p| *p != PART) {
            assert_eq!(saved.bytes(part)?, original.bytes(part)?);
        }
        let (copy, reopened) = Package::open(&bytes)?;
        let current = reopened.snapshot()?;
        let actual = copy.external_links(&current)?;
        assert_eq!(actual[0].cache, Some(replacement.as_bytes()));
        assert_eq!(actual[1].cache, None);
        let undone = doc.undo(changed.version())?;
        assert_eq!(file.external_links(&undone)?[0].cache, first[0].cache);
        assert_eq!(
            Parts::read(&file.encode(&undone)?)?.text(PART)?,
            original.text(PART)?
        );
        let redone = doc.redo(undone.version())?;
        assert_eq!(
            file.external_links(&redone)?[0].cache,
            Some(replacement.as_bytes())
        );
    }
    Ok(())
}

#[test]
fn a_missing_or_empty_cache_accepts_the_first_host_value() -> Result<()> {
    for class in [Strict, Transitional] {
        for body in [
            EMPTY,
            r#"<externalBook r:id="source"><sheetDataSet><sheetData sheetId="0" refreshError="1"/></sheetDataSet></externalBook>"#,
        ] {
            let mut parts = package(class, &[body])?;
            let before = links(&parts)?;
            assert_eq!(before.len(), 1);
            assert!(before[0].cache.is_none());
            let value = data(class, NUMBER).replace(
                "</sheetDataSet>",
                r#"<sheetData sheetId="65533" refreshError="0"><row r="1048576"><cell r="XFD1048576" t="str"><v></v></cell></row></sheetData></sheetDataSet>"#,
            );
            before[0].write(&mut parts, value.as_bytes())?;
            let after = links(&Parts::read(&parts.encode()?)?)?;
            assert_eq!(after.len(), 1);
            assert!(before[0].same_link(&after[0]));
            assert_eq!(after[0].cache.as_deref(), Some(value.as_bytes()));
            assert_eq!(parts.text(PART)?.matches("<sheetDataSet").count(), 1);
        }
    }
    Ok(())
}

#[test]
fn preserve_string_whitespace_and_validate_calendar_dates() -> Result<()> {
    for class in [Strict, Transitional] {
        let cells = r#"<cell r="A1" t="str"><v xml:space="preserve"> A &amp; B_x000D_ </v></cell><cell r="B1" t="d"><v>2000-02-29</v></cell><cell r="D1" t="d"><v>2024-12-31T23:59:59.125Z</v></cell>"#;
        let current = data(class, cells);
        let mut parts = package(class, &[EMPTY])?;
        let found = links(&parts)?;
        found[0].write(&mut parts, current.as_bytes())?;
        assert_eq!(links(&parts)?[0].cache.as_deref(), Some(current.as_bytes()));
        for invalid in [
            current.replace("2000-02-29", "1900-02-29"),
            current.replace("2000-02-29", "2000-04-31"),
            current.replace("2000-02-29", "2000-13-01"),
            current.replace("23:59", "24:00"),
            current.replace("125Z", "Z"),
            current.replace("preserve", "other"),
            current.replace("_x000D_", "_xD800_"),
            current.replace("_x000D_", &"a".repeat(32_768)),
        ] {
            assert!(found[0].write(&mut parts, invalid.as_bytes()).is_err());
        }
        assert_eq!(links(&parts)?[0].cache.as_deref(), Some(current.as_bytes()));
    }
    Ok(())
}

#[test]
fn refreshing_the_same_external_date_uses_the_unsaved_workbook_epoch() -> Result<()> {
    let body = r#"<externalBook r:id="source"><sheetNames><sheetName val="Rates"/></sheetNames></externalBook>"#;
    for class in [Strict, Transitional] {
        let original = package(class, &[body])?;
        let (file, doc) = Package::open(&original.encode()?)?;
        let initial = doc.snapshot()?;
        let link = file.external_links(&initial)?[0].id;
        let grant = file.authorize_external(&doc, link)?;
        let values = data(
            class,
            r#"<cell r="A1" t="d"><v>1904-01-02T12:00:00Z</v></cell>"#,
        );
        let before = grant.update(initial.version(), values.as_bytes())?;
        let linked_value = |snapshot: &eoc_model::Snapshot| {
            snapshot.linked_sheets("1").unwrap()[0]
                .values
                .as_ref()
                .unwrap()
                .value(0, 0)
        };
        assert_eq!(linked_value(&before), CellValue::Number(1463.5));
        let mut settings = before.model().calculation_settings();
        settings.date_system = eoc_model::DateSystem::Excel1904;
        let changed = doc.edit(before.version(), |tx| tx.set_calculation_settings(settings))?;
        assert!(changed.linked_sheets("1").is_none());
        assert_eq!(
            file.external_links(&changed)?[0].cache,
            Some(values.as_bytes())
        );
        let refreshed = grant.update(changed.version(), values.as_bytes())?;
        assert_eq!(linked_value(&refreshed), CellValue::Number(1.5));
        assert_eq!(linked_value(&before), CellValue::Number(1463.5));
        let (copy, reopened) = Package::open(&file.encode(&refreshed)?)?;
        let saved = reopened.snapshot()?;
        assert!(saved.linked_sheets("1").is_none());
        let cached = copy.external_links(&saved)?;
        assert_eq!(cached[0].cache, Some(values.as_bytes()));
        let authorized = copy.authorize_external(&reopened, cached[0].id)?;
        let updated = authorized.update(saved.version(), values.as_bytes())?;
        assert_eq!(linked_value(&updated), CellValue::Number(1.5));
    }
    Ok(())
}

#[test]
fn orphaned_links_inactive_references_dde_and_ole_never_become_workbooks() -> Result<()> {
    let mut parts = package(
        Strict,
        &[
            EMPTY,
            EMPTY,
            r#"<ddeLink ddeService="app" ddeTopic="file"/>"#,
            r#"<oleLink r:id="source" progId="app"/>"#,
            EMPTY,
        ],
    )?;
    let main = parts.text(MAIN)?.replace(
        r#"<externalReference r:id="ref0"/><externalReference r:id="ref1"/>"#,
        r#"<mc:AlternateContent><mc:Choice Requires="u"><externalReference r:id="ref1"/></mc:Choice><mc:Fallback><externalReference r:id="ref0"/></mc:Fallback></mc:AlternateContent>"#,
    ).replace(r#"<externalReference r:id="ref4"/>"#, "");
    parts.set(MAIN, main)?;
    parts.set("links/1.xml", "unparsed".into())?;
    parts.set("links/4.xml", "unparsed".into())?;
    let found = links(&parts)?;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].part, PART);
    let before = parts.clone();
    assert!(
        found[0]
            .write(&mut parts, data(Strict, NUMBER).as_bytes())
            .is_err()
    );
    assert!(before.unchanged(&parts, PART));
    let rels = relationship::path(PART);
    for altered in [
        before.text(&rels)?.replace("externalLinkPath", "hyperlink"),
        before.text(&rels)?.replace("External", "Internal"),
        before
            .text(&rels)?
            .replace("Id=\"source\"", "Id=\"different\""),
    ] {
        parts.set(&rels, altered)?;
        assert!(links(&parts)?.is_empty());
    }
    Ok(())
}

#[test]
fn reject_untrusted_content_and_ambiguous_addresses_before_mutating_parts() -> Result<()> {
    let body = r#"<externalBook r:id="source"><sheetNames><sheetName val="Rates"/></sheetNames></externalBook>"#;
    let mut parts = package(Transitional, &[body])?;
    let found = links(&parts)?;
    let before = parts.clone();
    let valid = data(Transitional, NUMBER);
    let mut invalid = vec![
        data(Strict, NUMBER),
        valid.replace("sheetId=\"0\"", "sheetId=\"1\""),
        valid.replace("sheetId=\"0\"", "sheetId=\"65534\""),
        valid.replace("<sheetData ", "<sheetData refreshError=\"2\" "),
        valid.replace(
            "</sheetDataSet>",
            r#"<sheetData sheetId="0"/></sheetDataSet>"#,
        ),
        valid.replace("</sheetData>", r#"<row r="1"></row></sheetData>"#),
        valid.replace("r=\"1\"", "r=\"0\""),
        valid.replace("r=\"1\"", "r=\"1048577\""),
        format!("<!--extra-->{valid}"),
        format!("{valid}<?extra value?>"),
        format!("<!DOCTYPE sheetDataSet>{valid}"),
        valid.replace("<v>7", "<v><f>1+1</f>7"),
        valid.replace("<v>7", "<v xmlns=\"urn:unknown\">7"),
        valid.replace("<v>", "<v vm=\"1\">"),
        valid.replace("<cell ", "<cell vm=\"1\" "),
        valid.replace("<row ", "<row xmlns:r=\"urn:r\" r:id=\"link\" "),
        valid.replace("<v>", "<v><!--extra-->"),
        valid.replace("</v>", "</v><v>8</v>"),
        valid.replace("</cell>", "</cell>extra"),
        valid.replace("</row>", &format!("{NUMBER}</row>")),
        valid.replace("><row", ">\n<row"),
        valid.replace("t=\"n\"", "t=\"s\""),
        valid.replace("t=\"n\"", "t=\"inlineStr\""),
        valid.replace("t=\"n\"", "t=\"b\""),
        valid.replace("t=\"n\"", "t=\"e\""),
        valid.replace("t=\"n\"", "t=\"formula\""),
        valid.replace(">7<", ">NaN<"),
        valid.replace(">7<", ">1e9999<"),
        valid.replace(">7<", ">[1]Rates!A1<"),
        data(Transitional, ""),
    ];
    for address in [
        "A0", "A01", "A2", "A1:A1", "XFE1", "$A$1", "R1C1", "a1", "A", "",
    ] {
        invalid.push(valid.replace("A1", address));
    }
    for input in invalid {
        assert!(
            found[0].write(&mut parts, input.as_bytes()).is_err(),
            "{input}"
        );
        assert!(before.unchanged(&parts, PART));
    }
    assert!(found[0].write(&mut parts, &[0xff]).is_err());
    assert!(before.unchanged(&parts, PART));
    found[0].write(&mut parts, valid.as_bytes())?;
    Ok(())
}

#[test]
fn unsupported_file_caches_are_preserved_and_cannot_be_overwritten() -> Result<()> {
    let bad = data(Strict, NUMBER).replace("<v>", "<f>1+1</f><v>");
    let body = format!(r#"<externalBook r:id="source">{bad}</externalBook>"#);
    let original = package(Strict, &[&body])?;
    let (file, doc) = Package::open(&original.encode()?)?;
    let initial = doc.snapshot()?;
    let links = file.external_links(&initial)?;
    assert_eq!(links.len(), 1);
    assert!(links[0].cache.is_none());
    let grant = file.authorize_external(&doc, links[0].id)?;
    assert!(
        grant
            .update(initial.version(), data(Strict, NUMBER).as_bytes())
            .is_err()
    );
    assert_eq!(doc.snapshot()?.version(), initial.version());
    assert_eq!(
        Parts::read(&file.encode(&initial)?)?.text(PART)?,
        original.text(PART)?
    );
    Ok(())
}
