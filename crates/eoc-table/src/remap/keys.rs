//! Sort keys read by column. Each key becomes one number, so rows compare without touching text.
use std::cmp::Ordering;
use std::collections::HashMap;

use eoc_model::{
    BLOCK_ROWS, CalculatedValue, CellAddress, CellKind, CellRange, ModelError, Snapshot, Table,
    block_window,
};

use super::{Result, SortKey};

// The class sits above the 64 bits that order the values of one class.
type Code = u128;
const NUMBER: u8 = 0;
const TEXT: u8 = 1;
const BOOLEAN: u8 = 2;
const ERROR: u8 = 3;
const BLANK: Code = Code::MAX;
const REVERSED: Code = (1 << 72) - 1;

fn code(class: u8, order: u64) -> Code {
    Code::from(class) << 64 | Code::from(order)
}

fn number(value: f64) -> Code {
    // Adding zero turns a negative zero into the positive one.
    let bits = (value + 0.).to_bits();
    let order = if bits >> 63 == 1 {
        !bits
    } else {
        bits | 1 << 63
    };
    code(NUMBER, order)
}

/// Rows with some key, in sheet order, and their codes key by key.
pub(super) struct Keys {
    pub rows: Vec<u32>,
    codes: Vec<Code>,
    width: usize,
}

#[derive(Default)]
struct Column<'a> {
    cells: Vec<(u32, Code)>,
    texts: Vec<(usize, u32)>,
    distinct: HashMap<&'a str, u32>,
}

impl<'a> Column<'a> {
    fn text(&mut self, row: u32, value: &'a str) {
        let next = self.distinct.len() as u32;
        let id = *self.distinct.entry(value).or_insert(next);
        self.texts.push((self.cells.len(), id));
        self.cells.push((row, 0));
    }

    fn value(&mut self, row: u32, value: &'a CalculatedValue) {
        let code = match value {
            CalculatedValue::Blank => return,
            CalculatedValue::Text(text) => return self.text(row, text),
            CalculatedValue::Number(n) => number(*n),
            CalculatedValue::Boolean(b) => code(BOOLEAN, u64::from(*b)),
            CalculatedValue::Error(_) => code(ERROR, 0),
        };
        self.cells.push((row, code));
    }

    fn read(
        sheet: &'a Table,
        range: CellRange,
        column: u32,
        confirmed: Option<&'a Snapshot>,
    ) -> Result<Self> {
        let mut out = Self::default();
        let rows = range.first_row..range.first_row + range.row_count;
        for first in rows.start / BLOCK_ROWS..=(rows.end - 1) / BLOCK_ROWS {
            let first = first * BLOCK_ROWS;
            let window = block_window(first, &rows);
            let kind = |kind| sheet.kind_rows(kind, first, column) & window;
            let formulas = kind(CellKind::Formula);
            let inputs = [
                CellKind::Number,
                CellKind::Text,
                CellKind::Boolean,
                CellKind::Error,
            ]
            .map(kind);
            let [numbers, texts, booleans, errors] = inputs;
            let filled = formulas | inputs.iter().fold(0, |all, rows| all | rows);
            let results = confirmed.and_then(|s| s.results().strip(range.table, first, column));
            // A blank cell can show an array result. A styled one is asked in any case.
            let shown = confirmed.map_or(0, |_| {
                (results.map_or(0, |r| r.rows) & window | kind(CellKind::Blank)) & !filled
            });
            let start = out.cells.len();
            for (row, value) in sheet.inputs_at(first, column, numbers | booleans) {
                let code = match value {
                    CalculatedValue::Number(n) => number(n),
                    CalculatedValue::Boolean(b) => code(BOOLEAN, u64::from(b)),
                    _ => continue,
                };
                out.cells.push((row, code));
            }
            for (row, cell) in sheet.cells_at(first, column, texts) {
                out.text(row, &cell.text);
            }
            for (row, _) in sheet.cells_at(first, column, errors) {
                out.cells.push((row, code(ERROR, 0)));
            }
            let mut rest = formulas | shown;
            while rest != 0 {
                let row = first + rest.trailing_zeros();
                let at = CellAddress {
                    table: range.table,
                    row,
                    column,
                };
                if formulas & rest.isolate_lowest_one() != 0 {
                    let value = confirmed
                        .and_then(|s| s.confirmed_result(at))
                        .ok_or(ModelError::UnconfirmedCell(at))?;
                    out.value(row, value);
                } else if let Some(source) = confirmed
                    && let Some(value) = source.checked_result(at)?
                {
                    out.value(row, value);
                }
                rest &= rest - 1;
            }
            out.settle(start);
        }
        out.rank_texts();
        Ok(out)
    }

