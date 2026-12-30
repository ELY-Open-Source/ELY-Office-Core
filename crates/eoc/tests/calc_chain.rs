use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use eoc::model::{CalculatedValue::Number, CellAddress, CellValue, Document, ObjectId, Snapshot};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    workbook::{move_sheet, removal, rename_sheet},
};
use eoc::{Conformance, FileError, SaveTarget, Session};
use eoc_io::Result;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const CLASSES: [Conformance; 2] = [Conformance::Strict, Conformance::Transitional];
const TYPES: &str = "[Content_Types].xml";
const MAIN: &str = "xl/workbook.xml";
const LINKS: &str = "xl/_rels/workbook.xml.rels";
const CHAIN: &str = "xl/chains/order.xml";
const OPAQUE: &str = "xl/calcChain.xml";
const REL_NS: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.calcChain+xml";
const CELLS: &str = r#"<c r="B1" i="7"/><c r="A1"/><c r="C1"/><c r="D1"/>
    <c r="C2" i="42"/><c r="B2" a="1"/><c r="A1" i="91"/>"#;
const REVERSED: &str = r#"<c i="91" r="A1"/><c i="42" r="B2"/><c r="C2"/>
    <c i="7" r="D1"/><c r="C1"/><c r="A1"/><c r="B1"/>"#;
const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 31,
    cell_limit: 128,
};

type Parts = BTreeMap<&'static str, String>;

fn namespaces(class: Conformance) -> (&'static str, &'static str) {
    match class {
        Conformance::Strict => (
            "http://purl.oclc.org/ooxml/spreadsheetml/main",
            "http://purl.oclc.org/ooxml/officeDocument/relationships",
        ),
        Conformance::Transitional => (
            "http://schemas.openxmlformats.org/spreadsheetml/2006/main",
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        ),
    }
}

