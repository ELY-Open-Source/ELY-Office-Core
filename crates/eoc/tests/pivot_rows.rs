//! Plain pivot reports have the rows and columns that Excel 16.0.20625 gives them at a refresh, so that it
//! writes over no cell beside them. The files of tight/ are from an older EOC, without these rows.
use std::path::Path;

use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, ObjectId, PivotAxis, PivotField,
    PivotFunction, PivotItem, PivotLayout, PivotMeasure, Snapshot,
};
use eoc::table::{edit, pivot, workbook};
use eoc::{Conformance::Transitional, FileFormat, OdfVersion, SaveTarget, Session};

/// Row fields, column fields and values of a report without filters, then its rows and columns in Excel.
const SIZES: [(&str, u32, u32); 26] = [
    ("001", 2, 1),
    ("002", 3, 2),
    ("010", 2, 4),
    ("011", 3, 5),
    ("012", 4, 8),
    ("020", 3, 10),
    ("021", 4, 11),
    ("022", 5, 20),
    ("100", 5, 1),
    ("101", 5, 2),
    ("102", 6, 3),
    ("110", 6, 5),
    ("111", 6, 5),
    ("112", 7, 9),
    ("120", 7, 11),
    ("121", 7, 11),
    ("122", 8, 21),
    ("200", 11, 2),
    ("201", 11, 3),
    ("202", 12, 4),
    ("210", 12, 6),
    ("211", 12, 6),
    ("212", 13, 10),
    ("220", 13, 12),
    ("221", 13, 12),
    ("222", 14, 22),
];

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn text(s: &str) -> CellValue {
    CellValue::Text(s.into())
}

/// Three items in each field. The report comes to the second column, so that cells fit on every side.
fn source(document: &Document) -> (Snapshot, ObjectId, ObjectId) {
    let start = document.snapshot().unwrap();
    let data = start.model().order()[0];
    let mut out = None;
    let state = document.edit(start.version(), |tx| {
        let names = ["R1", "R2", "C1", "C2", "P1", "P2", "P3", "Units", "Price"];
        for (column, name) in (0..).zip(names) {
            edit::set_value(tx, at(data, 0, column), text(name))?;
            for n in 0..18 {
                let value = match column {
                    7 | 8 => CellValue::Number(f64::from(n * (column - 6) + 1)),
                    _ => text(["Pen", "Ink", "Cap"][((n * (column + 1) + n / 3) % 3) as usize]),
                };
                edit::set_value(tx, at(data, n + 1, column), value)?;
            }
        }
        out = Some(workbook::add_sheet(tx, "Report")?);
        Ok(())
    });
    (state.unwrap(), data, out.unwrap())
}

fn layout(shape: &str, filters: u32, data: ObjectId, anchor: CellAddress) -> PivotLayout {
    let counts: Vec<_> = shape.bytes().map(|digit| u32::from(digit - b'0')).collect();
    let range = CellRange {
        table: data,
        first_row: 0,
        first_column: 0,
        row_count: 19,
        column_count: 9,
    };
    let mut layout = PivotLayout::new("One", range, anchor);
    for (count, first, axis) in [
        (counts[0], 0, PivotAxis::Rows),
        (counts[1], 2, PivotAxis::Columns),
        (filters, 4, PivotAxis::Pages),
    ] {
        for place in 0..count {
            layout.place(first + place, axis, place as usize).unwrap();
        }
    }
    let item = |s: &str| PivotItem::try_from(CalculatedValue::Text(s.into())).unwrap();
    if let Some(page) = layout.pages.get_mut(1) {
        page.include = Some(vec![item("Ink")]);
    }
    if let Some(page) = layout.pages.get_mut(2) {
        page.include = Some(vec![item("Ink"), item("Pen")]);
    }
    let values = [(7, "Sum"), (8, "Cost")]
        .into_iter()
        .take(counts[2] as usize);
    layout.values = values
        .map(|(field, name)| PivotMeasure::new(field, PivotFunction::Sum, name))
        .collect();
    layout
}