    // The kinds of one block were read one after the other.
    fn settle(&mut self, start: usize) {
        let added = &mut self.cells[start..];
        if added.is_sorted_by_key(|(row, _)| *row) {
            return;
        }
        let first = self.texts.partition_point(|(at, _)| *at < start);
        let mut order: Vec<_> = (0..added.len()).collect();
        order.sort_unstable_by_key(|&i| added[i].0);
        let sorted: Vec<_> = order.iter().map(|&i| added[i]).collect();
        added.copy_from_slice(&sorted);
        let mut place = vec![0; order.len()];
        for (to, from) in order.into_iter().enumerate() {
            place[from] = to;
        }
        for (at, _) in &mut self.texts[first..] {
            *at = start + place[*at - start];
        }
    }

    fn rank_texts(&mut self) {
        let mut folded: Vec<_> = self
            .distinct
            .iter()
            .map(|(text, &id)| (eoc_model::collation::key(text), id))
            .collect();
        folded.sort_unstable();
        let mut ranks = vec![0; folded.len()];
        let mut rank = 0;
        for (i, (text, id)) in folded.iter().enumerate() {
            if i > 0 && folded[i - 1].0 != *text {
                rank += 1;
            }
            ranks[*id as usize] = rank;
        }
        for &(at, id) in &self.texts {
            self.cells[at].1 = code(TEXT, ranks[id as usize]);
        }
    }
}

impl Keys {
    pub fn read(
        sheet: &Table,
        range: CellRange,
        keys: &[SortKey],
        confirmed: Option<&Snapshot>,
    ) -> Result<Self> {
        let mut columns = Vec::with_capacity(keys.len());
        let mut failure: Option<ModelError> = None;
        for key in keys {
            match Column::read(sheet, range, key.column, confirmed) {
                Ok(column) => columns.push(column.cells),
                Err(error) => {
                    // Report the first cell in sheet order whichever key it belongs to.
                    let earlier = match (&failure, &error) {
                        (Some(ModelError::UnconfirmedCell(a)), ModelError::UnconfirmedCell(b)) => {
                            b < a
                        }
                        (None, _) => true,
                        _ => false,
                    };
                    if earlier {
                        failure = Some(error);
                    }
                }
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        let mut rows = Vec::new();
        rows.try_reserve(columns.iter().map(Vec::len).max().unwrap_or(0))
            .map_err(|_| ModelError::ResourceLimit)?;
        let mut next = vec![0; columns.len()];
        while let Some(row) = columns
            .iter()
            .zip(&next)
            .filter_map(|(cells, &at)| cells.get(at).map(|(row, _)| *row))
            .min()
        {
            rows.push(row);
            for (cells, at) in columns.iter().zip(&mut next) {
                *at += usize::from(cells.get(*at).is_some_and(|(r, _)| *r == row));
            }
        }
        let width = keys.len();
        let mut codes = Vec::new();
        codes
            .try_reserve(rows.len() * width)
            .map_err(|_| ModelError::ResourceLimit)?;
        codes.resize(rows.len() * width, BLANK);
        for (k, (cells, key)) in columns.iter().zip(keys).enumerate() {
            let mut at = 0;
            for &(row, code) in cells {
                while rows[at] < row {
                    at += 1;
                }
                codes[at * width + k] = if key.descending {
                    REVERSED - code
                } else {
                    code
                };
            }
        }
        Ok(Self { rows, codes, width })
    }

    /// Rows with some key in their new order, and the number of comparisons.
    pub fn sorted(&self) -> Result<(Vec<u32>, usize)> {
        let mut items: Vec<(Code, u32)> = Vec::new();
        items
            .try_reserve(self.rows.len())
            .map_err(|_| ModelError::ResourceLimit)?;
        let first = self.codes.iter().step_by(self.width).copied();
        items.extend(first.zip(0..self.rows.len() as u32));
        let mut comparisons = 0;
        items.sort_unstable_by(|(a, i), (b, j)| {
            comparisons += 1;
            let rest = |row: u32| {
                let at = row as usize * self.width;
                &self.codes[at + 1..at + self.width]
            };
            match a.cmp(b) {
                Ordering::Equal => rest(*i).cmp(rest(*j)).then(i.cmp(j)),
                order => order,
            }
        });
        let order = items
            .into_iter()
            .map(|(_, at)| self.rows[at as usize])
            .collect();
        Ok((order, comparisons))
    }
}