fn package(class: Conformance, cells: Option<&str>, structured: bool) -> Parts {
    let (ns, rel) = namespaces(class);
    let mut files = Parts::new();
    let mut types = String::from(
        r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
        <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
        <Default Extension="xml" ContentType="application/xml"/>
        <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>"#,
    );
    files.insert("_rels/.rels", format!(
        r#"<Relationships xmlns="{REL_NS}"><Relationship Id="rId1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
    ));
    files.insert(MAIN, format!(
        r#"<workbook xmlns="{ns}" xmlns:r="{rel}"><sheets>
        <sheet name="Data" sheetId="42" r:id="rId1"/>
        <sheet name="Summary" sheetId="7" r:id="rId2"/>
        <sheet name="S3" sheetId="91" r:id="rId3"/>
        </sheets><definedNames><definedName name="Units">Data!$A$2</definedName></definedNames></workbook>"#
    ));
    let (table_parts, sum) = if structured {
        files.insert(
            "xl/tables/table1.xml",
            format!(
                r#"<table xmlns="{ns}" id="1" displayName="Sales" name="Sales" ref="A1:A3">
            <tableColumns count="1"><tableColumn id="1" name="Qty"/></tableColumns></table>"#
            ),
        );
        files.insert("xl/worksheets/_rels/sheet1.xml.rels", format!(
            r#"<Relationships xmlns="{REL_NS}"><Relationship Id="rId1" Type="{rel}/table" Target="../tables/table1.xml"/></Relationships>"#
        ));
        types.push_str(r#"<Override PartName="/xl/tables/table1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.table+xml"/>"#);
        (
            r#"<tableParts count="1"><tablePart r:id="rId1"/></tableParts>"#,
            "Sales[Qty]",
        )
    } else {
        ("", "Data!A2:A3")
    };
    files.insert(
        "xl/worksheets/sheet1.xml",
        format!(
            r#"<worksheet xmlns="{ns}" xmlns:r="{rel}"><sheetData>
        <row r="1"><c r="A1" t="inlineStr"><is><t>Qty</t></is></c></row>
        <row r="2"><c r="A2"><v>2</v></c><c r="B2"><f>A2*2</f><v>900</v></c>
        <c r="C2"><f>B2+A3</f><v>901</v></c><c r="D2" t="b"><v>1</v></c></row>
        <row r="3"><c r="A3"><v>3</v></c></row></sheetData>{table_parts}</worksheet>"#
        ),
    );
    files.insert(
        "xl/worksheets/sheet2.xml",
        format!(
            r#"<worksheet xmlns="{ns}"><sheetData><row r="1">
        <c r="A1"><f>SUM({sum})+Units</f><v>902</v></c>
        <c r="B1"><f>A1+Data!C2</f><v>903</v></c>
        <c r="C1"><f>INDIRECT("Data!A2")</f><v>904</v></c>
        <c r="D1"><f>IF(Data!D2,Data!A3,Data!A2)</f><v>905</v></c>
        </row></sheetData></worksheet>"#
        ),
    );
    files.insert("xl/worksheets/sheet3.xml", format!(
        r#"<worksheet xmlns="{ns}"><sheetData><row r="1"><c r="A1"><f>1+2</f><v>906</v></c></row></sheetData></worksheet>"#
    ));
    let mut rels = format!(r#"<Relationships xmlns="{REL_NS}">"#);
    for n in 1..=3 {
        types.push_str(&format!(r#"<Override PartName="/xl/worksheets/sheet{n}.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>"#));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{n}" Type="{rel}/worksheet" Target="worksheets/sheet{n}.xml"/>"#
        ));
    }
    files.insert(OPAQUE, r#"<x xmlns="urn:eoc" n="42"/>"#.into());
    if let Some(nodes) = cells {
        files.insert(
            CHAIN,
            format!(r#"<calcChain xmlns="{ns}">{nodes}</calcChain>"#),
        );
        types.push_str(&format!(
            r#"<Override PartName="/{CHAIN}" ContentType="{MIME}"/>"#
        ));
        rels.push_str(&format!(
            r#"<Relationship Id="rId8" Type="{rel}/calcChain" Target="chains/order.xml"/>"#
        ));
    }
    files.insert(TYPES, types + "</Types>");
    files.insert(LINKS, rels + "</Relationships>");
    files
}

fn encode(files: &Parts) -> Result<Vec<u8>> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    for (&path, data) in files {
        archive.start_file(path, SimpleFileOptions::default())?;
        archive.write_all(data.as_bytes())?;
    }
    Ok(archive.finish()?.into_inner())
}

fn xml(bytes: &[u8], path: &str) -> Result<String> {
    let mut content = String::new();
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    archive.by_name(path)?.read_to_string(&mut content)?;
    Ok(content)
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document, calc: &mut Calculator, command: Command) -> Result<Snapshot> {
    let report = calc
        .calculate(doc, doc.snapshot()?.version(), command, CONTEXT)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert!(report.snapshot.pending_formulas().next().is_none());
    Ok(report.snapshot)
}

fn formulas(snapshot: &Snapshot) -> [CellAddress; 7] {
    let data = snapshot.model().order()[0];
    let summary = snapshot.model().order()[1];
    let last = snapshot.model().order()[2];
    [
        cell(summary, 0, 1),
        cell(summary, 0, 0),
        cell(summary, 0, 2),
        cell(summary, 0, 3),
        cell(data, 1, 2),
        cell(data, 1, 1),
        cell(last, 0, 0),
    ]
}

fn results(snapshot: &Snapshot, values: [f64; 7]) {
    for (at, value) in formulas(snapshot).into_iter().zip(values) {
        assert_eq!(
            snapshot.confirmed_result(at),
            Some(&Number(value)),
            "{at:?}"
        );
    }
}

const ORIGINAL: [f64; 7] = [14., 7., 2., 3., 7., 4., 3.];
const UPDATED: [f64; 7] = [26., 13., 5., 5., 13., 10., 3.];

fn cleared(bytes: &[u8], before: &Parts) -> Result<()> {
    let archive = ZipArchive::new(Cursor::new(bytes))?;
    assert!(archive.index_for_name(CHAIN).is_none());
    assert!(!xml(bytes, TYPES)?.contains(MIME));
    assert!(!xml(bytes, LINKS)?.contains("/calcChain"));
    assert_eq!(xml(bytes, OPAQUE)?, before[OPAQUE]);
    Ok(())
}

#[test]
fn sheet_ids_and_inherited_positions_are_hints_but_never_supply_values_or_edges() -> Result<()> {
    for class in CLASSES {
        for source in [
            None,
            Some(CELLS),
            Some(REVERSED),
            Some(r#"<c r="A1" i="91"/>"#),
        ] {
            let files = package(class, source, true);
            let mut session = Session::default();
            let id = session.open_bytes(&encode(&files)?)?;
            let doc = session.document(id)?;
            let first = doc.snapshot()?;
            let cells = formulas(&first);
            let mut expected = cells.to_vec();
            match source {
                None => expected.clear(),
                Some(REVERSED) => expected.reverse(),
                Some(CELLS) => {}
                _ => expected = vec![cells[6]],
            }
            assert_eq!(first.model().calculation_chain(), expected);
            assert_eq!(first.model().formula_cache(cells[0]), Some(&Number(903.)));
            assert_eq!(first.confirmed_result(cells[0]), None);
            let mut calc = Calculator::default();
            let rebuilt = calculate(doc, &mut calc, Command::Rebuild)?;
            results(&rebuilt, ORIGINAL);
            let data = first.model().order()[0];
            let actual = calc.dependents(cell(data, 1, 0));
            assert!(actual.contains(&cells[1]));
            assert!(actual.contains(&cells[2]));
            assert!(actual.contains(&cells[5]));
            assert!(!actual.contains(&cells[3]));
            let third = calc.dependents(cell(data, 2, 0));
            assert!(third.contains(&cells[1]));
            assert!(third.contains(&cells[3]));
            assert!(calc.dependents(cells[4]).contains(&cells[0]));
            assert!(!calc.dependents(cells[0]).contains(&cells[1]));

            let changed = doc.edit(rebuilt.version(), |tx| {
                set_value(tx, cell(data, 1, 0), CellValue::Number(5.))?;
                set_value(tx, cell(data, 1, 3), CellValue::Boolean(false))
            })?;
            assert!(changed.model().calculation_chain().is_empty());
            results(&calculate(doc, &mut calc, Command::Edit)?, UPDATED);
            assert!(calc.dependents(cell(data, 1, 0)).contains(&cells[3]));
            assert!(!calc.dependents(cell(data, 2, 0)).contains(&cells[3]));
            results(&calculate(doc, &mut calc, Command::Rebuild)?, UPDATED);
        }
    }
    Ok(())
}

#[test]
fn a_stale_duplicate_or_damaged_record_invalidates_the_hint_not_the_workbook() -> Result<()> {
    for class in CLASSES {
        for faulty in [
            "",
            r#"<c r="A1"/>"#,
            r#"<c r="A1" i="7"/><c r="A1"/>"#,
            r#"<c r="B2" i="42"/><c r="A2"/>"#,
            r#"<c r="A1" i="1"/>"#,
            r#"<c r="A1" i="91"/><c r="B1" i="x"/>"#,
            r#"<c r="XFE1" i="7"/>"#,
            r#"<c r="A1:A1" i="7"/>"#,
            r#"<c i="7"/>"#,
            r#"<c r="A1" i="7" l="1" s="1"/>"#,
            r#"<c r="A1" i="7">"#,
        ] {
            let files = package(class, Some(faulty), false);
            let mut session = Session::default();
            let id = session.open_bytes(&encode(&files)?)?;
            let doc = session.document(id)?;
            let first = doc.snapshot()?;
            assert!(first.model().calculation_chain().is_empty(), "{faulty}");
            let unedited = session.encode(&first, SaveTarget::NewFile)?;
            assert_eq!(xml(&unedited, CHAIN)?, files[CHAIN]);
            let rebuilt = calculate(doc, &mut Calculator::default(), Command::Rebuild)?;
            results(&rebuilt, ORIGINAL);
            let at = formulas(&rebuilt)[5];
            let changed = doc.edit(rebuilt.version(), |tx| {
                set_value(tx, at, CellValue::Formula("=A2*3".into()))
            })?;
            let written = session.encode(&changed, SaveTarget::NewFile)?;
            cleared(&written, &files)?;
            let reopened = session.open_bytes(&written)?;
            let actual = calculate(
                session.document(reopened)?,
                &mut Calculator::default(),
                Command::Rebuild,
            )?;
            results(&actual, [16., 7., 2., 3., 9., 6., 3.]);
        }
    }
    Ok(())
}

#[test]
fn recalculation_preserves_the_source_chain_and_a_saved_edit_removes_only_its_owned_parts()
-> Result<()> {
    for class in CLASSES {
        let files = package(class, Some(CELLS), true);
        let mut session = Session::default();
        let id = session.open_bytes(&encode(&files)?)?;
        let doc = session.document(id)?;
        let mut calc = Calculator::default();
        let current = calculate(doc, &mut calc, Command::Full)?;
        let cached = session.encode(&current, SaveTarget::NewFile)?;
        for xml_path in [TYPES, LINKS, CHAIN, OPAQUE] {
            assert_eq!(xml(&cached, xml_path)?, files[xml_path]);
        }
        let sheet = current.model().order()[0];
        doc.edit(current.version(), |tx| {
            set_value(tx, cell(sheet, 1, 0), CellValue::Number(5.))?;
            set_value(tx, cell(sheet, 1, 3), CellValue::Boolean(false))
        })?;
        let edited = calculate(doc, &mut calc, Command::Edit)?;
        let output = session.encode(&edited, SaveTarget::NewFile)?;
        cleared(&output, &files)?;
        let bare = package(class, None, true);
        for path in [
            TYPES,
            LINKS,
            "xl/tables/table1.xml",
            "xl/worksheets/_rels/sheet1.xml.rels",
        ] {
            assert_eq!(xml(&output, path)?, bare[path]);
        }
        let undo = doc.undo(edited.version())?;
        assert_eq!(undo.model().calculation_chain(), formulas(&undo));
        assert_eq!(
            xml(&session.encode(&undo, SaveTarget::NewFile)?, CHAIN)?,
            files[CHAIN]
        );
        let redo = doc.redo(undo.version())?;
        assert!(redo.model().calculation_chain().is_empty());
        assert_eq!(session.part(id, CHAIN)?, files[CHAIN].as_bytes());
        let reopened = session.open_bytes(&output)?;
        let fresh = session.document(reopened)?;
        let start = fresh.snapshot()?;
        assert!(start.model().calculation_chain().is_empty());
        for (at, value) in formulas(&start).into_iter().zip(UPDATED) {
            assert_eq!(start.model().formula_cache(at), Some(&Number(value)));
        }
        results(
            &calculate(fresh, &mut Calculator::default(), Command::Rebuild)?,
            UPDATED,
        );
    }
    Ok(())
}

#[test]
fn deleting_a_sheet_referenced_only_by_the_chain_allows_reordering_and_renaming() -> Result<()> {
    for class in CLASSES {
        let files = package(class, Some(CELLS), false);
        let mut session = Session::default();
        let id = session.open_bytes(&encode(&files)?)?;
        let doc = session.document(id)?;
        let first = doc.snapshot()?;
        let summary = first.model().order()[1];
        let plan = removal(&first, first.model().order()[2])?;
        assert!(plan.impacts().is_empty());
        let shorter = plan.confirm(doc)?;
        assert!(shorter.model().calculation_chain().is_empty());
        let moved = doc.edit(shorter.version(), |tx| {
            rename_sheet(tx, summary, "Totals")?;
            move_sheet(tx, summary, 0)
        })?;
        let bytes = session.encode(&moved, SaveTarget::NewFile)?;
        cleared(&bytes, &files)?;
        let reopened = session.open_bytes(&bytes)?;
        let saved = calculate(
            session.document(reopened)?,
            &mut Calculator::default(),
            Command::Rebuild,
        )?;
        assert_eq!(saved.model().order().len(), 2);
        assert!(saved.model().sheet_by_name("S3").is_none());
        let first = saved.model().order()[0];
        assert_eq!(saved.model().sheet_by_name("Totals"), Some(first));
        assert_eq!(
            saved.confirmed_result(cell(first, 0, 1)),
            Some(&Number(14.))
        );
    }
    Ok(())
}

#[test]
fn a_batched_open_skips_the_global_order_and_rebuilds_from_all_sheets() -> Result<()> {
    for class in CLASSES {
        let files = package(class, Some(CELLS), true);
        let mut session = Session::default();
        let id = session.open_first_bytes(&encode(&files)?, 1)?;
        assert!(
            session
                .document(id)?
                .snapshot()?
                .model()
                .calculation_chain()
                .is_empty()
        );
        assert!(session.parts(id)?.any(|p| p.name == CHAIN && !p.loaded));
        while let Some(batch) = session.prepare_load(id, 1)? {
            session.publish_load(id, batch)?;
        }
        let current = calculate(
            session.document(id)?,
            &mut Calculator::default(),
            Command::Rebuild,
        )?;
        assert!(current.model().calculation_chain().is_empty());
        results(&current, ORIGINAL);
    }
    Ok(())
}

#[test]
fn a_broken_internal_target_cleans_up_without_touching_a_similarly_named_file() -> Result<()> {
    for class in CLASSES {
        for keep_declaration in [false, true] {
            let mut files = package(class, Some(CELLS), false);
            files.remove(CHAIN);
            let bare = package(class, None, false);
            if !keep_declaration {
                files.insert(TYPES, bare[TYPES].clone());
            }
            let mut session = Session::default();
            let id = session.open_bytes(&encode(&files)?)?;
            let doc = session.document(id)?;
            let base = doc.snapshot()?;
            assert!(base.model().calculation_chain().is_empty());
            let updated = doc.edit(base.version(), |tx| {
                set_value(tx, formulas(&base)[6], CellValue::Formula("=1+3".into()))
            })?;
            let output = session.encode(&updated, SaveTarget::NewFile)?;
            cleared(&output, &files)?;
            for path in [TYPES, LINKS] {
                assert_eq!(xml(&output, path)?, bare[path]);
            }
            let reopened = session.open_bytes(&output)?;
            let checked = calculate(
                session.document(reopened)?,
                &mut Calculator::default(),
                Command::Rebuild,
            )?;
            assert_eq!(
                checked.confirmed_result(formulas(&checked)[6]),
                Some(&Number(4.))
            );
        }
    }
    Ok(())
}

fn protected(parts: &Parts) -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(&encode(parts)?)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    assert!(base.model().calculation_chain().is_empty());
    let source = session.encode(&base, SaveTarget::NewFile)?;
    for path in [CHAIN, OPAQUE, TYPES, LINKS] {
        assert_eq!(xml(&source, path)?, parts[path]);
    }
    let rebuilt = calculate(doc, &mut Calculator::default(), Command::Rebuild)?;
    results(&rebuilt, ORIGINAL);
    let edited = doc.edit(rebuilt.version(), |tx| {
        set_value(tx, formulas(&base)[5], CellValue::Formula("=A2*3".into()))
    })?;
    assert_eq!(
        session.encode(&edited, SaveTarget::NewFile),
        Err(FileError::Unrepresentable)
    );
    assert_eq!(doc.snapshot()?.version(), edited.version());
    assert!(doc.can_undo(edited.version())?);
    assert!(!doc.can_redo(edited.version())?);
    assert!(doc.needs_write(&edited)?);
    for (&path, body) in parts {
        assert_eq!(session.part(id, path)?, body.as_bytes(), "{path}");
    }
    let undone = doc.undo(edited.version())?;
    assert!(doc.can_redo(undone.version())?);
    results(
        &calculate(doc, &mut Calculator::default(), Command::Rebuild)?,
        ORIGINAL,
    );
    Ok(())
}

#[test]
fn duplicate_external_and_shared_links_or_a_misidentified_part_cannot_authorize_deletion()
-> Result<()> {
    for class in CLASSES {
        let (ns, rel) = namespaces(class);
        let original = package(class, Some(CELLS), false);
        let duplicate = format!(
            r#"<Relationship Id="rId9" Type="{rel}/calcChain" Target="chains/order.xml"/>"#
        );
        let alias = r##"<Relationship Id="rId9" Type="urn:eoc" Target="./chains/order.xml#x"/>"##;
        let append = |link: &str| {
            original[LINKS].replace("</Relationships>", &format!("{link}</Relationships>"))
        };
        for (path, text) in [
            (LINKS, append(&duplicate)),
            (LINKS, append(alias)),
            (
                LINKS,
                original[LINKS].replace(
                    r#"Target="chains/order.xml""#,
                    r#"Target="urn:eoc" TargetMode="External""#,
                ),
            ),
            (
                LINKS,
                original[LINKS].replace(r#"Id="rId8""#, r#"Id="rId8" x="1""#),
            ),
            (
                MAIN,
                original[MAIN].replace(
                    "<sheets>",
                    r#"<extLst><ext uri="urn:eoc" r:id="rId8"/></extLst><sheets>"#,
                ),
            ),
            (TYPES, original[TYPES].replace(MIME, "application/xml")),
            (
                CHAIN,
                format!(r#"<worksheet xmlns="{ns}"><sheetData/></worksheet>"#),
            ),
            (
                "xl/chains/_rels/order.xml.rels",
                format!(
                    r#"<Relationships xmlns="{REL_NS}"><Relationship Id="rId9" Type="urn:eoc" Target="../calcChain.xml"/></Relationships>"#
                ),
            ),
        ] {
            let mut files = original.clone();
            files.insert(path, text);
            protected(&files)?;
        }
    }
    Ok(())
}

#[test]
fn changing_only_a_defined_name_invalidates_the_hint_and_publishes_its_new_result() -> Result<()> {
    for class in CLASSES {
        let files = package(class, Some(REVERSED), true);
        let mut session = Session::default();
        let id = session.open_bytes(&encode(&files)?)?;
        let doc = session.document(id)?;
        let mut calc = Calculator::default();
        let current = calculate(doc, &mut calc, Command::Rebuild)?;
        let mut units = current.model().defined_name(None, "Units").unwrap().clone();
        units.formula = "=Data!$A$3".into();
        let changed = doc.edit(current.version(), |tx| tx.set_defined_name(units))?;
        assert!(changed.model().calculation_chain().is_empty());
        let updated = calculate(doc, &mut calc, Command::Edit)?;
        let expected = [15., 8., 2., 3., 7., 4., 3.];
        results(&updated, expected);
        let output = session.encode(&updated, SaveTarget::NewFile)?;
        cleared(&output, &files)?;
        let reopened = session.open_bytes(&output)?;
        let checked = calculate(
            session.document(reopened)?,
            &mut Calculator::default(),
            Command::Rebuild,
        )?;
        results(&checked, expected);
        assert_eq!(
            checked.model().defined_name(None, "Units").unwrap().formula,
            "=Data!$A$3"
        );
    }
    Ok(())
}