fn output(state: &Snapshot, sheet: ObjectId) -> CellRange {
    workbook::table(state.model(), sheet).unwrap().pivots()[0].output
}

/// The cells directly around a range.
fn around(range: CellRange) -> Vec<(u32, u32)> {
    let (bottom, right) = (
        range.first_row + range.row_count,
        range.first_column + range.column_count,
    );
    let rows = range.first_row.saturating_sub(1)..=bottom;
    let cells =
        rows.flat_map(|row| (range.first_column - 1..=right).map(move |column| (row, column)));
    let inside = |&(row, column): &(u32, u32)| {
        (range.first_row..bottom).contains(&row) && (range.first_column..right).contains(&column)
    };
    cells.filter(|cell| !inside(cell)).collect()
}

fn fill(document: &Document, state: &Snapshot, sheet: ObjectId, cells: &[(u32, u32)]) -> Snapshot {
    let edited = document.edit(state.version(), |tx| {
        let mut cells = cells.iter();
        cells.try_for_each(|&(row, column)| {
            edit::set_value(tx, at(sheet, row, column), text("stay"))
        })
    });
    edited.unwrap()
}

fn kept(state: &Snapshot, sheet: ObjectId, cells: &[(u32, u32)]) -> bool {
    let table = workbook::table(state.model(), sheet).unwrap();
    cells
        .iter()
        .all(|&(row, column)| table.value(row, column) == text("stay"))
}

#[test]
fn a_plain_report_takes_the_rows_of_excel_and_leaves_the_cells_around_it() {
    for (shape, rows, columns) in SIZES {
        for filters in 0..4 {
            for first in [0, 3] {
                let case = format!("{shape} {filters} {first}");
                let mut session = Session::default();
                let id = session.create(FileFormat::Xlsx(Transitional)).unwrap();
                let document = session.document(id).unwrap();
                let (state, data, sheet) = source(document);
                let layout = layout(shape, filters, data, at(sheet, first, 1));
                let made = pivot::create(document, &state, layout.clone()).unwrap();
                let own = output(&made, sheet);
                if filters == 0 {
                    assert_eq!((own.row_count, own.column_count), (rows, columns), "{case}");
                }
                let ring = around(own);
                let full = fill(document, &made, sheet, &ring);
                let changed = document.edit(full.version(), |tx| {
                    edit::set_value(tx, at(data, 1, 7), CellValue::Number(50.))
                });
                let next = pivot::refresh(document, &changed.unwrap(), layout.anchor).unwrap();
                assert_eq!(output(&next, sheet), own, "{case}");
                assert!(kept(&next, sheet, &ring), "{case}");
                let saved = session.encode(&next, SaveTarget::NewFile).unwrap();
                let mut other = Session::default();
                let id = other.open_bytes(&saved).unwrap();
                let document = other.document(id).unwrap();
                let read = document.snapshot().unwrap();
                let sheet = read.model().sheet_by_name("Report").unwrap();
                assert_eq!(output(&read, sheet).first_row, own.first_row, "{case}");
                assert_eq!(output(&read, sheet).row_count, own.row_count, "{case}");
                let table = workbook::table(read.model(), sheet).unwrap();
                assert!(!table.pivots()[0].layout.tight, "{case}");
                let anchor = table.pivots()[0].layout.anchor;
                let next = pivot::refresh(document, &read, anchor).unwrap();
                assert!(kept(&next, sheet, &ring), "{case} saved");
            }
        }
    }
}

