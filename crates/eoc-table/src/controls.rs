//! Objects that change the data of a worksheet when they are clicked.
use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, EditTarget, ModelError, Object, Snapshot,
    Transaction,
};

mod edit;
mod look;
mod press;
pub use edit::{change, insert, remove};
pub(crate) use edit::{check_copy, copied, forget, regroup, uses};
pub(crate) use look::{look, press_at};
pub use press::{Press, press, shown};

use crate::edit as cells;
use crate::workbook::table;

/// Largest range that one command fills with check boxes.
const MAX_BOXES: u64 = 1 << 20;

/// The state of the check box in a cell. Blank cells, text, numbers and errors show no box.
pub fn check_box(snapshot: &Snapshot, cell: CellAddress) -> Result<Option<bool>, ModelError> {
    let sheet = table(snapshot.model(), cell.table)?;
    let boxed = sheet
        .grid()
        .and_then(|grid| grid.look(cell.row, cell.column))
        .is_some_and(|look| look.check_box);
    if !boxed {
        return Ok(None);
    }
    Ok(match sheet.value(cell.row, cell.column) {
        CellValue::Boolean(value) => Some(value),
        CellValue::Formula(_) | CellValue::Blank => {
            let result = snapshot
                .result(cell)
                .or_else(|| snapshot.model().formula_cache(cell));
            match result {
                Some(CalculatedValue::Boolean(value)) => Some(*value),
                _ => None,
            }
        }
        _ => None,
    })
}

/// Turns the check box of a cell over. A box that shows a formula cannot be clicked.
pub fn toggle_check_box(tx: &mut Transaction<'_>, cell: CellAddress) -> Result<(), ModelError> {
    let sheet = table(tx.model(), cell.table)?;
    let look = sheet
        .grid()
        .and_then(|grid| grid.look(cell.row, cell.column));
    let CellValue::Boolean(value) = sheet.value(cell.row, cell.column) else {
        return Err(ModelError::InvalidCell(cell));
    };
    if !look.is_some_and(|look| look.check_box) {
        return Err(ModelError::InvalidCell(cell));
    }
    cells::set_value(tx, cell, CellValue::Boolean(!value))
}

/// Gives every cell of the range a check box. Empty cells become FALSE and other values stay.
pub fn insert_check_boxes(tx: &mut Transaction<'_>, range: CellRange) -> Result<(), ModelError> {
    if u64::from(range.row_count) * u64::from(range.column_count) > MAX_BOXES {
        return Err(ModelError::ResourceLimit);
    }
    cells::update_look(tx, range, |look| look.check_box = true)?;
    let mut sheet = table(tx.model(), range.table)?.clone();
    for row in range.first_row..range.first_row + range.row_count {
        for column in range.first_column..range.first_column + range.column_count {
            if sheet.value(row, column) != CellValue::Blank
                || !sheet.is_anchor(row, column)
                || sheet.formula_region(row, column).is_some()
            {
                continue;
            }
            let cell = CellAddress {
                table: range.table,
                row,
                column,
            };
            tx.model().check_edit_target(EditTarget::Cell(cell))?;
            cells::set_cell(tx.model(), &mut sheet, cell, CellValue::Boolean(false))?;
        }
    }
    tx.replace(range.table, Object::Table(sheet))
}

/// Removes the check boxes and keeps the values, which then show as TRUE and FALSE.
pub fn remove_check_boxes(tx: &mut Transaction<'_>, range: CellRange) -> Result<(), ModelError> {
    cells::update_look(tx, range, |look| look.check_box = false)
}
