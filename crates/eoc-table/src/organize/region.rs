//! The block of filled cells around a cell, which Excel selects, sorts and filters as a whole.
use std::ops::Range;

use eoc_model::{CalculatedValue, CellAddress, CellRange, ModelError, Snapshot};

use crate::workbook::table;

/// Grows from the cell while a filled cell touches the block, also at a corner. Formulas and spilled
/// results count as filled, formats alone do not.
pub fn region(snapshot: &Snapshot, cell: CellAddress) -> Result<CellRange, ModelError> {
    let sheet = table(snapshot.model(), cell.table)?;
    if cell.row >= sheet.rows() || cell.column >= sheet.columns() {
        return Err(ModelError::InvalidCell(cell));
    }
    let filled = |rows: Range<u32>, columns: Range<u32>| {
        let stored = sheet.occupied(rows.clone(), columns.clone()).next();
        let mut results = snapshot.results_in(cell.table, rows, columns);
        stored.is_some() || results.any(|(_, value)| *value != CalculatedValue::Blank)
    };
    let (mut rows, mut columns) = (cell.row..cell.row + 1, cell.column..cell.column + 1);
    loop {
        let before = (rows.clone(), columns.clone());
        let around =
            |span: &Range<u32>, limit: u32| span.start.saturating_sub(1)..(span.end + 1).min(limit);
        let wide = around(&columns, sheet.columns());
        while rows.start > 0 && filled(rows.start - 1..rows.start, wide.clone()) {
            rows.start -= 1;
        }
        while rows.end < sheet.rows() && filled(rows.end..rows.end + 1, wide.clone()) {
            rows.end += 1;
        }
        let high = around(&rows, sheet.rows());
        while columns.start > 0 && filled(high.clone(), columns.start - 1..columns.start) {
            columns.start -= 1;
        }
        while columns.end < sheet.columns() && filled(high.clone(), columns.end..columns.end + 1) {
            columns.end += 1;
        }
        if before == (rows.clone(), columns.clone()) {
            break;
        }
    }
    Ok(CellRange {
        table: cell.table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    })
}
