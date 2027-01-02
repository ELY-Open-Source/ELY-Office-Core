//! Stored results of formulas after rows, columns and cells moved, in workbooks written by Excel.
#[path = "support/workbook.rs"]
mod support;

use eoc::model::{CellAddress, CellKind, CellValue, ModelError, Transaction};
use eoc::table::{
    edit::{Axis, Resize, resize},
    workbook,
};
use support::{open, parts, save, sheet, text};

const CHART: &[u8] = include_bytes!("../../../tests/fixtures/tabs/chart.xlsx");

type Edit = fn(&mut Transaction<'_>) -> Result<(), ModelError>;

/// Column C holds =B*2. Every result in the file has to fit the value beside it or be marked for a calculation.
#[test]
fn a_formula_never_shows_the_result_of_the_cell_that_was_there_before() {
    let edits: [(&str, Edit); 3] = [
        ("insert", |tx| {
            let id = sheet(tx.model(), "Data");
            resize(tx, id, Axis::Rows, 0, 2, Resize::Insert)
        }),
        ("delete", |tx| {
            let id = sheet(tx.model(), "Data");
            resize(tx, id, Axis::Rows, 1, 1, Resize::Delete)
        }),
        ("column", |tx| {
            let id = sheet(tx.model(), "Data");
            resize(tx, id, Axis::Columns, 1, 1, Resize::Insert)
        }),
    ];
    for (name, edit) in edits {
        let (_, saved) = save(CHART, edit);
        let files = parts(&saved);
        let recalculates = text(&files, "xl/workbook.xml").contains(r#"fullCalcOnLoad="1""#);
        let after = open(&saved);
        let model = after.model();
        let id = sheet(model, "Data");
        let table = workbook::table(model, id).unwrap();
        let mut stale = Vec::new();
        for (row, column) in table.indexed_cells(CellKind::Formula) {
            let at = CellAddress {
                table: id,
                row,
                column,
            };
            let CellValue::Number(input) = table.value(row, column - 1) else {
                panic!("{name} {row}")
            };
            let shown = model.formula_cache(at).cloned();
            if shown.is_some_and(|v| v != eoc::model::CalculatedValue::Number(input * 2.0)) {
                stale.push(at);
            }
        }
        assert!(stale.is_empty() || recalculates, "{name}: {stale:?}");
    }
}
