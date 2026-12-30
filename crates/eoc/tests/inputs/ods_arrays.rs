use super::*;
use eoc::model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, FormulaKind,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    workbook::table,
};

const FILE: &str = "content.xml";
const GRID: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";

fn versions() -> impl Iterator<Item = FileFormat> {
    formats().filter(|format| matches!(format, Ods(_)))
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, column: u32, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table,
        first_row: 0,
        first_column: column,
        row_count: rows,
        column_count: columns,
    }
}

fn calculate(doc: &Document) -> Result<Snapshot> {
    let context = Context {
        now: 45_030.25,
        seed: 11,
        cell_limit: 256,
    };
    let report = Calculator::default()
        .calculate(doc, doc.snapshot()?.version(), Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    Ok(report.snapshot)
}

fn input(format: FileFormat, rows: &str) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let data = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
    let base = part(&data, FILE)?;
    let xml = base.replace(
        "<table:table-row><table:table-cell/></table:table-row>",
        rows,
    );
    assert_ne!(xml, base);
    with_parts(&data, &[(FILE, xml.as_bytes())])
}

fn cache(snapshot: &Snapshot, addr: CellAddress, expected: Option<Value>) {
    assert_eq!(
        snapshot.model().formula_cache(addr),
        expected.as_ref(),
        "{addr:?}"
    );
    assert_eq!(snapshot.confirmed_result(addr), None);
}

#[test]
fn native_matrix_keeps_its_source_and_replaces_repeated_caches_without_user_inputs() -> Result<()> {
    for format in versions() {
        let rows = format!(
            r#"<table:table-row xmlns:t="{GRID}" xmlns:q="{OF}">
<t:table-cell t:formula="q:={{1;2|3;4}}" t:number-matrix-rows-spanned="2" t:number-matrix-columns-spanned="2" office:value-type="float" office:value="11" xml:id="EOC1"><text:p>11</text:p></t:table-cell>
<t:table-cell office:value-type="float" office:value="12" xml:id="EOC2"><text:p>12</text:p></t:table-cell>
<t:table-cell office:value-type="string"><text:p>00123</text:p></t:table-cell>
</table:table-row>
<table:table-row><table:table-cell table:number-columns-repeated="2" office:value-type="float" office:value="13"/></table:table-row>"#
        );
        let raw = input(format, &rows)?;
        let (package, doc) = Package::open(&raw)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        let tab = table(start.model(), sheet)?;
        assert_eq!(tab.formula(0, 0), Some("={1,2;3,4}"));
        assert_eq!(tab.formula_regions().len(), 1);
        let region = tab.formula_region(1, 1).unwrap();
        assert_eq!(region.kind, FormulaKind::Array);
        assert_eq!(region.range(sheet), area(sheet, 0, 2, 2));
        for (r, c, n) in [(0, 0, 11.), (0, 1, 12.), (1, 0, 13.), (1, 1, 13.)] {
            cache(&start, at(sheet, r, c), Some(Value::Number(n)));
            if (r, c) != (0, 0) {
                assert_eq!(tab.value(r, c), CellValue::Blank);
                assert!(tab.cell(r, c).unwrap().text.is_empty());
            }
        }
        assert_eq!(part(&package.encode(&start)?, FILE)?, part(&raw, FILE)?);
        let result = calculate(&doc)?;
        assert_eq!(result.spill(at(sheet, 0, 0)), Some(area(sheet, 0, 2, 2)));
        let bytes = package.encode(&result)?;
        let xml = part(&bytes, FILE)?;
        for token in [
            r#"t:formula="q:={1;2|3;4}""#,
            r#"xml:id="EOC1""#,
            r#"xml:id="EOC2""#,
            "<text:p>00123</text:p>",
        ] {
            assert!(xml.contains(token), "{token}");
        }
        let (saved, reopened) = Package::open(&bytes)?;
        let fresh = reopened.snapshot()?;
        let sheet = fresh.model().order()[0];
        let recalculated = calculate(&reopened)?;
        for (r, c, n) in [(0, 0, 1.), (0, 1, 2.), (1, 0, 3.), (1, 1, 4.)] {
            cache(&fresh, at(sheet, r, c), Some(Value::Number(n)));
            assert_eq!(
                recalculated.confirmed_result(at(sheet, r, c)),
                Some(&Value::Number(n))
            );
        }
        assert_eq!(part(&saved.encode(&recalculated)?, FILE)?, xml);
    }
    Ok(())
}

