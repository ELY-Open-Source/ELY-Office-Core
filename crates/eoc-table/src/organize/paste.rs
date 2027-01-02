use super::*;
use crate::rules::carry::{Carry, Way, follow};
use crate::workbook::is_protected;
use eoc_model::WorksheetGrid;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Paste {
    Values,
    Formulas,
    Formats,
    ValuesAndNumberFormats,
    FormulasAndNumberFormats,
    ColumnWidths,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PasteOptions {
    pub paste: Paste,
    pub transpose: bool,
    pub skip_blanks: bool,
}

pub(crate) fn copy_style(
    from: &Table,
    to: &mut Table,
    input: CellAddress,
    output: CellAddress,
    takes_lock: bool,
) -> Result<()> {
    let (r, c) = (input.row, input.column);
    let (row, column) = (output.row, output.column);
    let mut cell = to.cell(row, column).cloned().unwrap_or_default();
    cell.style = from.cell(r, c).and_then(|cell| cell.style);
    if cell.style.is_some() || to.cell(row, column).is_some() {
        to.set_typed(row, column, cell, to.value(row, column))
            .map_err(error)?;
    }
    copy_look(
        from,
        to,
        input,
        (row..row + 1, column..column + 1),
        takes_lock,
    )
}

/// What the grid knows of one cell, for every cell of an area.
pub(crate) fn copy_look(
    from: &Table,
    to: &mut Table,
    input: CellAddress,
    (rows, columns): (Range<u32>, Range<u32>),
    takes_lock: bool,
) -> Result<()> {
    if from.grid().is_none() && to.grid().is_none() {
        return Ok(());
    }
    let (r, c) = (input.row, input.column);
    let defaults = WorksheetGrid::default();
    let source = from.grid().unwrap_or(&defaults);
    let grid = to.grid_mut();
    let area = || (rows.clone(), columns.clone());
    let set = |result: std::result::Result<(), TableError>| result.map_err(error);
    if takes_lock {
        set(grid.set_locked(area().0, area().1, source.is_locked(r, c)))?;
    }
    set(grid.set_concealed(area().0, area().1, source.is_concealed(r, c)))?;
    set(grid.set_direction(area().0, area().1, source.stated_direction(r, c)))?;
    set(grid.set_bold(area().0, area().1, source.is_bold(r, c)))?;
    set(grid.set_wrap(area().0, area().1, source.is_wrapped(r, c)))?;
    let look = source.look(r, c).cloned().map(std::sync::Arc::new);
    set(grid.set_look(rows, columns, look))
}

/// Fonts of single characters, where the text arrived unchanged.
pub(super) fn copy_runs(
    from: &Table,
    to: &mut Table,
    input: CellAddress,
    output: CellAddress,
) -> Result<()> {
    let runs = from.rich_text(input.row, input.column);
    let text = |t: &Table, at: CellAddress| t.cell(at.row, at.column).map(|c| c.text.clone());
    if text(from, input) == text(to, output) {
        to.set_rich_text(output.row, output.column, runs.to_vec())
            .map_err(error)?;
    }
    Ok(())
}

pub fn paste_special(
    doc: &Document,
    source: &Snapshot,
    range: CellRange,
    target: CellAddress,
    options: PasteOptions,
    limit: usize,
) -> Result<Snapshot> {
    let from = range_table(source, range)?;
    let (height, width) = if options.transpose {
        (range.column_count, range.row_count)
    } else {
        (range.row_count, range.column_count)
    };
    let area = CellRange {
        table: target.table,
        first_row: target.row,
        first_column: target.column,
        row_count: height,
        column_count: width,
    };
    let to = range_table(source, area)?;
    let guarded = is_protected(source.model(), target.table);
    if options.paste == Paste::Formats {
        source.model().check_formats(target.table)?;
    }
    let mut next = to.clone();
    if options.paste == Paste::ColumnWidths {
        if options.transpose || options.skip_blanks {
            return Err(ModelError::InvalidRange(range));
        }
        if width as usize > limit {
            return Err(ModelError::ResourceLimit);
        }
        let grid = next.grid_mut();
        for j in 0..width {
            let size = from.grid().and_then(|g| {
                g.columns
                    .size(range.first_column + j)
                    .or(g.columns.default_size())
            });
            let col = target.column + j;
            grid.columns.set_size(col..col + 1, size).map_err(error)?;
        }
        crate::drawings::hold(to, &mut next)?;
    } else {
        check_limit(range, limit)?;
        for i in 0..range.row_count {
            for j in 0..range.column_count {
                let input = cell(range, range.first_row + i, range.first_column + j);
                if !from.is_anchor(input.row, input.column)
                    || from
                        .cell(input.row, input.column)
                        .is_some_and(|x| x.row_span != 1 || x.column_span != 1)
                {
                    return Err(ModelError::InvalidCell(input));
                }
                let (y, x) = if options.transpose { (j, i) } else { (i, j) };
                let at = cell(area, target.row + y, target.column + x);
                let raw = from.value(input.row, input.column);
                if options.skip_blanks && raw == CellValue::Blank && source.result(input).is_none()
                {
                    continue;
                }
                check_target(source, to, at)?;
                if options.paste == Paste::Formats {
                    copy_style(from, &mut next, input, at, !guarded)?;
                } else {
                    let v = match options.paste {
                        Paste::Formulas | Paste::FormulasAndNumberFormats => match raw {
                            CellValue::Formula(_) if source.model().conceals_formula(input) => {
                                value(source, from, input)?
                            }
                            CellValue::Formula(formula) if options.transpose => {
                                let moved = crate::formula::transpose(
                                    &formula,
                                    (input.row, input.column),
                                    (at.row, at.column),
                                );
                                CellValue::Formula(moved.map_err(|_| ModelError::InvalidFormula)?)
                            }
                            CellValue::Formula(formula) => CellValue::Formula(
                                crate::formula::shift(
                                    &formula,
                                    i64::from(at.row) - i64::from(input.row),
                                    i64::from(at.column) - i64::from(input.column),
                                )
                                .map_err(|_| ModelError::InvalidFormula)?,
                            ),
                            v => v,
                        },
                        _ => value(source, from, input)?,
                    };
                    next.set_value(at.row, at.column, v).map_err(error)?;
                    crate::structured::on_set(source.model(), at, &mut next)?;
                }
                if !matches!(options.paste, Paste::Values | Paste::Formulas) {
                    next.set_number_format(
                        at.row,
                        at.column,
                        from.number_format(input.row, input.column)
                            .map(str::to_owned),
                    )
                    .map_err(error)?;
                    copy_runs(from, &mut next, input, at)?;
                }
            }
        }
        if options.paste != Paste::Formats {
            let pasted = crate::structured::Written::Pasted;
            crate::structured::settle(source.model(), area, pasted, &mut next)?;
        }
    }
    if options.paste == Paste::Formats {
        let how = Carry {
            from: range,
            to: area,
            way: if options.transpose {
                Way::Transpose
            } else {
                Way::Paste
            },
            validations: false,
            skip: options.skip_blanks,
            local: true,
        };
        let sheets = [range.table, area.table];
        let read = |text: &str| crate::remap::localised(source.model(), text, sheets).map(Some);
        follow(&mut next, &from.annotations().rules, how, read)?;
    }
    doc.edit(source.version(), |tx| {
        tx.replace(target.table, Object::Table(next))
    })
}
