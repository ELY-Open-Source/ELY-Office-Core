use eoc_model::{
    BorderLine, CellAddress, CellBorders, CellLook, CellRange, EditTarget, Format, ModelError,
    Object, Script, Strike, TableError, TextFormat, Transaction, Underline, WorksheetGrid,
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

/// Change the font of every cell in the range. Single characters with another font change as well.
pub fn set_font(
    tx: &mut Transaction<'_>,
    range: CellRange,
    font: &Format,
) -> Result<(), ModelError> {
    let stored = Format {
        font_family: font.font_family.clone(),
        font_size_hundredths_pt: font.font_size_hundredths_pt,
        bold: font.bold,
        italic: font.italic,
        color_rgb: font.color_rgb,
        script: font.script,
        underline: font.underline,
        strike: font.strike,
        ..Format::default()
    };
    if stored != *font {
        return Err(ModelError::InvalidLocation);
    }
    let default = tx.model().default_format().clone();
    // A cell stores only what differs from the workbook.
    fn apply<T: PartialEq + Clone>(slot: &mut Option<T>, new: &Option<T>, base: &Option<T>) {
        if new.is_some() {
            *slot = new.clone().filter(|value| base.as_ref() != Some(value));
        }
    }
    let (rows, columns) = (
        range.first_row..range.first_row + range.row_count,
        range.first_column..range.first_column + range.column_count,
    );
    change(tx, range, |grid| {
        if let Some(bold) = font.bold {
            grid.set_bold(rows.clone(), columns.clone(), bold)?;
        }
        grid.update_look(rows.clone(), columns.clone(), |look| {
            let own = &mut look.font;
            let plain = (
                default.italic.or(Some(false)),
                default.color_rgb.or(Some([0; 3])),
                default.script.or(Some(Script::Baseline)),
            );
            apply(
                &mut own.font_family,
                &font.font_family,
                &default.font_family,
            );
            apply(
                &mut own.font_size_hundredths_pt,
                &font.font_size_hundredths_pt,
                &default.font_size_hundredths_pt,
            );
            apply(&mut own.italic, &font.italic, &plain.0);
            apply(&mut own.color_rgb, &font.color_rgb, &plain.1);
            apply(&mut own.script, &font.script, &plain.2);
            let lines = (
                default.underline.or(Some(Underline::None)),
                default.strike.or(Some(Strike::None)),
            );
            apply(&mut own.underline, &font.underline, &lines.0);
            apply(&mut own.strike, &font.strike, &lines.1);
        })?;
        if font.font_size_hundredths_pt.is_some() || font.font_family.is_some() {
            grid.rows.refit(rows.clone())?;
        }
        Ok(())
    })?;
    let sheet = table(tx.model(), range.table)?;
    let rich: Vec<_> = sheet
        .occupied(rows, columns)
        .filter(|&(r, c)| !sheet.rich_text(r, c).is_empty())
        .collect();
    if rich.is_empty() {
        return Ok(());
    }
    let mut next = sheet.clone();
    for (r, c) in rich {
        let mut runs = sheet.rich_text(r, c).to_vec();
        for run in &mut runs {
            run.format.overlay(font);
        }
        next.set_rich_text(r, c, runs).map_err(error)?;
    }
    tx.replace(range.table, Object::Table(next))
}

/// Give single characters of a text cell their own fonts. No runs return to the font of the cell.
pub fn set_rich_text(
    tx: &mut Transaction<'_>,
    cell: CellAddress,
    runs: Vec<TextFormat>,
) -> Result<(), ModelError> {
    tx.model().check_edit_target(EditTarget::Cell(cell))?;
    let mut next = table(tx.model(), cell.table)?.clone();
    next.set_rich_text(cell.row, cell.column, runs)
        .map_err(error)?;
    tx.replace(cell.table, Object::Table(next))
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
