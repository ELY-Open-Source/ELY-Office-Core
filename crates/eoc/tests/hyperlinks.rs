//! Hyperlinks follow their cells the way Excel 16.0.20625 moves them.
#[path = "support/workbook.rs"]
mod support;

use eoc::model::{CellAddress, CellRange, CellValue, Model, ModelError, ObjectId, Transaction};
use eoc::table::{
    edit::{Axis, Resize, merge, resize, set_value},
    remap, workbook,
};
use support::{open, parts, save, sheet, text};

/// On Data, A12 leads to an address and A13 to Data!B2.
const RICH: &[u8] = include_bytes!("../../../tests/fixtures/tabs/rich.xlsx");
const OUT: &str = "https://example.invalid/";

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

/// First row, first column and target of each link, by place.
fn links(model: &Model, name: &str) -> Vec<(u32, u32, String)> {
    let table = workbook::table(model, sheet(model, name)).unwrap();
    let mut found: Vec<_> = table
        .links()
        .iter()
        .map(|link| {
            let target = link.address.as_deref().or(link.location.as_deref());
            (
                link.rows.start,
                link.columns.start,
                target.unwrap().to_owned(),
            )
        })
        .collect();
    found.sort();
    found
}

fn check(
    edit: impl FnOnce(&mut Transaction<'_>, ObjectId, ObjectId) -> Result<(), ModelError>,
    data: &[(u32, u32, &str)],
    report: &[(u32, u32, &str)],
) -> Vec<u8> {
    let (after, saved) = save(RICH, |tx| {
        let (data, report) = (sheet(tx.model(), "Data"), sheet(tx.model(), "Report"));
        edit(tx, data, report)
    });
    let loaded = open(&saved);
    for model in [after.model(), loaded.model()] {
        for (name, wanted) in [("Data", data), ("Report", report)] {
            let wanted: Vec<_> = wanted
                .iter()
                .map(|(row, column, target)| (*row, *column, (*target).to_owned()))
                .collect();
            assert_eq!(links(model, name), wanted, "{name}");
        }
    }
    saved
}

const PLACE: &str = "Data!B2";

#[test]
fn links_move_with_rows_and_go_with_a_deleted_one() {
    check(
        |tx, data, _| {
            resize(tx, data, Axis::Rows, 2, 3, Resize::Insert)?;
            resize(tx, data, Axis::Columns, 0, 1, Resize::Insert)
        },
        &[(14, 1, OUT), (15, 1, PLACE)],
        &[],
    );
    let saved = check(
        |tx, data, _| resize(tx, data, Axis::Rows, 11, 1, Resize::Delete),
        &[(11, 0, PLACE)],
        &[],
    );
    let files = parts(&saved);
    let grid = text(&files, "xl/worksheets/sheet1.xml");
    assert_eq!(grid.matches("<hyperlink ").count(), 1);
}

#[test]
fn links_stay_when_rows_and_columns_come_and_go_behind_them() {
    for how in [Resize::Insert, Resize::Delete] {
        for (axis, at) in [(Axis::Rows, 20), (Axis::Columns, 5)] {
            check(
                |tx, data, _| resize(tx, data, axis, at, 1, how),
                &[(11, 0, OUT), (12, 0, PLACE)],
                &[],
            );
        }
    }
}

#[test]
fn a_merged_area_loses_its_link_with_its_first_row_only() {
    let merged = |tx: &mut Transaction<'_>, data, row| {
        merge(tx, area(data, 12..14, 0..2))?;
        resize(tx, data, Axis::Rows, row, 1, Resize::Delete)
    };
    check(|tx, data, _| merged(tx, data, 12), &[(11, 0, OUT)], &[]);
    check(
        |tx, data, _| merged(tx, data, 13),
        &[(11, 0, OUT), (12, 0, PLACE)],
        &[],
    );
}

