use eoc_model::{
    BorderLine, CellBorders, CellLook, CellRange, EditTarget, ModelError, Object, TableError,
    Transaction, WorksheetGrid,
};

use super::error;
use crate::workbook::table;

/// `None` keeps the present lines and `Some(None)` removes them.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct BorderEdit {
    pub left: Option<Option<BorderLine>>,
    pub top: Option<Option<BorderLine>>,
    pub right: Option<Option<BorderLine>>,
    pub bottom: Option<Option<BorderLine>>,
    /// Lines between the columns of the range.
    pub inner_columns: Option<Option<BorderLine>>,
    /// Lines between the rows of the range.
    pub inner_rows: Option<Option<BorderLine>>,
    pub down: Option<Option<BorderLine>>,
    pub up: Option<Option<BorderLine>>,
}

impl BorderEdit {
    /// The same line around the range and between its cells.
    pub fn all(line: Option<BorderLine>) -> Self {
        Self {
            inner_columns: Some(line),
            inner_rows: Some(line),
            ..Self::outline(line)
        }
    }

    pub fn outline(line: Option<BorderLine>) -> Self {
        Self {
            left: Some(line),
            top: Some(line),
            right: Some(line),
            bottom: Some(line),
            ..Self::default()
        }
    }
}

fn change(
    tx: &mut Transaction<'_>,
    range: CellRange,
    apply: impl FnOnce(&mut WorksheetGrid) -> Result<(), TableError>,
) -> Result<(), ModelError> {
    let sheet = table(tx.model(), range.table)?;
    if !range.fits(sheet) {
        return Err(ModelError::InvalidRange(range));
    }
    tx.model()
        .check_edit_target(EditTarget::Object(range.table))?;
    let mut next = sheet.clone();
    let anchored = sheet.grid().is_some_and(|grid| grid.anchor_borders);
    // Outlines are edited on the outer cells, then return to where this worksheet keeps them.
    *next.grid_mut() = sheet.with_anchor_borders(false).map_err(error)?.0;
    apply(next.grid_mut()).map_err(error)?;
    if anchored {
        *next.grid_mut() = next.with_anchor_borders(true).map_err(error)?.0;
    }
    if next.grid() == Some(sheet.grid().unwrap_or(&WorksheetGrid::default())) {
        return Ok(());
    }
    tx.replace(range.table, Object::Table(next))
}

/// Change the fill, borders or alignment of every cell in the range.
pub fn update_look(
    tx: &mut Transaction<'_>,
    range: CellRange,
    apply: impl FnMut(&mut CellLook),
) -> Result<(), ModelError> {
    change(tx, range, |grid| {
        grid.update_look(
            range.first_row..range.first_row + range.row_count,
            range.first_column..range.first_column + range.column_count,
            apply,
        )
    })
}

/// Draw or remove lines. The facing line of an outside neighbor is removed, so the result shows.
pub fn set_borders(
    tx: &mut Transaction<'_>,
    range: CellRange,
    edit: BorderEdit,
) -> Result<(), ModelError> {
    change(tx, range, |grid| {
        let (top, left) = (range.first_row, range.first_column);
        let (bottom, right) = (top + range.row_count, left + range.column_count);
        let mut put =
            |rows: [u32; 2],
             columns: [u32; 2],
             line: Option<Option<BorderLine>>,
             side: fn(&mut CellBorders) -> &mut Option<BorderLine>| {
                let Some(line) = line else { return Ok(()) };
                if rows[0] >= rows[1] || columns[0] >= columns[1] {
                    return Ok(());
                }
                grid.update_look(rows[0]..rows[1], columns[0]..columns[1], |look| {
                    *side(&mut look.borders) = line;
                })
            };
        let (rows, columns) = ([top, bottom], [left, right]);
        put(rows, [left, right - 1], edit.inner_columns, |b| {
            &mut b.right
        })?;
        put(rows, [left + 1, right], edit.inner_columns, |b| &mut b.left)?;
        put([top, bottom - 1], columns, edit.inner_rows, |b| {
            &mut b.bottom
        })?;
        put([top + 1, bottom], columns, edit.inner_rows, |b| &mut b.top)?;
        put(rows, [left, left + 1], edit.left, |b| &mut b.left)?;
        put(rows, [right - 1, right], edit.right, |b| &mut b.right)?;
        put([top, top + 1], columns, edit.top, |b| &mut b.top)?;
        put([bottom - 1, bottom], columns, edit.bottom, |b| {
            &mut b.bottom
        })?;
        let clear = |line: Option<Option<BorderLine>>| line.map(|_| None);
        if left > 0 {
            put(rows, [left - 1, left], clear(edit.left), |b| &mut b.right)?;
        }
        if top > 0 {
            put([top - 1, top], columns, clear(edit.top), |b| &mut b.bottom)?;
        }
        put(rows, columns, edit.down, |b| &mut b.down)?;
        put(rows, columns, edit.up, |b| &mut b.up)?;
        for (rows, columns, line, side) in [
            (
                rows,
                [right, right + 1],
                edit.right,
                (|b| &mut b.left) as fn(&mut CellBorders) -> &mut Option<BorderLine>,
            ),
            ([bottom, bottom + 1], columns, edit.bottom, |b| &mut b.top),
        ] {
            // Beyond the last track there is no neighbor to clear.
            if line.is_some()
                && grid
                    .looks_in(rows[0]..rows[1], columns[0]..columns[1])
                    .iter()
                    .any(|(_, _, look)| look.is_some())
            {
                grid.update_look(rows[0]..rows[1], columns[0]..columns[1], |look| {
                    *side(&mut look.borders) = None;
                })?;
            }
        }
        Ok(())
    })
}
