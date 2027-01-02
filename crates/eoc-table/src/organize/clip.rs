use std::collections::HashMap;

use eoc_model::{Cell, Style, StyleId, Transaction};

use super::paste::{copy_runs, copy_style};
use super::*;
use crate::formula;
use crate::rules::carry::{Carry, Way, follow, without_drawn};
use crate::structured::Written;
use crate::workbook::{is_protected, takes_formats};

mod foreign;
mod pictures;
use foreign::{Foreign, Rewritten};
pub use pictures::{Arriving, paste_pictures};

fn known(tx: &Transaction<'_>, style: &Style) -> Option<StyleId> {
    let mut ids = tx.model().style_ids();
    ids.find(|&id| {
        tx.model().style(id).is_ok_and(|other| other == style)
            && tx.model().named_style(id).is_ok_and(|name| name.is_none())
    })
}

/// A copied range and what links to its workbook can say about it.
#[derive(Clone, Copy)]
pub struct CopiedCells<'a> {
    pub source: &'a Snapshot,
    pub range: CellRange,
    /// The address of the source workbook as a link stores it.
    pub address: Option<&'a str>,
    pub above: Arriving<'a>,
}

/// What a paste may do in its target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PasteLimits {
    pub cells: usize,
    /// The file format can store links to other workbooks, and data bars and icon sets.
    pub excel: bool,
}

/// The value a cell shows, also when it was calculated before its file was opened.
fn shown(source: &Snapshot, from: &Table, at: CellAddress) -> Result<CellValue> {
    match source.known_result(at) {
        Some(result) => Ok(settled(result)),
        None => value(source, from, at),
    }
}

/// Where a paste goes, as Excel decides it.
struct Place {
    area: CellRange,
    /// Merged cells that the pasted ones replace.
    merges: Vec<(u32, u32)>,
    /// One value that goes into a merged cell, which stays as it is.
    value: bool,
}

/// A range as often as the selection holds it, or once from the first cell.
fn place(from: &Table, range: CellRange, to: &Table, selected: CellRange) -> Result<Place> {
    let first = (selected.first_row, selected.first_column);
    let size = |cell: &Cell| (cell.row_span, cell.column_span);
    let whole = (selected.row_count, selected.column_count);
    let single = (range.row_count, range.column_count) == (1, 1);
    let merged = |table: &Table, at: (u32, u32)| {
        let cell = table.cell(at.0, at.1).filter(|cell| cell.is_merged());
        cell.map(size)
    };
    if single
        && merged(to, first) == Some(whole)
        && merged(from, (range.first_row, range.first_column)).is_none()
    {
        return Ok(Place {
            area: selected,
            merges: Vec::new(),
            value: true,
        });
    }
    // A selection of one row or column only leaves that size open.
    let fits = |whole: u32, size: u32| match whole {
        1 => Some(size),
        _ => whole.is_multiple_of(size).then_some(whole),
    };
    let size = fits(whole.0, range.row_count).zip(fits(whole.1, range.column_count));
    let (row_count, column_count) = size.unwrap_or((range.row_count, range.column_count));
    let area = CellRange {
        row_count,
        column_count,
        ..selected
    };
    let ends = |area: CellRange| {
        [
            area.first_row..area.first_row + area.row_count,
            area.first_column..area.first_column + area.column_count,
        ]
    };
    let mut merges = Vec::new();
    for ((row, column), cell) in to.merged_cells() {
        let merge = CellRange {
            table: area.table,
            first_row: row,
            first_column: column,
            row_count: cell.row_span,
            column_count: cell.column_span,
        };
        let pairs = || ends(merge).into_iter().zip(ends(area));
        if pairs().any(|(a, b)| a.start.max(b.start) >= a.end.min(b.end)) {
            continue;
        }
        if pairs().any(|(a, b)| a.start < b.start || a.end > b.end) {
            return Err(ModelError::InvalidRange(merge));
        }
        merges.push((row, column));
    }
    Ok(Place {
        area,
        merges,
        value: false,
    })
}

/// A workbook after a paste.
pub struct PastedCells {
    pub snapshot: Snapshot,
    /// The cells that were filled.
    pub area: CellRange,
    /// Conditional formats and validations that only make sense in the other workbook.
    pub left_out: usize,
}