fn sequence(format: FileFormat, mirror: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let sheet = base.model().order()[0];
    doc.edit(base.version(), |tx| {
        edit::set_value(tx, at(sheet, 0, 1), CellValue::Number(2.))?;
        edit::set_value(
            tx,
            at(sheet, 0, 3),
            CellValue::Formula("=SEQUENCE(B1,2,10,2)".into()),
        )?;
        edit::set_number_format(tx, at(sheet, 1, 4), Some("0.00".into()))?;
        edit::set_value(tx, at(sheet, 3, 4), CellValue::Text("00123".into()))?;
        if mirror {
            edit::set_value(tx, at(sheet, 0, 6), CellValue::Formula("=D1#".into()))?;
            edit::set_value(tx, at(sheet, 0, 9), CellValue::Formula("=SUM(G1#)".into()))?;
        }
        Ok(())
    })?;
    let ready = calculate(doc)?;
    assert_eq!(ready.spill(at(sheet, 0, 3)), Some(area(sheet, 3, 2, 2)));
    assert_eq!(
        ready.confirmed_result(at(sheet, 1, 4)),
        Some(&Value::Number(16.))
    );
    session.encode(&ready, SaveTarget::NewFile)
}

#[test]
fn dynamic_owner_and_spill_reference_expand_shrink_and_keep_style_and_neighbor() -> Result<()> {
    for format in versions() {
        let mut bytes = sequence(format, true)?;
        for (rows, next) in [(2, 3), (3, 1), (1, 2), (2, 2)] {
            let xml = part(&bytes, FILE)?;
            assert!(xml.contains("COM.MICROSOFT.SEQUENCE("));
            assert!(xml.contains("COM.MICROSOFT.ANCHORARRAY("));
            let (package, doc) = Package::open(&bytes)?;
            let start = doc.snapshot()?;
            let sheet = start.model().order()[0];
            let tab = table(start.model(), sheet)?;
            assert_eq!(tab.formula(0, 3), Some("=SEQUENCE(B1,2,10,2)"));
            assert_eq!(tab.formula(0, 6), Some("=D1#"));
            assert_eq!(tab.formula(0, 9), Some("=SUM(G1#)"));
            assert_eq!(tab.formula_regions().len(), 2);
            assert_eq!(tab.value(3, 4), CellValue::Text("00123".into()));
            assert_eq!(tab.number_format(1, 4), Some("0.00"));
            let sum = match rows {
                1 => 22.,
                2 => 52.,
                3 => 90.,
                _ => unreachable!(),
            };
            cache(&start, at(sheet, 0, 9), Some(Value::Number(sum)));
            for first in [3, 6] {
                let matrix = tab.formula_region(0, first).unwrap();
                assert_eq!(matrix.kind, FormulaKind::Dynamic);
                assert_eq!(matrix.range(sheet), area(sheet, first, rows, 2));
                for r in 0..3 {
                    for col in 0..2 {
                        let value =
                            (r < rows).then_some(Value::Number(f64::from(10 + 4 * r + 2 * col)));
                        let cell = at(sheet, r, first + col);
                        cache(&start, cell, value);
                        if (r, col) != (0, 0) {
                            assert_eq!(tab.value(r, first + col), CellValue::Blank);
                        }
                    }
                }
            }
            if rows != next {
                doc.edit(start.version(), |tx| {
                    edit::set_value(tx, at(sheet, 0, 1), CellValue::Number(f64::from(next)))
                })?;
            }
            let current = calculate(&doc)?;
            assert_eq!(
                current.spill(at(sheet, 0, 3)),
                Some(area(sheet, 3, next, 2))
            );
            assert_eq!(
                current.spill(at(sheet, 0, 6)),
                Some(area(sheet, 6, next, 2))
            );
            bytes = package.encode(&current)?;
        }
    }
    Ok(())
}

