//! Moves whole rows of an area. A filled column keeps the texts it already has at the new rows.
use std::cell::Cell;
use std::collections::BTreeMap;

use eoc_model::{
    BLOCK_ROWS, CellKind, CellRange, ModelError, MovedFormula, PlacedFormula, Table, block_window,
};

use super::order::Order;
use super::{Result, error};
use crate::formula::{self, Formula};

/// Work done by one move of rows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct Work {
    /// Written blocks of 64 rows.
    pub blocks: usize,
    /// Formula sources parsed.
    pub parsed: usize,
    /// Formulas whose text already stood in the new row.
    pub kept: usize,
    /// Formula texts written.
    pub written: usize,
}

/// Rows from the first one on that hold one formula filled down.
struct Fill {
    first: u32,
    code: Option<Formula>,
}

fn fills(sheet: &Table, range: CellRange, column: u32, parsed: &Cell<usize>) -> Vec<Fill> {
    let rows = range.first_row..range.first_row + range.row_count;
    let mut fills: Vec<Fill> = Vec::new();
    let mut scratch = String::new();
    for block in rows.start / BLOCK_ROWS..=(rows.end - 1) / BLOCK_ROWS {
        let first = block * BLOCK_ROWS;
        let mask = sheet.kind_rows(CellKind::Formula, first, column) & block_window(first, &rows);
        for (row, source) in sheet.formulas_at(first, column, mask) {
            let filled = fills.last().is_some_and(|fill| {
                let delta = i64::from(row - fill.first);
                let code = fill.code.as_ref();
                code.is_some_and(|code| code.fills(source, delta, &mut scratch))
            });
            if !filled {
                parsed.set(parsed.get() + 1);
                fills.push(Fill {
                    first: row,
                    code: formula::parse(source).ok(),
                });
            }
        }
    }
    fills
}

fn fill_at(fills: &[Fill], row: u32) -> Option<&Fill> {
    fills[..fills.partition_point(|fill| fill.first <= row)].last()
}

pub(super) fn reorder(
    source: &Table,
    target: &mut Table,
    range: CellRange,
    order: &Order,
) -> Result<Work> {
    if target.document_layout().is_some() {
        return Err(ModelError::InvalidRange(range));
    }
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    let parsed = Cell::new(0);
    let mut work = Work::default();
    let mut filled = BTreeMap::new();
    let place = |cell: MovedFormula<'_>| {
        let MovedFormula {
            source: text,
            column,
            from,
            to,
        } = cell;
        let known = filled
            .entry(column)
            .or_insert_with(|| fills(source, range, column, &parsed));
        let fill = fill_at(known, from).ok_or(ModelError::InvalidFormula)?;
        let code = fill.code.as_ref().ok_or(ModelError::InvalidFormula)?;
        // The first source of a fill may be spelled unlike the shifted ones.
        let shifted = if to == fill.first {
            parsed.set(parsed.get() + 1);
            formula::shift(text, i64::from(to) - i64::from(from), 0)
        } else {
            let same = |other: &Fill| other.first == fill.first;
            if source.formula(to, column).is_some() && fill_at(known, to).is_some_and(same) {
                work.kept += 1;
                return Ok(PlacedFormula::Destination);
            }
            code.shifted(i64::from(to) - i64::from(fill.first), 0)
        };
        work.written += 1;
        shifted
            .map(PlacedFormula::Text)
            .map_err(|_| ModelError::InvalidFormula)
    };
    let blocks = target.reorder_rows(columns.clone(), &order.moves(), place)?;
    work.blocks = blocks;
    work.parsed = parsed.get();
    if target
        .grid()
        .is_some_and(|grid| grid.row_formats_differ(&rows, &columns))
    {
        let place = |rows: std::ops::Range<u32>| {
            let area = CellRange {
                first_row: rows.start,
                row_count: rows.end - rows.start,
                ..range
            };
            let new = |(_, to): (CellRange, CellRange)| to.first_row..to.first_row + to.row_count;
            order.portions(area).map(new).collect()
        };
        target
            .grid_mut()
            .reorder_row_formats(&rows, &columns, place)
            .map_err(error)?;
    }
    eprintln!(
        "stage=reorder_rows rows={} comparisons={} blocks={} parsed={} kept={} written={}",
        range.row_count, order.comparisons, work.blocks, work.parsed, work.kept, work.written
    );
    Ok(work)
}