#[test]
fn copied_and_cut_cells_take_their_links_along() {
    let saved = check(
        |tx, data, report| {
            let source = area(data, 11..13, 0..1);
            remap::copy_range(tx, source, at(data, 30, 4))?;
            remap::copy_range(tx, source, at(report, 9, 1))
        },
        &[(11, 0, OUT), (12, 0, PLACE), (30, 4, OUT), (31, 4, PLACE)],
        &[(9, 1, OUT), (10, 1, PLACE)],
    );
    let files = parts(&saved);
    let links = text(&files, "xl/worksheets/_rels/sheet2.xml.rels");
    assert!(links.contains(r#"TargetMode="External""#));
    check(
        |tx, data, report| {
            remap::move_range(tx, area(data, 11..13, 0..2), at(report, 9, 1)).map(drop)
        },
        &[],
        &[(9, 1, OUT), (10, 1, PLACE)],
    );
}

#[test]
fn links_go_to_a_sheet_that_the_file_does_not_have_yet() {
    let (_, saved) = save(RICH, |tx| {
        let data = sheet(tx.model(), "Data");
        let new = workbook::add_sheet(tx, "New")?;
        let copy = workbook::copy_sheet(tx, data, "Copy")?;
        remap::copy_range(tx, area(data, 11..13, 0..1), at(copy, 30, 4))?;
        remap::move_range(tx, area(data, 11..13, 0..1), at(new, 1, 1)).map(drop)
    });
    let loaded = open(&saved);
    let wanted = |list: &[(u32, u32, &str)]| -> Vec<_> {
        let list = list.iter();
        list.map(|&(row, column, target)| (row, column, target.to_owned()))
            .collect()
    };
    assert_eq!(links(loaded.model(), "Data"), []);
    assert_eq!(
        links(loaded.model(), "New"),
        wanted(&[(1, 1, OUT), (2, 1, PLACE)])
    );
    assert_eq!(
        links(loaded.model(), "Copy"),
        wanted(&[(11, 0, OUT), (12, 0, PLACE), (30, 4, OUT), (31, 4, PLACE)])
    );
}

#[test]
fn a_cell_that_is_replaced_or_emptied_loses_its_link() {
    check(
        |tx, data, _| {
            remap::copy_range(tx, area(data, 0..1, 0..1), at(data, 11, 0))?;
            set_value(tx, at(data, 12, 0), CellValue::Blank)
        },
        &[],
        &[],
    );
    check(
        |tx, data, _| set_value(tx, at(data, 11, 0), CellValue::Text("Another text".into())),
        &[(11, 0, OUT), (12, 0, PLACE)],
        &[],
    );
}

#[test]
fn sorted_rows_and_copied_sheets_keep_their_links() {
    check(
        |tx, data, _| {
            let keys = [remap::SortKey {
                column: 0,
                descending: true,
            }];
            remap::sort_rows(tx, area(data, 11..13, 0..1), &keys).map(drop)
        },
        // "Link" comes before "Inside" from Z to A, as it did already.
        &[(11, 0, OUT), (12, 0, PLACE)],
        &[],
    );
    check(
        |tx, data, _| {
            let keys = [remap::SortKey {
                column: 0,
                descending: false,
            }];
            remap::sort_rows(tx, area(data, 11..13, 0..1), &keys).map(drop)
        },
        &[(11, 0, PLACE), (12, 0, OUT)],
        &[],
    );
    let (_, saved) = save(RICH, |tx| {
        let data = sheet(tx.model(), "Data");
        let copy = workbook::copy_sheet(tx, data, "Copy")?;
        resize(tx, copy, Axis::Rows, 0, 1, Resize::Insert)
    });
    let loaded = open(&saved);
    assert_eq!(
        links(loaded.model(), "Copy"),
        [(12, 0, OUT.into()), (13, 0, PLACE.into())]
    );
    assert_eq!(links(loaded.model(), "Data").len(), 2);
}