#[test]
fn blocked_dynamic_results_clear_only_former_members_and_resume_after_the_obstacle_is_removed()
-> Result<()> {
    for format in versions() {
        let bytes = sequence(format, false)?;
        let (package, doc) = Package::open(&bytes)?;
        let start = doc.snapshot()?;
        let sheet = start.model().order()[0];
        doc.edit(start.version(), |tx| {
            edit::set_value(tx, at(sheet, 0, 1), CellValue::Number(3.))?;
            edit::set_value(tx, at(sheet, 2, 4), CellValue::Text("1000".into()))
        })?;
        let blocked = calculate(&doc)?;
        let error = Value::Error("#SPILL!".into());
        assert_eq!(blocked.confirmed_result(at(sheet, 0, 3)), Some(&error));
        assert_eq!(blocked.spill(at(sheet, 0, 3)), None);
        let output = package.encode(&blocked);
        if matches!(format, Ods(OdfVersion::V1_2 | OdfVersion::V1_3)) {
            assert_eq!(output, Err(Error::Unrepresentable));
            assert_eq!(doc.snapshot()?.version(), blocked.version());
            assert_eq!(part(&package.encode(&start)?, FILE)?, part(&bytes, FILE)?);
            continue;
        }
        let output = output?;
        assert!(part(&output, FILE)?.contains(r##"error="#SPILL!""##));
        let (file, new) = Package::open(&output)?;
        let fresh = new.snapshot()?;
        let sheet = fresh.model().order()[0];
        let tab = table(fresh.model(), sheet)?;
        assert_eq!(tab.value(2, 4), CellValue::Text("1000".into()));
        assert_eq!(tab.formula_kind(0, 3), Some(&FormulaKind::Dynamic));
        assert_eq!(tab.formula_regions()[0].range(sheet), area(sheet, 3, 1, 1));
        cache(&fresh, at(sheet, 0, 3), Some(error));
        cache(&fresh, at(sheet, 1, 4), None);
        new.edit(fresh.version(), |tx| {
            edit::set_value(tx, at(sheet, 2, 4), CellValue::Blank)
        })?;
        let ready = calculate(&new)?;
        assert_eq!(
            ready.confirmed_result(at(sheet, 2, 4)),
            Some(&Value::Number(20.))
        );
        let (_, reopened) = Package::open(&file.encode(&ready)?)?;
        let final_state = reopened.snapshot()?;
        let sheet = final_state.model().order()[0];
        cache(&final_state, at(sheet, 2, 4), Some(Value::Number(20.)));
        assert_eq!(
            table(final_state.model(), sheet)?.value(3, 4),
            CellValue::Text("00123".into())
        );
    }
    Ok(())
}

#[test]
fn whole_legacy_array_edits_clear_outdated_values_and_never_erase_cell_formats() -> Result<()> {
    for format in versions() {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        let sheet = base.model().order()[0];
        let range = area(sheet, 0, 2, 2);
        doc.edit(base.version(), |tx| {
            edit::set_number_format(tx, at(sheet, 1, 1), Some("0.00".into()))?;
            edit::set_array_formula(tx, range, "={1,2;3,4}")
        })?;
        let fresh = calculate(doc)?;
        assert_eq!(fresh.spill(at(sheet, 0, 0)), Some(range));
        let saved = session.encode(&fresh, SaveTarget::NewFile)?;
        let (file, reopened) = Package::open(&saved)?;
        let initial = reopened.snapshot()?;
        let sheet = initial.model().order()[0];
        let range = area(sheet, 0, 2, 2);
        cache(&initial, at(sheet, 1, 1), Some(Value::Number(4.)));
        assert!(
            reopened
                .edit(initial.version(), |tx| {
                    edit::set_value(tx, at(sheet, 1, 1), CellValue::Number(8.))
                })
                .is_err()
        );
        assert_eq!(reopened.snapshot()?.version(), initial.version());
        let replaced = reopened.edit(initial.version(), |tx| {
            edit::set_array_formula(tx, range, "={5,6;7,8}")
        })?;
        let (_, uncalculated) = Package::open(&file.encode(&replaced)?)?;
        let pending = uncalculated.snapshot()?;
        let id = pending.model().order()[0];
        assert_eq!(
            table(pending.model(), id)?.formula(0, 0),
            Some("={5,6;7,8}")
        );
        for r in 0..2 {
            for c in 0..2 {
                cache(&pending, at(id, r, c), None);
            }
        }
        let updated = calculate(&reopened)?;
        assert_eq!(
            updated.confirmed_result(at(sheet, 1, 1)),
            Some(&Value::Number(8.))
        );
        let (file, reloaded) = Package::open(&file.encode(&updated)?)?;
        let updated = reloaded.snapshot()?;
        let sheet = updated.model().order()[0];
        let cleared = reloaded.edit(updated.version(), |tx| {
            edit::clear_array_formula(tx, area(sheet, 0, 2, 2))
        })?;
        let bytes = file.encode(&cleared)?;
        assert!(!part(&bytes, FILE)?.contains("number-matrix-"));
        let (_, empty) = Package::open(&bytes)?;
        let clean = empty.snapshot()?;
        let sheet = clean.model().order()[0];
        let tab = table(clean.model(), sheet)?;
        assert!(tab.formula_regions().is_empty());
        assert_eq!(tab.number_format(1, 1), Some("0.00"));
        for r in 0..2 {
            for c in 0..2 {
                cache(&clean, at(sheet, r, c), None);
                assert_eq!(tab.value(r, c), CellValue::Blank);
            }
        }
    }
    Ok(())
}

#[test]
fn unsupported_matrix_members_stay_protected_and_malformed_extents_are_not_reinterpreted()
-> Result<()> {
    let anchor = format!(
        r#"<table:table-cell xmlns:q="{OF}" table:formula="q:={{1;2}}" table:number-matrix-rows-spanned="1" table:number-matrix-columns-spanned="2"/>"#
    );
    let row = |cells: &str| format!("<table:table-row>{cells}</table:table-row>");
    for format in versions() {
        let cells = format!(
            r#"{anchor}<table:table-cell office:value-type="float" office:value="2"><text:p><text:span>2</text:span></text:p></table:table-cell>"#
        );
        let original = input(format, &row(&cells))?;
        let (package, doc) = Package::open(&original)?;
        let base = doc.snapshot()?;
        let sheet = base.model().order()[0];
        assert!(table(base.model(), sheet)?.formula_regions().is_empty());
        assert!(
            doc.edit(base.version(), |tx| edit::set_value(
                tx,
                at(sheet, 0, 1),
                CellValue::Blank
            ))
            .is_err()
        );
        assert_eq!(part(&package.encode(&base)?, FILE)?, part(&original, FILE)?);
        for (bad, expected) in [
            (
                anchor.replace(r#"rows-spanned="1""#, r#"rows-spanned="0""#),
                Error::InvalidXml,
            ),
            (
                anchor.replace(r#"columns-spanned="2""#, r#"columns-spanned="16385""#),
                Error::Limit,
            ),
            (format!("{anchor}{anchor}"), Error::InvalidPackage),
        ] {
            assert_eq!(
                Package::open(&input(format, &row(&bad))?).err(),
                Some(expected)
            );
        }
    }
    Ok(())
}
