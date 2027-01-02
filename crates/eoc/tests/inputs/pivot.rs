use super::*;
use eoc::model::{
    CalculatedValue as Value, CellAddress as Address, CellRange, CellValue, DiagnosticKind,
    PivotField, PivotFunction, PivotGroup, PivotItem, PivotLayout, PivotMeasure, PivotPeriod,
};
use eoc::table::{
    edit,
    pivot::{self, Status},
    workbook,
};

const REPORT: &str = "xl/pivotTables/pivotTable1.xml";
const DEFINITION: &str = "xl/pivotCache/pivotCacheDefinition1.xml";
const RECORDS: &str = "xl/pivotCache/pivotCacheRecords1.xml";

fn addr(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn labels(value: &str) -> Value {
    Value::Text(value.into())
}

fn member(value: Value) -> PivotItem {
    PivotItem::try_from(value).unwrap()
}

fn measure(field: u32, function: PivotFunction, name: &str) -> PivotMeasure {
    PivotMeasure::new(field, function, name)
}

fn ids(snapshot: &Snapshot) -> (ObjectId, Address) {
    let source = snapshot.model().sheet_by_name("Sheet1").unwrap();
    let report = snapshot.model().sheet_by_name("Pivot").unwrap();
    (source, addr(report, 0, 0))
}

fn source(class: Conformance, grouped: bool, second: bool) -> Result<Vec<u8>> {
    let mut session = Session::default();
    let id = session.create(Xlsx(class))?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let base = doc.edit(blank.version(), |tx| {
        workbook::add_sheet(tx, "Pivot")?;
        for (i, name) in ["K", "Q", "N", "S", "E", "D"].into_iter().enumerate() {
            edit::set_value(tx, addr(sheet, 0, i as u32), CellValue::Text(name.into()))?;
        }
        for (i, (key, q, n, s, e, date)) in [
            (
                "A",
                2.,
                25000.,
                true,
                CellValue::Error("#REF!".into()),
                45292.,
            ),
            ("B", 3., 12000., false, CellValue::Blank, 45323.),
            ("A", 1., 8000., true, CellValue::Text(String::new()), 45352.),
        ]
        .into_iter()
        .enumerate()
        {
            for (c, value) in [
                CellValue::Text(key.into()),
                CellValue::Number(q),
                CellValue::Number(n),
                CellValue::Boolean(s),
                e,
                CellValue::Number(date),
            ]
            .into_iter()
            .enumerate()
            {
                edit::set_value(tx, addr(sheet, i as u32 + 1, c as u32), value)?;
            }
        }
        Ok(())
    })?;
    let (_, anchor) = ids(&base);
    let mut layout = PivotLayout::new(
        "Pivot",
        CellRange {
            table: sheet,
            first_row: 0,
            first_column: 0,
            row_count: 4,
            column_count: 6,
        },
        anchor,
    );
    layout.rows.push(PivotField::new(0));
    layout.values.push(measure(2, PivotFunction::Sum, "N"));
    if grouped {
        let mut quantity = PivotField::new(1);
        quantity.group = Some(PivotGroup::numbers(1., 5., 2.)?);
        layout.columns.push(quantity);
        let mut page = PivotField::new(3);
        page.include = Some(vec![member(Value::Boolean(true))]);
        layout.pages.push(page);
        layout
            .values
            .push(measure(2, PivotFunction::CountNumbers, "C"));
        layout.grand_total_caption = Some("N".into());
    }
    let created = pivot::create(doc, &base, layout.clone()).unwrap();
    let ready = if second {
        layout.name = "Pivot2".into();
        layout.anchor.column = 9;
        pivot::create(doc, &created, layout).unwrap()
    } else {
        created
    };
    session.encode(&ready, SaveTarget::NewFile)
}

fn reopened(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    Ok(session.document(id)?.snapshot()?)
}

/// Excel 16.0.20625 stores RowGrand, the total column at the right, as colGrandTotals.
#[test]
fn the_total_column_and_the_total_row_are_stored_under_the_names_excel_gives_them() -> Result<()> {
    for (column, row, stored) in [
        (false, true, r#"rowGrandTotals="1" colGrandTotals="0""#),
        (true, false, r#"rowGrandTotals="0" colGrandTotals="1""#),
    ] {
        let mut session = Session::default();
        let id = session.open_bytes(&source(Transitional, true, false)?)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let (_, anchor) = ids(&start);
        let mut layout = pivot::get(&start, anchor).unwrap().layout.clone();
        layout.row_grand_totals = column;
        layout.column_grand_totals = row;
        let next = pivot::update(doc, &start, layout).unwrap();
        let output = pivot::get(&next, anchor).unwrap().output;
        let saved = session.encode(&next, SaveTarget::NewFile)?;
        assert!(part(&saved, REPORT)?.contains(stored));
        let again = reopened(&saved)?;
        let read = pivot::get(&again, ids(&again).1).unwrap();
        assert_eq!(read.layout.row_grand_totals, column);
        assert_eq!(read.layout.column_grand_totals, row);
        assert_eq!(read.output.column_count, output.column_count);
    }
    Ok(())
}

#[test]
fn native_cache_and_sheet_output_remain_stale_until_refresh_and_delete_removes_the_owned_parts()
-> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = source(class, false, false)?;
        let definition = part(&bytes, DEFINITION)?;
        let records = part(&bytes, RECORDS)?;
        assert!(definition.contains(r#"sheet="Sheet1" ref="A1:F4""#));
        assert!(records.contains(r##"<e v="#REF!"/>"##));
        assert!(records.contains("<m/>") && records.contains(r#"<s v=""/>"#));
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let (source, anchor) = ids(&start);
        let original = pivot::get(&start, anchor).unwrap();
        assert_eq!(original.layout.source.table, source);
        assert_eq!(original.cache.len(), 3);
        assert_eq!(
            original.cache.value(0, 4),
            Some(Value::Error("#REF!".into()))
        );
        assert_eq!(original.cache.value(1, 4), Some(Value::Blank));
        assert_eq!(original.cache.value(2, 4), Some(labels("")));
        assert_eq!(original.cache.value(0, 3), Some(Value::Boolean(true)));
        assert_eq!(pivot::status(&start, anchor), Ok(Status::Current));
        let changed = doc.edit(start.version(), |tx| {
            edit::set_value(tx, addr(source, 1, 2), CellValue::Number(37500.))
        })?;
        assert_eq!(
            pivot::status(&changed, anchor),
            Ok(Status::SourceChanged(addr(source, 1, 2)))
        );
        let stale = session.encode(&changed, SaveTarget::NewFile)?;
        assert_eq!(part(&stale, RECORDS)?, records);
        assert_eq!(part(&stale, DEFINITION)?, definition);
        let reopened_stale = reopened(&stale)?;
        let (other, at) = ids(&reopened_stale);
        assert_eq!(
            pivot::status(&reopened_stale, at),
            Ok(Status::SourceChanged(addr(other, 1, 2)))
        );
        assert_eq!(
            workbook::table(reopened_stale.model(), at.table)?.value(1, 1),
            CellValue::Number(33000.)
        );
        let refreshed = pivot::refresh(doc, &changed, anchor).unwrap();
        let fresh = session.encode(&refreshed, SaveTarget::NewFile)?;
        let current = reopened(&fresh)?;
        let (_, at) = ids(&current);
        assert_eq!(pivot::status(&current, at), Ok(Status::Current));
        assert_eq!(
            pivot::get(&current, at).unwrap().cache.value(0, 2),
            Some(Value::Number(37500.))
        );
        for (row, n) in [(1, 45500.), (2, 12000.), (3, 57500.)] {
            assert_eq!(
                workbook::table(current.model(), at.table)?.value(row, 1),
                CellValue::Number(n)
            );
        }
        let removed = pivot::delete(doc, &refreshed, anchor).unwrap();
        let erased = session.encode(&removed, SaveTarget::NewFile)?;
        for path in [REPORT, RECORDS, DEFINITION] {
            assert!(part(&erased, path).is_err(), "{path}");
        }
        assert!(!part(&erased, "xl/workbook.xml")?.contains("<pivotCache"));
        let deleted = reopened(&erased)?;
        let (source, at) = ids(&deleted);
        assert!(
            workbook::table(deleted.model(), at.table)?
                .pivots()
                .is_empty()
        );
        assert_eq!(
            workbook::table(deleted.model(), source)?.value(1, 2),
            CellValue::Number(37500.)
        );
        let undone = doc.undo(removed.version())?;
        let restored = reopened(&session.encode(&undone, SaveTarget::NewFile)?)?;
        let (_, at) = ids(&restored);
        assert_eq!(pivot::status(&restored, at), Ok(Status::Current));
    }
    Ok(())
}

#[test]
fn pages_multivalue_column_totals_and_discrete_and_calendar_groups_round_trip() -> Result<()> {
    for class in [Strict, Transitional] {
        let bytes = source(class, true, false)?;
        let xml = part(&bytes, REPORT)?;
        assert!(xml.contains(r#"<field x="-2"/>"#));
        // Excel refuses a report filter with a current item that also has a list of chosen ones.
        assert!(xml.contains(r#"<pageField fld="3" hier="-1" item="0"/>"#));
        assert!(!xml.contains("multipleItemSelectionAllowed") && !xml.contains(r#" h="1""#));
        assert!(xml.contains(r#"<dataFields count="2""#));
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let doc = session.document(id)?;
        let start = doc.snapshot()?;
        let (_, anchor) = ids(&start);
        let pivot = pivot::get(&start, anchor).unwrap();
        assert_eq!(
            pivot.layout.columns[0].group,
            Some(PivotGroup::numbers(1., 5., 2.)?)
        );
        assert_eq!(
            pivot.layout.pages[0].include,
            Some(vec![member(Value::Boolean(true))])
        );
        let view = pivot::summarize(&pivot.layout, &pivot.cache).unwrap();
        assert_eq!(view.records, 2);
        assert_eq!(view.value(0, 0, 0), Some(&Value::Number(33000.)));
        assert_eq!(view.value(0, 0, 1), Some(&Value::Number(2.)));
        let mut layout = pivot.layout.clone();
        layout.pages.clear();
        layout.rows[0].group = Some(PivotGroup::Items(vec![(
            "AB".into(),
            vec![member(labels("A")), member(labels("B"))],
        )]));
        layout.rows[0].subtotal = true;
        layout.rows.push(PivotField::new(1));
        let mut dates = PivotField::new(5);
        dates.group = Some(PivotGroup::Date {
            period: PivotPeriod::Month,
            excel1904: false,
        });
        layout.columns = vec![dates];
        layout.move_value(0, 1)?;
        let modified = pivot::update(doc, &start, layout.clone()).unwrap();
        let encoded = session.encode(&modified, SaveTarget::NewFile)?;
        let definition = part(&encoded, DEFINITION)?;
        assert!(definition.contains("<discretePr ") && definition.contains(r#"groupBy="months""#));
        assert!(definition.contains(r#"<d v="2024-01-01T00:00:00"/>"#));
        let saved = reopened(&encoded)?;
        let (_, at) = ids(&saved);
        let final_table = pivot::get(&saved, at).unwrap();
        assert_eq!(final_table.layout.rows, layout.rows);
        assert_eq!(final_table.layout.columns, layout.columns);
        assert_eq!(final_table.layout.values, layout.values);
        let report = pivot::summarize(&final_table.layout, &final_table.cache).unwrap();
        assert_eq!(report.rows[3].kind, pivot::ItemKind::Subtotal);
        assert_eq!(report.value(3, 3, 0), Some(&Value::Number(3.)));
        assert_eq!(report.value(4, 3, 1), Some(&Value::Number(45000.)));
    }
    Ok(())
}

#[test]
fn invalid_shared_indexes_are_rejected_and_no_saved_records_require_explicit_refresh() -> Result<()>
{
    let bytes = source(Strict, false, false)?;
    let records = part(&bytes, RECORDS)?;
    let invalid = records.replacen(r#"<x v="0"/>"#, r#"<x v="99"/>"#, 1);
    assert_ne!(invalid, records);
    let broken = with_parts(&bytes, &[(RECORDS, invalid.as_bytes())])?;
    assert!(matches!(
        Session::default().open_bytes(&broken),
        Err(Error::InvalidXml)
    ));
    let definition = part(&bytes, DEFINITION)?.replace(r#"saveData="1""#, r#"saveData="0""#);
    let missing = with_parts(&bytes, &[(DEFINITION, definition.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&missing)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let (_, at) = ids(&start);
    assert_eq!(pivot::status(&start, at), Ok(Status::CacheUnavailable));
    let refresh = pivot::refresh(doc, &start, at).unwrap();
    let fresh = reopened(&session.encode(&refresh, SaveTarget::NewFile)?)?;
    let (_, at) = ids(&fresh);
    assert_eq!(pivot::status(&fresh, at), Ok(Status::Current));
    Ok(())
}

#[test]
fn opaque_report_extensions_survive_neighbor_edits_without_enabling_report_overwrite() -> Result<()>
{
    let bytes = source(Transitional, false, false)?;
    let report=part(&bytes,REPORT)?.replace("</pivotTableDefinition>",
        r#"<extLst><ext uri="urn:eoc:test"><x:Z xmlns:x="urn:eoc:test" v="1"/></ext></extLst></pivotTableDefinition>"#);
    let modified = with_parts(&bytes, &[(REPORT, report.as_bytes())])?;
    let mut session = Session::default();
    let id = session.open_bytes(&modified)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let (_, anchor) = ids(&before);
    assert!(matches!(
        pivot::get(&before, anchor),
        Err(pivot::Error::Kept { rules: false, .. })
    ));
    assert!(
        before
            .model()
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
    );
    assert!(
        doc.edit(before.version(), |tx| edit::set_value(
            tx,
            anchor,
            CellValue::Blank
        ))
        .is_err()
    );
    let outside = addr(anchor.table, 6, 6);
    let next = doc.edit(before.version(), |tx| {
        edit::set_value(tx, outside, CellValue::Text("001".into()))
    })?;
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, REPORT)?, report);
    assert_eq!(part(&saved, RECORDS)?, part(&modified, RECORDS)?);
    let fresh = reopened(&saved)?;
    let (_, at) = ids(&fresh);
    assert_eq!(
        workbook::table(fresh.model(), at.table)?.value(6, 6),
        CellValue::Text("001".into())
    );
    Ok(())
}

/// Excel 16.0.20625 updates every report on a cache when one is refreshed, see `source_shared.xlsx`.
#[test]
fn refreshing_one_of_two_reports_on_a_shared_cache_updates_both() -> Result<()> {
    const OTHER: &str = "xl/pivotTables/pivotTable2.xml";
    const REL: &str = "xl/pivotTables/_rels/pivotTable2.xml.rels";
    let bytes = source(Strict, false, true)?;
    let report = part(&bytes, OTHER)?.replace(r#"cacheId="2""#, r#"cacheId="1""#);
    let relations =
        part(&bytes, REL)?.replace("pivotCacheDefinition2.xml", "pivotCacheDefinition1.xml");
    let shared = with_parts(
        &bytes,
        &[(OTHER, report.as_bytes()), (REL, relations.as_bytes())],
    )?;
    let mut session = Session::default();
    let id = session.open_bytes(&shared)?;
    let doc = session.document(id)?;
    let before = doc.snapshot()?;
    let (sheet, a) = ids(&before);
    let b = addr(a.table, 0, 9);
    assert!(std::sync::Arc::ptr_eq(
        &pivot::get(&before, a).unwrap().cache,
        &pivot::get(&before, b).unwrap().cache
    ));
    let changed = doc.edit(before.version(), |tx| {
        edit::set_value(tx, addr(sheet, 1, 2), CellValue::Number(37500.))
    })?;
    let refreshed = pivot::refresh(doc, &changed, a).unwrap();
    let saved = session.encode(&refreshed, SaveTarget::NewFile)?;
    assert_eq!(part(&saved, REL)?, relations);
    assert_ne!(part(&saved, RECORDS)?, part(&shared, RECORDS)?);
    let state = reopened(&saved)?;
    let (_, a) = ids(&state);
    let b = addr(a.table, 0, 9);
    assert!(std::sync::Arc::ptr_eq(
        &pivot::get(&state, a).unwrap().cache,
        &pivot::get(&state, b).unwrap().cache
    ));
    let t = workbook::table(state.model(), a.table)?;
    for (at, column) in [(a, 1), (b, 10)] {
        assert_eq!(pivot::status(&state, at), Ok(Status::Current));
        assert_eq!(t.value(1, column), CellValue::Number(45500.));
    }
    Ok(())
}