/// Pastes cells of any workbook over the selected ones. Relative references follow the cells.
pub fn paste_cells(
    doc: &Document,
    expected: Version,
    copied: CopiedCells<'_>,
    selected: CellRange,
    limits: PasteLimits,
) -> Result<PastedCells> {
    let CopiedCells { source, range, .. } = copied;
    let base = doc.checked_snapshot(expected)?;
    // Text from elsewhere arrives as a plain table.
    let Object::Table(from) = source.model().object(range.table)? else {
        return Err(ModelError::InvalidRange(range));
    };
    if !range.fits(from) {
        return Err(ModelError::InvalidRange(range));
    }
    let local = source.origin() == base.origin();
    let Place {
        area,
        merges,
        value: keeps_merge,
    } = place(from, range, range_table(&base, selected)?, selected)?;
    let to = range_table(&base, area)?;
    check_limit(area, limits.cells)?;
    let mut foreign = Foreign::new(
        (source, range.table),
        (base.model(), area.table),
        copied.address,
        limits.excel,
    );
    let mut next = to.clone();
    let guarded = is_protected(base.model(), area.table);
    let contents_only = keeps_merge || !takes_formats(base.model(), area.table);
    for (row, column) in merges {
        check_cell(&base, cell(area, row, column))?;
        next.split(row, column).map_err(error)?;
    }
    let mut styles: HashMap<StyleId, Vec<CellAddress>> = HashMap::new();
    let mut merges = Vec::new();
    let mut results = Vec::new();
    let (rows, columns) = if keeps_merge {
        (1, 1)
    } else {
        (area.row_count, area.column_count)
    };
    for row in 0..rows {
        for column in 0..columns {
            let (i, j) = (row % range.row_count, column % range.column_count);
            let input = cell(range, range.first_row + i, range.first_column + j);
            let at = cell(area, area.first_row + row, area.first_column + column);
            if to.is_anchor(at.row, at.column) {
                check_cell(&base, at)?;
            }
            if !from.is_anchor(input.row, input.column) {
                next.set_value(at.row, at.column, CellValue::Blank)
                    .map_err(error)?;
                continue;
            }
            let stored = from.cell(input.row, input.column);
            if !contents_only {
                copy_style(from, &mut next, input, at, !guarded)?;
                if let Some(cell) = stored.filter(|cell| cell.is_merged() && !guarded) {
                    // A merge that the copied range cuts keeps the part inside it.
                    let rows = cell.row_span.min(range.row_count - i);
                    let columns = cell.column_span.min(range.column_count - j);
                    merges.push((at, rows, columns));
                }
                if let Some(style) = stored.and_then(|cell| cell.style) {
                    styles.entry(style).or_default().push(at);
                }
                let format = from.number_format(input.row, input.column);
                next.set_number_format(at.row, at.column, format.map(str::to_owned))
                    .map_err(error)?;
            }
            let formula = match from.value(input.row, input.column) {
                CellValue::Formula(_) if source.model().conceals_formula(input) => None,
                CellValue::Formula(text) if local => Some(Rewritten {
                    text,
                    linked: false,
                }),
                CellValue::Formula(text) => foreign.formula(&text)?,
                _ => None,
            };
            let value = match formula {
                Some(Rewritten { text, linked }) => {
                    if linked {
                        results.extend(source.known_result(input).map(|r| (at, r.clone())));
                    }
                    let (rows, columns) = (
                        i64::from(at.row) - i64::from(input.row),
                        i64::from(at.column) - i64::from(input.column),
                    );
                    let moved = formula::shift(&text, rows, columns);
                    let moved = moved.map_err(|_| ModelError::InvalidFormula)?;
                    if linked {
                        foreign.note(&moved)?;
                    }
                    CellValue::Formula(moved)
                }
                None => shown(source, from, input)?,
            };
            next.set_value(at.row, at.column, value).map_err(error)?;
            if !keeps_merge {
                copy_runs(from, &mut next, input, at)?;
            }
            crate::structured::on_set(base.model(), at, &mut next)?;
        }
    }
    crate::structured::settle(base.model(), area, Written::Pasted, &mut next)?;
    let mut left_out = 0;
    if !keeps_merge {
        let how = Carry {
            from: range,
            to: area,
            way: Way::Paste,
            validations: true,
            skip: false,
            local,
        };
        let mut rules = std::borrow::Cow::from(&from.annotations().rules);
        let mut dropped = 0;
        if !local && !limits.excel {
            let (mut rest, count) = without_drawn(&rules, range);
            for rule in &mut rest {
                rule.settings.fix_colors(source.model());
            }
            (rules, dropped) = (rest.into(), count);
        }
        let sheets = [range.table, area.table];
        left_out = follow(&mut next, &rules, how, |text| {
            if local {
                return crate::remap::localised(base.model(), text, sheets).map(Some);
            }
            let text = crate::remap::localised(source.model(), text, [range.table; 2])?;
            foreign.rule(&text)
        })?;
        left_out += dropped;
    }
    if !copied.above.pictures.is_empty() {
        pictures::lay(
            &mut next,
            cell(area, area.first_row, area.first_column),
            copied.above,
        )?;
    }
    let next = doc.edit(expected, |tx| {
        foreign.finish(tx)?;
        for (style, cells) in styles {
            if local && tx.model().style(style).is_ok() {
                continue;
            }
            // Cells carry one look, so an inherited style from elsewhere is flattened.
            let flat = Style {
                parent: None,
                format: source.model().resolve_style(style)?,
            };
            let new = match known(tx, &flat) {
                Some(id) => id,
                None => tx.insert_style(flat)?,
            };
            for at in cells {
                let mut cell = next.cell(at.row, at.column).cloned().unwrap_or_default();
                cell.style = Some(new);
                let value = next.value(at.row, at.column);
                next.set_typed(at.row, at.column, cell, value)
                    .map_err(error)?;
            }
        }
        tx.replace(area.table, Object::Table(next))?;
        for (at, row_count, column_count) in merges {
            if row_count > 1 || column_count > 1 {
                crate::edit::merge(
                    tx,
                    CellRange {
                        table: at.table,
                        first_row: at.row,
                        first_column: at.column,
                        row_count,
                        column_count,
                    },
                )?;
            }
        }
        // The other workbook may never be at hand, so its last answer stays with the formula.
        for (at, result) in results {
            tx.record_formula_cache(at, result)?;
        }
        Ok(())
    })?;
    Ok(PastedCells {
        snapshot: next,
        area,
        left_out,
    })
}