#[test]
fn a_plain_report_keeps_its_rows_in_an_ods_file() {
    for shape in [
        "100", "101", "102", "110", "111", "112", "011", "012", "212",
    ] {
        let filters = if shape.ends_with('0') { 0..1 } else { 0..2 };
        for filters in filters {
            let case = format!("{shape} {filters}");
            let mut session = Session::default();
            let id = session.create(FileFormat::Ods(OdfVersion::V1_4)).unwrap();
            let document = session.document(id).unwrap();
            let (state, data, sheet) = source(document);
            let mut layout = layout(shape, filters, data, at(sheet, 3, 1));
            // This format names one item of each filter, whose field is also a value.
            if filters > 0 {
                let mut page = PivotField::new(7);
                page.include = Some(vec![PivotItem::number(1.).unwrap()]);
                layout.pages = vec![page];
            }
            let made = pivot::create(document, &state, layout.clone()).unwrap();
            let own = output(&made, sheet);
            let ring = around(own);
            let full = fill(document, &made, sheet, &ring);
            let saved = session.encode(&full, SaveTarget::NewFile);
            let saved = saved.unwrap_or_else(|error| panic!("{case}: {error:?}"));
            let mut other = Session::default();
            let id = other.open_bytes(&saved).unwrap();
            let document = other.document(id).unwrap();
            let read = document.snapshot().unwrap();
            let sheet = read.model().sheet_by_name("Report").unwrap();
            let table = workbook::table(read.model(), sheet).unwrap();
            assert_eq!(table.pivots().len(), 1, "{case}");
            assert!(!table.pivots()[0].layout.tight, "{case}");
            let anchor = table.pivots()[0].layout.anchor;
            let next = pivot::refresh(document, &read, anchor).unwrap();
            assert_eq!(output(&next, sheet).row_count, own.row_count, "{case}");
            assert!(kept(&next, sheet, &ring), "{case}");
        }
    }
}

#[test]
fn a_report_of_an_older_file_grows_or_names_the_cell_in_its_way() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pivots/tight");
    for (name, more) in [("filter_two_values", 2), ("filter_first_row", 1)] {
        let mut session = Session::default();
        let bytes = std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap();
        let id = session.open_bytes(&bytes).unwrap();
        let document = session.document(id).unwrap();
        let start = document.snapshot().unwrap();
        let sheet = start.model().sheet_by_name("Report").unwrap();
        let table = workbook::table(start.model(), sheet).unwrap();
        assert!(table.pivots()[0].layout.tight, "{name}");
        let (own, anchor) = (output(&start, sheet), table.pivots()[0].layout.anchor);
        let ring = around(own);
        assert!(kept(&start, sheet, &ring), "{name}");
        let below = own.first_row + own.row_count;
        let refused = pivot::refresh(document, &start, anchor).err().unwrap();
        let pivot::Error::Conflict(cell) = refused else {
            panic!("{name}: {refused:?}");
        };
        assert_eq!((cell.table, cell.row), (sheet, below), "{name}");
        // Another name of the source changes the file, but not the report.
        let data = start.model().sheet_by_name("Data").unwrap();
        let renamed = document.edit(start.version(), |tx| {
            workbook::rename_sheet(tx, data, "Lines")
        });
        let saved = session
            .encode(&renamed.unwrap(), SaveTarget::NewFile)
            .unwrap();
        let mut other = Session::default();
        let id = other.open_bytes(&saved).unwrap();
        let document = other.document(id).unwrap();
        let read = document.snapshot().unwrap();
        let sheet = read.model().sheet_by_name("Report").unwrap();
        assert_eq!(output(&read, sheet).row_count, own.row_count, "{name}");
        assert!(kept(&read, sheet, &ring), "{name}");
        let (free, rest): (Vec<_>, Vec<_>) = ring.iter().partition(|(row, _)| *row >= below);
        let empty = document.edit(read.version(), |tx| {
            let mut cells = free.iter();
            cells.try_for_each(|&(row, column)| {
                edit::set_value(tx, at(sheet, row, column), CellValue::Blank)
            })
        });
        let next = pivot::refresh(document, &empty.unwrap(), anchor_on(anchor, sheet)).unwrap();
        assert_eq!(
            output(&next, sheet).row_count,
            own.row_count + more,
            "{name}"
        );
        assert!(kept(&next, sheet, &rest), "{name}");
    }
}

fn anchor_on(anchor: CellAddress, table: ObjectId) -> CellAddress {
    CellAddress { table, ..anchor }
}
