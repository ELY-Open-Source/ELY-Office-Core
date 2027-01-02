//! Rows and columns that come and go, against what Excel made of the same workbooks in tests/fixtures/tracks.
#[path = "support/workbook.rs"]
mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use eoc::model::{CellLook, CellValue, Model, Table};
use eoc::table::{
    edit::{Axis, Resize, resize},
    workbook,
};
use support::{open, parts, save, text};

fn file(name: &str) -> Vec<u8> {
    let folder: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tracks");
    std::fs::read(folder.join(format!("{name}.xlsx"))).unwrap()
}

/// Everything a cell shows, by address.
fn cells(model: &Model, table: &Table) -> BTreeMap<(u32, u32), String> {
    let plain = CellLook::default();
    let mut found = BTreeMap::new();
    for row in 0..60 {
        for column in 0..80 {
            let grid = table.grid().unwrap();
            let value = match table.value(row, column) {
                CellValue::Formula(text) => text,
                other => format!("{other:?}"),
            };
            let look = grid.look(row, column).unwrap_or(&plain);
            let text = format!(
                "{value} {:?} {} {} {look:?}",
                table.number_format(row, column).unwrap_or("General"),
                grid.is_bold(row, column),
                grid.is_wrapped(row, column),
            );
            found.insert((row, column), text);
        }
    }
    assert!(!model.order().is_empty());
    found
}

/// The rows that the file calls higher for a line above or below. Excel believes that.
fn lines(bytes: &[u8]) -> Vec<(u32, [bool; 2])> {
    let files = parts(bytes);
    let doc = roxmltree::Document::parse(text(&files, "xl/worksheets/sheet1.xml")).unwrap();
    let rows = doc.descendants().filter(|n| n.tag_name().name() == "row");
    let all = rows.map(|row| {
        let sides = ["thickTop", "thickBot"].map(|key| row.attribute(key) == Some("1"));
        (row.attribute("r").unwrap().parse().unwrap(), sides)
    });
    all.filter(|(_, sides)| sides.contains(&true)).collect()
}

type Spans = Vec<(Range<u32>, Option<u64>, bool)>;
type Groups = Vec<(Range<u32>, bool)>;

/// Sizes, hidden tracks and outline levels, track by track. A row without a height gets the one that
/// Excel fits to the lines at its edges.
fn tracks(table: &Table) -> [(Spans, Groups); 2] {
    let mut grid = table.grid().unwrap().clone();
    for (rows, count) in grid.line_room() {
        for row in rows {
            if grid.rows.own_size(row).is_none() {
                // The default row of these files has 14 points, and a pixel of their screen has half a point.
                let size = 14 * 12_700 + u64::from(count) * 6350;
                grid.rows.set_size(row..row + 1, Some(size)).unwrap();
            }
        }
    }
    [&grid.rows, &grid.columns].map(|tracks| {
        let own: BTreeMap<u32, u64> = tracks
            .sizes()
            .flat_map(|(range, size)| range.map(move |at| (at, size)))
            .collect();
        let sizes = (0..60)
            .map(|at| (at..at + 1, own.get(&at).copied(), tracks.is_hidden(at)))
            .collect();
        (sizes, tracks.groups().collect())
    })
}

/// The area of every rule, with its first formula.
fn rules(table: &Table) -> BTreeSet<String> {
    let rules = table.annotations().rules.iter();
    rules
        .map(|rule| {
            let area = rule.range;
            format!(
                "{:?} {} {} {} {} {:?}",
                rule.kind,
                area.first_row,
                area.first_column,
                area.row_count,
                area.column_count,
                rule.formulas
            )
        })
        .collect()
}

fn merged(table: &Table) -> Vec<((u32, u32), (u32, u32))> {
    table
        .merged_cells()
        .map(|(at, cell)| (at, (cell.row_span, cell.column_span)))
        .collect()
}

#[test]
fn rows_and_columns_come_and_go_as_in_excel() {
    use Axis::{Columns, Rows};
    use Resize::{Delete, Insert};
    let cases = [
        ("rows-after-5", "base", Rows, 5, 2, Insert),
        ("rows-after-7", "base", Rows, 7, 1, Insert),
        ("rows-after-9", "base", Rows, 9, 1, Insert),
        ("rows-after-11", "base", Rows, 11, 1, Insert),
        ("rows-after-12", "base", Rows, 12, 1, Insert),
        ("rows-before-5", "base", Rows, 4, 1, Insert),
        ("rows-before-6", "base", Rows, 5, 1, Insert),
        ("rows-first", "base", Rows, 0, 1, Insert),
        ("columns-after-d", "base", Columns, 4, 2, Insert),
        ("columns-after-f", "base", Columns, 6, 1, Insert),
        ("columns-after-h", "base", Columns, 8, 1, Insert),
        ("columns-before-d", "base", Columns, 3, 1, Insert),
        ("columns-first", "base", Columns, 0, 1, Insert),
        ("gone-merge-first", "base", Rows, 4, 1, Delete),
        ("gone-merge-second", "base", Rows, 5, 1, Delete),
        ("gone-merge-tall", "base", Rows, 9, 2, Delete),
        ("gone-merge-all", "base", Rows, 4, 2, Delete),
        ("gone-merge-column", "base", Columns, 11, 1, Delete),
        ("gone-merge-wide", "base", Columns, 14, 1, Delete),
        ("borders-rows", "borders", Rows, 5, 2, Insert),
        ("borders-columns", "borders", Columns, 5, 2, Insert),
    ];
    let mut wrong = Vec::new();
    for (name, source, axis, at, count, how) in cases {
        let (edited, bytes) = save(&file(source), |tx| {
            let id = tx.model().order()[0];
            resize(tx, id, axis, at, count, how)
        });
        let excel = open(&file(name));
        let (ours, theirs) = (lines(&bytes), lines(&file(name)));
        if ours != theirs {
            wrong.push(format!("{name} lines: {ours:?} / {theirs:?}"));
        }
        let wanted = workbook::table(excel.model(), excel.model().order()[0]).unwrap();
        let saved = open(&bytes);
        for (place, state) in [("model", &edited), ("file", &saved)] {
            let model = state.model();
            let table = workbook::table(model, model.order()[0]).unwrap();
            let (left, right) = (cells(model, table), cells(excel.model(), wanted));
            for (at, text) in left {
                if right[&at] != text {
                    wrong.push(format!("{name} {place} {at:?}: {text} / {}", right[&at]));
                }
            }
            if tracks(table) != tracks(wanted) {
                let (ours, theirs) = (tracks(table), tracks(wanted));
                wrong.push(format!("{name} {place} tracks: {ours:?} / {theirs:?}"));
            }
            if rules(table) != rules(wanted) {
                let (ours, theirs) = (rules(table), rules(wanted));
                wrong.push(format!("{name} {place} rules: {ours:?} / {theirs:?}"));
            }
            if merged(table) != merged(wanted) {
                let (ours, theirs) = (merged(table), merged(wanted));
                wrong.push(format!("{name} {place} merged: {ours:?} / {theirs:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
