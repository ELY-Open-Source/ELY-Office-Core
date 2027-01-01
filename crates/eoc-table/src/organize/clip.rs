use std::collections::HashMap;

use eoc_model::{Style, StyleId, Transaction};

use super::paste::copy_style;
use super::*;
use crate::formula::{self, ExpressionKind};

/// Whether everything a formula reads was copied with it.
fn stands_alone(source: &str, copied: CellRange) -> bool {
    let inside = |read: CellRange| {
        read.first_row >= copied.first_row
            && read.first_column >= copied.first_column
            && read.first_row + read.row_count <= copied.first_row + copied.row_count
            && read.first_column + read.column_count <= copied.first_column + copied.column_count
    };
    formula::parse(source).is_ok_and(|formula| {
        let mut references = formula.references().iter();
        references.all(|r| {
            r.qualifier.is_none()
                && matches!(r.target, formula::Target::Cells { .. })
                && r.range(copied.table).is_some_and(inside)
        }) && !formula
            .nodes()
            .iter()
            .any(|node| matches!(node.kind, ExpressionKind::Invoke { .. }))
    })
}

fn known(tx: &Transaction<'_>, style: &Style) -> Option<StyleId> {
    let mut ids = tx.model().style_ids();
    ids.find(|&id| {
        tx.model().style(id).is_ok_and(|other| other == style)
            && tx.model().named_style(id).is_ok_and(|name| name.is_none())
    })
}

/// Pastes cells of any workbook at `target`. Relative references follow the cells. A formula from
/// another workbook that reads cells outside the copied range becomes its last result.
pub fn paste_cells(
    doc: &Document,
    expected: Version,
    source: &Snapshot,
    range: CellRange,
    target: CellAddress,
    limit: usize,
) -> Result<Snapshot> {
    let base = doc.checked_snapshot(expected)?;
    // Text from elsewhere arrives as a plain table.
    let Object::Table(from) = source.model().object(range.table)? else {
        return Err(ModelError::InvalidRange(range));
    };
    if !range.fits(from) {
        return Err(ModelError::InvalidRange(range));
    }
    check_limit(range, limit)?;
    let local = source.origin() == base.origin();
    let area = CellRange {
        table: target.table,
        first_row: target.row,
        first_column: target.column,
        ..range
    };
    let to = range_table(&base, area)?;
    let mut next = to.clone();
    let mut styles: HashMap<StyleId, Vec<CellAddress>> = HashMap::new();
    let mut merges = Vec::new();
    for i in 0..range.row_count {
        for j in 0..range.column_count {
            let input = cell(range, range.first_row + i, range.first_column + j);
            let at = cell(area, target.row + i, target.column + j);
            check_target(&base, to, at)?;
            if !from.is_anchor(input.row, input.column) {
                next.set_value(at.row, at.column, CellValue::Blank)
                    .map_err(error)?;
                continue;
            }
            copy_style(from, &mut next, input, at)?;
            let stored = from.cell(input.row, input.column);
            if let Some(cell) = stored
                && (cell.row_span > 1 || cell.column_span > 1)
            {
                // A merge that the copied range cuts keeps the part inside it.
                let rows = cell.row_span.min(range.row_count - i);
                let columns = cell.column_span.min(range.column_count - j);
                merges.push((at, rows, columns));
            }
            if let Some(style) = stored.and_then(|cell| cell.style) {
                styles.entry(style).or_default().push(at);
            }
            let value = match from.value(input.row, input.column) {
                CellValue::Formula(text) if local || stands_alone(&text, range) => {
                    CellValue::Formula(
                        formula::shift(
                            &text,
                            i64::from(at.row) - i64::from(input.row),
                            i64::from(at.column) - i64::from(input.column),
                        )
                        .map_err(|_| ModelError::InvalidFormula)?,
                    )
                }
                _ => value(source, from, input)?,
            };
            next.set_value(at.row, at.column, value).map_err(error)?;
            let format = from.number_format(input.row, input.column);
            next.set_number_format(at.row, at.column, format.map(str::to_owned))
                .map_err(error)?;
            crate::structured::on_set(base.model(), at, &mut next)?;
        }
    }
    doc.edit(expected, |tx| {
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
        tx.replace(target.table, Object::Table(next))?;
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
        Ok(())
    })
}
