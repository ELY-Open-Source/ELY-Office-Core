//! Filters without a cell in the report, as slicers and timelines set them. Totals are those of Excel 16.0.20625.
use super::*;
use eoc::model::{
    CalculatedValue, CellAddress as Address, CellHorizontal, CellPoint, CellRange, CellValue,
    DiagnosticKind, PivotAxis, PivotDates, PivotField, PivotFunction, PivotItem, PivotLayout,
    PivotMeasure,
};
use eoc::table::slicers::insert_for_pivot;
use eoc::table::{edit, pivot, workbook};

const FILE: &[u8] = include_bytes!("../../../../tests/fixtures/objects/pivot_slicer.xlsx");
const REPORT: &str = "xl/pivotTables/pivotTable1.xml";
const DEFINITION: &str = "xl/pivotCache/pivotCacheDefinition1.xml";
const ITEMS: &str = r#"<s v="North"/><s v="South"/><s v="East"/><s v="West"/>"#;
const HALF_YEAR: PivotDates = PivotDates {
    field: 2,
    first: 45_292,
    last: 45_473,
};

fn text(value: &str) -> PivotItem {
    PivotItem::try_from(CalculatedValue::Text(value.into())).unwrap()
}

fn anchor(snapshot: &Snapshot) -> Address {
    Address {
        table: snapshot.model().sheet_by_name("Report").unwrap(),
        row: 2,
        column: 0,
    }
}

fn shown(snapshot: &Snapshot) -> Result<Vec<(String, f64)>> {
    let at = anchor(snapshot);
    let output = pivot::get(snapshot, at).unwrap().output;
    let sheet = workbook::table(snapshot.model(), at.table)?;
    Ok((output.first_row + 1..output.first_row + output.row_count)
        .map(
            |row| match (sheet.value(row, at.column), sheet.value(row, at.column + 1)) {
                (CellValue::Text(label), CellValue::Number(n)) => (label, n),
                other => panic!("row {row}: {other:?}"),
            },
        )
        .collect())
}

fn lines(expected: &[(&str, f64)]) -> Vec<(String, f64)> {
    expected.iter().map(|&(s, n)| (s.to_owned(), n)).collect()
}

#[test]
fn a_report_with_a_slicer_and_a_timeline_loads_changes_and_saves_as_a_pivot() -> Result<()> {
    let mut session = Session::default();
    let id = session.open_bytes(FILE)?;
    let document = session.document(id)?;
    let start = document.snapshot()?;
    let at = anchor(&start);
    let layout = pivot::get(&start, at).unwrap().layout.clone();
    assert_eq!(layout.dates, [HALF_YEAR]);
    assert_eq!([layout.filters[0].field, layout.filters[1].field], [0, 2]);
    let kept = ["North", "South", "West"].map(text);
    assert_eq!(layout.filters[0].include.as_deref(), Some(&kept[..]));
    assert_eq!(layout.filters[1].include, None);
    let both = lines(&[("Ink", 80.), ("Pen", 30.), ("Grand Total", 110.)]);
    assert_eq!(shown(&start)?, both);
    // West has sales only outside the half year. Excel looks for that at a refresh and dims it once.
    let start = pivot::refresh(document, &start, at).unwrap();
    assert_eq!(shown(&start)?, both);
    assert_eq!(pivot::get(&start, at).unwrap().layout, layout);
    let same = pivot::refresh(document, &start, at).unwrap();
    assert_eq!(same.version(), start.version());

    let mut region = layout.clone();
    region.dates.clear();
    let wide = pivot::update(document, &start, region.clone()).unwrap();
    let without_east = [("Cap", 70.), ("Ink", 160.), ("Pen", 30.)];
    let total = [("Grand Total", 260.)];
    assert_eq!(shown(&wide)?, lines(&[&without_east[..], &total].concat()));
    let saved = session.encode(&wide, SaveTarget::NewFile)?;
    assert!(!part(&saved, REPORT)?.contains("<filters"));
    assert!(part(&saved, REPORT)?.contains(r#"<item h="1""#));
    // The slicer names its items by number, and a timeline needs dates even without a selection.
    let cache = part(&saved, DEFINITION)?;
    assert!(cache.contains(ITEMS) && cache.contains(r#"<d v="2024-08-01T00:00:00"/>"#));
    let document = session.document(id)?;
    region.filters[0].include = None;
    let all = pivot::update(document, &wide, region).unwrap();
    assert_eq!(shown(&all)?.last(), Some(&("Grand Total".to_owned(), 360.)));
    let back = document.undo(all.version())?;
    assert_eq!(pivot::get(&back, at).unwrap().layout.dates, []);
    let back = document.undo(back.version())?;
    assert_eq!(pivot::get(&back, at).unwrap().layout, layout);
    assert_eq!(shown(&back)?, both);

    let mut quarter = layout;
    quarter.dates[0].first = 45_383;
    quarter.filters[0].include.as_mut().unwrap().reverse();
    let next = pivot::update(document, &back, quarter.clone()).unwrap();
    assert_eq!(shown(&next)?, lines(&[("Ink", 50.), ("Grand Total", 50.)]));
    let saved = session.encode(&next, SaveTarget::NewFile)?;
    // The cells the report left keep no value, and like Excel no alignment of its labels.
    let sheet = part(&saved, "xl/worksheets/sheet1.xml")?;
    assert!(sheet.contains(r#"<c r="A5" s="3""#));
    let left = sheet.split("<c ").find(|c| c.starts_with(r#"r="A6""#));
    let left = left.unwrap_or_default();
    assert!(!left.contains("<v") && !left.contains("t="), "{left}");
    let report = part(&saved, REPORT)?;
    assert!(report.contains(r#"type="dateBetween" evalOrder="-1" id="2" name="Date""#));
    assert!(report.contains(r#"val="45383""#) && report.contains(r#"useWholeDay="1""#));
    let cache = part(&saved, DEFINITION)?;
    assert!(cache.contains(ITEMS), "{cache}");
    assert!(cache.contains(r#"<d v="2024-01-01T00:00:00"/>"#), "{cache}");
    for kept in ["dataSourceClean", "lastRefreshFeature", "1904673563"] {
        assert!(cache.contains(kept), "{kept}");
    }
    let mut other = Session::default();
    let id = other.open_bytes(&saved)?;
    let reopened = other.document(id)?.snapshot()?;
    let again = anchor(&reopened);
    let read = &pivot::get(&reopened, again).unwrap().layout;
    assert_eq!(read.dates, quarter.dates);
    assert_eq!(read.filters[0].include.as_deref(), Some(&kept[..]));
    assert_eq!(shown(&reopened)?, shown(&next)?);
    let table = workbook::table(reopened.model(), again.table)?;
    let alignment = |row| {
        let look = table.grid().and_then(|grid| grid.look(row, 0));
        let own = look.map(|look| look.alignment).unwrap_or_default();
        (own.horizontal, own.indent_emu)
    };
    assert_eq!(alignment(4), (CellHorizontal::Left, 0));
    assert_eq!(alignment(5), (CellHorizontal::General, 0), "{left}");
    Ok(())
}

#[test]
fn a_new_report_keeps_both_filters_and_a_moved_field_its_selection() -> Result<()> {
    let mut session = Session::default();
    let id = session.create(Xlsx(Transitional))?;
    let document = session.document(id)?;
    let blank = document.snapshot()?;
    let source = blank.model().order()[0];
    let filled = document.edit(blank.version(), |tx| {
        workbook::add_sheet(tx, "Report")?;
        for (column, name) in ["Region", "Date", "Amount"].into_iter().enumerate() {
            let at = Address {
                table: source,
                row: 0,
                column: column as u32,
            };
            edit::set_value(tx, at, CellValue::Text(name.into()))?;
        }
        // The last moment of a day still belongs to it, and a text is no date.
        let rows = [
            ("North", CellValue::Number(45_291.75), 1.),
            ("North", CellValue::Number(45_292.), 2.),
            ("South", CellValue::Number(45_300.75), 4.),
            ("South", CellValue::Number(45_301.), 8.),
            ("North", CellValue::Text("late".into()), 16.),
            ("North", CellValue::Blank, 32.),
            ("East", CellValue::Number(45_295.), 64.),
        ];
        for (row, (region, date, amount)) in (1..).zip(rows) {
            let values = [
                CellValue::Text(region.into()),
                date,
                CellValue::Number(amount),
            ];
            for (column, value) in (0..).zip(values) {
                let at = Address {
                    table: source,
                    row,
                    column,
                };
                edit::set_value(tx, at, value)?;
            }
        }
        Ok(())
    })?;
    let at = anchor(&filled);
    let mut layout = PivotLayout::new(
        "Totals",
        CellRange {
            table: source,
            first_row: 0,
            first_column: 0,
            row_count: 8,
            column_count: 3,
        },
        at,
    );
    layout
        .values
        .push(PivotMeasure::new(2, PivotFunction::Sum, "Sum"));
    let dates = PivotDates {
        field: 1,
        first: 45_292,
        last: 45_300,
    };
    layout.dates.push(dates);
    // Excel needs the items of the field, so it has to be listed.
    assert!(layout.validate().is_err());
    layout.filters.push(PivotField::new(1));
    // The order they are given in does not matter.
    let mut region = PivotField::new(0);
    region.include = Some(vec![text("North"), text("South")]);
    layout.filters.push(region);
    layout.validate().unwrap();
    let created = pivot::create(document, &filled, layout.clone()).unwrap();
    let sheet = workbook::table(created.model(), at.table)?;
    assert_eq!(sheet.value(3, 0), CellValue::Number(6.));
    // Off the axes Excel applies a selection only while a slicer holds the field.
    let corner = |row, column| CellPoint {
        row,
        column,
        offset: [0, 0],
    };
    let corners = [corner(2, 5), corner(14, 8)];
    let held = insert_for_pivot(document, &created, (at.table, corners), at, "Region")?;
    let saved = session.encode(&held, SaveTarget::NewFile)?;
    let mut other = Session::default();
    let id = other.open_bytes(&saved)?;
    let reopened = other.document(id)?.snapshot()?;
    assert!(
        !reopened
            .model()
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::UnsupportedObject)
    );
    layout.filters.reverse();
    let read = &pivot::get(&reopened, anchor(&reopened)).unwrap().layout;
    assert_eq!(read.filters, layout.filters);
    // No timeline can hold a column with a text in it, so the days do not count any more.
    assert_eq!(read.dates, []);

    let include = layout.filters[0].include.clone();
    layout.place(0, PivotAxis::Rows, 0).unwrap();
    assert_eq!(layout.rows[0].include, include);
    assert_eq!(layout.filters.len(), 1);
    layout.dates.push(dates);
    assert!(layout.validate().is_err());
    Ok(())
}

#[test]
fn other_conditions_on_dates_keep_the_report_as_it_is() -> Result<()> {
    let good = part(FILE, REPORT)?;
    for (from, to) in [
        (r#"useWholeDay="1""#, r#"useWholeDay="0""#),
        ("dateBetween", "dateNotBetween"),
        (r#"and="1""#, r#"and="0""#),
        (r#"val="45292""#, r#"val="45292.5""#),
        ("lessThanOrEqual", "lessThan"),
        (r#"evalOrder="-1""#, r#"evalOrder="-1" stringValue1="A""#),
    ] {
        let bad = good.replacen(from, to, 1);
        assert_ne!(bad, good, "{from}");
        let bytes = with_parts(FILE, &[(REPORT, bad.as_bytes())])?;
        let mut session = Session::default();
        let id = session.open_bytes(&bytes)?;
        let snapshot = session.document(id)?.snapshot()?;
        assert!(pivot::get(&snapshot, anchor(&snapshot)).is_err(), "{to}");
        let mut issues = snapshot.model().diagnostics();
        assert!(issues.any(|d| d.kind == DiagnosticKind::UnsupportedObject));
    }
    Ok(())
}
