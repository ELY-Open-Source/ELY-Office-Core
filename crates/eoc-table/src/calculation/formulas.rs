//! A column filled with one formula is kept as a run with a single program. Other formulas are kept one by one.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{BLOCK_ROWS, CellSet, ObjectId};

use super::{Address, CellRange, Error, FormulaError, Model};
use crate::eval::block;
use crate::formula::{Formula, Target};

type Parsed = Result<Formula, FormulaError>;

/// Shorter fills gain nothing from evaluation in blocks.
pub(super) const LEAST: u32 = BLOCK_ROWS;

#[derive(Clone, Debug)]
pub(super) struct Input {
    /// What the first row of the run reads.
    pub area: CellRange,
    /// The area moves down with the row of the formula. Otherwise every row reads the same cells.
    pub follows: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Run {
    pub table: ObjectId,
    pub column: u32,
    pub rows: Range<u32>,
    pub code: Formula,
    pub inputs: Vec<Input>,
    pub branches: bool,
    // For each block of rows and each input, the rows that read it. A branch not taken reads nothing.
    live: Vec<u64>,
}

type Key = (ObjectId, u32, u32);

struct Reader {
    run: Key,
    input: usize,
    /// All rows of this column that the run may read.
    rows: Range<u32>,
}

#[derive(Default)]
pub(super) struct Formulas {
    cells: CellSet,
    single: BTreeMap<Address, Parsed>,
    runs: BTreeMap<Key, Run>,
    readers: BTreeMap<(ObjectId, u32), Vec<Reader>>,
}

/// Rows of one 64-row block, as a mask.
#[derive(Clone, Copy, Debug)]
pub(super) struct Strip {
    pub table: ObjectId,
    pub column: u32,
    pub first_row: u32,
    pub rows: u64,
}

impl Strip {
    pub fn of(cell: Address) -> Self {
        Self {
            table: cell.table,
            column: cell.column,
            first_row: cell.row / BLOCK_ROWS * BLOCK_ROWS,
            rows: 1 << (cell.row % BLOCK_ROWS),
        }
    }

    pub fn span(&self) -> Range<u32> {
        self.first_row + self.rows.trailing_zeros()
            ..self.first_row + BLOCK_ROWS - self.rows.leading_zeros()
    }

    pub fn cells(self) -> impl Iterator<Item = Address> {
        bits(self.rows).map(move |bit| Address {
            table: self.table,
            row: self.first_row + bit,
            column: self.column,
        })
    }
}

pub(super) fn bits(mut rows: u64) -> impl Iterator<Item = u32> {
    std::iter::from_fn(move || {
        let bit = (rows != 0).then(|| rows.trailing_zeros())?;
        rows &= rows - 1;
        Some(bit)
    })
}

/// The rows of a block that lie in the range.
pub(super) fn window(first_row: u32, rows: &Range<u32>) -> u64 {
    let start = rows.start.saturating_sub(first_row);
    let end = rows.end.saturating_sub(first_row).min(BLOCK_ROWS);
    if start >= end {
        return 0;
    }
    (u64::MAX << start) & (u64::MAX >> (BLOCK_ROWS - end))
}

fn moved(area: CellRange, rows: u32) -> CellRange {
    CellRange {
        first_row: area.first_row + rows,
        ..area
    }
}

impl Run {
    /// None when the formula is not a plain expression over single cells.
    pub fn new(
        model: &Model,
        (table, column): (ObjectId, u32),
        rows: Range<u32>,
        code: Formula,
    ) -> Option<Self> {
        if !block::plain(&code) {
            return None;
        }
        let mut inputs = Vec::with_capacity(code.references().len());
        for index in 0..code.references().len() {
            let reference = code.bound_reference(index);
            let Target::Cells { first, last } = &reference.target else {
                return None;
            };
            let end = last.as_ref().unwrap_or(first);
            if reference.workbook.is_some()
                || reference.end_sheet.is_some()
                || first.row.is_none()
                || first.column.is_none()
                || first.absolute_row != end.absolute_row
            {
                return None;
            }
            let sheet = match reference.sheet.as_deref() {
                Some(name) => model.sheet_by_name(name)?,
                None => table,
            };
            let area = reference.range(sheet)?;
            let follows = !first.absolute_row;
            let own = sheet == table && area.columns().contains(&column);
            let circular = if follows {
                area.rows().contains(&rows.start)
            } else {
                area.first_row < rows.end && rows.start < area.rows().end
            };
            if own && circular {
                return None;
            }
            inputs.push(Input { area, follows });
        }
        let areas: Vec<_> = inputs.iter().map(|i| i.area).collect();
        if !block::supports(&code, &areas, usize::MAX) {
            return None;
        }
        let blocks = (rows.end - 1) / BLOCK_ROWS - rows.start / BLOCK_ROWS + 1;
        Some(Self {
            table,
            column,
            live: vec![u64::MAX; blocks as usize * inputs.len()],
            branches: block::branches(&code),
            rows,
            code,
            inputs,
        })
    }

    pub fn key(&self) -> Key {
        (self.table, self.column, self.rows.start)
    }

    pub fn formula_anchor(&self) -> Address {
        Address {
            table: self.table,
            row: self.rows.start,
            column: self.column,
        }
    }

    pub fn formula(&self, row: u32) -> Formula {
        self.code.moved(i64::from(row - self.rows.start))
    }

    pub fn area(&self, input: usize, row: u32) -> CellRange {
        let Input { area, follows } = self.inputs[input];
        moved(area, if follows { row - self.rows.start } else { 0 })
    }

    fn slot(&self, first_row: u32, input: usize) -> usize {
        let block = first_row / BLOCK_ROWS - self.rows.start / BLOCK_ROWS;
        block as usize * self.inputs.len() + input
    }

    pub fn live(&self, first_row: u32, input: usize) -> u64 {
        self.live[self.slot(first_row, input)]
    }

    pub fn set_live(&mut self, first_row: u32, input: usize, rows: u64, reads: u64) {
        let slot = self.slot(first_row, input);
        self.live[slot] = self.live[slot] & !rows | reads & rows;
    }

    fn areas(&self, row: u32) -> Vec<CellRange> {
        let (first_row, bit) = (row / BLOCK_ROWS * BLOCK_ROWS, row % BLOCK_ROWS);
        let mut found = Vec::with_capacity(self.inputs.len());
        for input in 0..self.inputs.len() {
            let area = self.area(input, row);
            // A branching formula records what its evaluation read, and that names an area once.
            if self.live(first_row, input) >> bit & 1 == 1
                && !(self.branches && found.contains(&area))
            {
                found.push(area);
            }
        }
        found
    }

    fn part(&self, rows: Range<u32>) -> Self {
        let from = self.slot(rows.start / BLOCK_ROWS * BLOCK_ROWS, 0);
        let last = (rows.end - 1) / BLOCK_ROWS * BLOCK_ROWS;
        let to = self.slot(last, 0) + self.inputs.len();
        let shift = rows.start - self.rows.start;
        let inputs = self.inputs.iter().map(|input| Input {
            area: moved(input.area, if input.follows { shift } else { 0 }),
            follows: input.follows,
        });
        Self {
            code: self.formula(rows.start),
            inputs: inputs.collect(),
            live: self.live[from..to].to_vec(),
            rows,
            ..*self
        }
    }

    pub fn strips(&self) -> impl Iterator<Item = Strip> + '_ {
        let first = self.rows.start / BLOCK_ROWS;
        let last = (self.rows.end - 1) / BLOCK_ROWS;
        (first..=last).map(|index| Strip {
            table: self.table,
            column: self.column,
            first_row: index * BLOCK_ROWS,
            rows: window(index * BLOCK_ROWS, &self.rows),
        })
    }

    pub fn bytes(&self) -> usize {
        size_of::<(Key, Self)>()
            + size_of_val(self.inputs.as_slice())
            + size_of_val(self.live.as_slice())
            + self.inputs.len() * size_of::<Reader>()
    }

    /// Rows of this run that read any of the changed rows through the input.
    fn dependents(&self, input: usize, changed: Strip, mut emit: impl FnMut(Strip)) {
        let Input { area, follows } = self.inputs[input];
        let own = |first_row, rows| Strip {
            table: self.table,
            column: self.column,
            first_row,
            rows,
        };
        if !follows {
            if window(changed.first_row, &area.rows()) & changed.rows != 0 {
                for strip in self.strips() {
                    emit(own(
                        strip.first_row,
                        strip.rows & self.live(strip.first_row, input),
                    ));
                }
            }
            return;
        }
        for step in 0..area.row_count {
            // The formula that reads a changed row sits this far below it.
            let shift = i64::from(self.rows.start) - i64::from(area.first_row + step);
            let start = i64::from(changed.first_row) + shift;
            let first = start.div_euclid(i64::from(BLOCK_ROWS));
            let offset = start.rem_euclid(i64::from(BLOCK_ROWS)) as u32;
            let low = changed.rows << offset;
            let high = if offset == 0 {
                0
            } else {
                changed.rows >> (BLOCK_ROWS - offset)
            };
            for (index, rows) in [(first, low), (first + 1, high)] {
                let Ok(first_row) = u32::try_from(index * i64::from(BLOCK_ROWS)) else {
                    continue;
                };
                let rows = rows & window(first_row, &self.rows);
                if rows != 0 {
                    emit(own(first_row, rows & self.live(first_row, input)));
                }
            }
        }
    }
}

impl Formulas {
    pub fn cells(&self) -> &CellSet {
        &self.cells
    }

    pub fn len(&self) -> usize {
        self.cells.len()
    }

    pub fn contains(&self, at: Address) -> bool {
        self.cells.contains(&at)
    }

    pub fn get(&self, at: Address) -> Option<Result<Formula, &FormulaError>> {
        if let Some(parsed) = self.single.get(&at) {
            return Some(match parsed {
                Ok(code) => Ok(code.clone()),
                Err(error) => Err(error),
            });
        }
        self.run(at).map(|run| Ok(run.formula(at.row)))
    }

    pub fn single(&self, at: Address) -> Option<&Parsed> {
        self.single.get(&at)
    }

    pub fn singles(&self) -> impl Iterator<Item = (Address, &Parsed)> {
        self.single.iter().map(|(&at, parsed)| (at, parsed))
    }

    pub fn runs(&self) -> impl Iterator<Item = &Run> {
        self.runs.values()
    }

    pub fn run(&self, at: Address) -> Option<&Run> {
        let (_, run) = self
            .runs
            .range((at.table, at.column, 0)..=(at.table, at.column, at.row))
            .next_back()?;
        run.rows.contains(&at.row).then_some(run)
    }

    pub fn run_mut(&mut self, key: Key) -> Option<&mut Run> {
        self.runs.get_mut(&key)
    }

    /// Runs that hold any of the rows, from top to bottom.
    pub fn runs_in(&self, strip: Strip) -> impl Iterator<Item = &Run> {
        let span = strip.span();
        let first = Address {
            table: strip.table,
            row: span.start,
            column: strip.column,
        };
        let start = self.run(first).map_or(span.start, |run| run.rows.start);
        self.runs
            .range((strip.table, strip.column, start)..(strip.table, strip.column, span.end))
            .map(|(_, run)| run)
    }

    /// The inputs of a formula in a run, or None when it is kept by itself.
    pub fn areas(&self, at: Address) -> Option<Vec<CellRange>> {
        self.run(at).map(|run| run.areas(at.row))
    }

    /// Whether the run could record exactly these inputs for the row.
    pub fn record_areas(&mut self, at: Address, areas: &[CellRange]) -> bool {
        let Some(key) = self.run(at).map(Run::key) else {
            return false;
        };
        let Some(run) = self.runs.get_mut(&key) else {
            return false;
        };
        let known: Vec<_> = (0..run.inputs.len()).map(|i| run.area(i, at.row)).collect();
        if !areas.iter().all(|area| known.contains(area)) {
            return false;
        }
        let strip = Strip::of(at);
        for (input, area) in known.iter().enumerate() {
            let reads = if areas.contains(area) { strip.rows } else { 0 };
            run.set_live(strip.first_row, input, strip.rows, reads);
        }
        true
    }

    pub fn insert(&mut self, at: Address, parsed: Parsed) -> Option<Parsed> {
        self.cells.insert(at);
        self.single.insert(at, parsed)
    }

    pub fn insert_run(&mut self, run: Run) {
        for strip in run.strips() {
            self.cells
                .insert_rows(strip.table, strip.first_row, strip.column, strip.rows);
        }
        self.link(run);
    }

    fn link(&mut self, run: Run) {
        let key = run.key();
        for (index, input) in run.inputs.iter().enumerate() {
            let area = input.area;
            let last = if input.follows {
                run.rows.end - 1 - run.rows.start
            } else {
                0
            };
            for column in area.columns() {
                let reader = Reader {
                    run: key,
                    input: index,
                    rows: area.first_row..area.rows().end + last,
                };
                let readers = self.readers.entry((area.table, column)).or_default();
                readers.push(reader);
            }
        }
        self.runs.insert(key, run);
    }

    fn unlink(&mut self, key: Key) -> Option<Run> {
        let run = self.runs.remove(&key)?;
        for input in &run.inputs {
            for column in input.area.columns() {
                let place = (input.area.table, column);
                if let Some(readers) = self.readers.get_mut(&place) {
                    readers.retain(|reader| reader.run != key);
                    if readers.is_empty() {
                        self.readers.remove(&place);
                    }
                }
            }
        }
        Some(run)
    }

    /// Removes one formula. The rows above and below it stay in runs.
    pub fn remove(&mut self, at: Address) -> Option<Parsed> {
        if !self.cells.remove(&at) {
            return None;
        }
        if let Some(parsed) = self.single.remove(&at) {
            return Some(parsed);
        }
        let run = self.unlink(self.run(at)?.key())?;
        for rows in [run.rows.start..at.row, at.row + 1..run.rows.end] {
            if !rows.is_empty() {
                self.link(run.part(rows));
            }
        }
        Some(Ok(run.formula(at.row)))
    }

    /// Formulas in runs that read any of the changed rows.
    pub fn dependents(&self, changed: Strip, mut emit: impl FnMut(Strip)) {
        let Some(readers) = self.readers.get(&(changed.table, changed.column)) else {
            return;
        };
        let span = changed.span();
        for reader in readers {
            if reader.rows.start < span.end && span.start < reader.rows.end {
                self.runs[&reader.run].dependents(reader.input, changed, &mut emit);
            }
        }
    }

    pub fn bytes(&self) -> usize {
        self.single.len() * size_of::<(Address, Parsed)>()
            + self.runs.values().map(Run::bytes).sum::<usize>()
            + self.cells.len().div_ceil(8)
    }
}

/// The formulas of consecutive rows in one column that one program describes.
pub(super) struct Segment {
    pub table: ObjectId,
    pub column: u32,
    pub rows: Range<u32>,
    pub code: Parsed,
    /// The program was already read for the column to the left.
    pub shared: bool,
}

impl Segment {
    fn next(&self) -> Address {
        Address {
            table: self.table,
            row: self.rows.end,
            column: self.column,
        }
    }

    fn continues(&self, at: Address, source: &str, scratch: &mut String) -> bool {
        let Ok(code) = &self.code else { return false };
        self.next() == at && code.fills(source, i64::from(at.row - self.rows.start), scratch)
    }

    /// The formula to the left filled one column to the right, when that gives this source.
    fn beside(found: &[Self], at: Address, source: &str, scratch: &mut String) -> Option<Formula> {
        let left = (at.column.checked_sub(1)?, at.row);
        let past = found.partition_point(|s| (s.column, s.rows.start) <= left);
        let near = &found[past.checked_sub(1)?];
        if near.column != left.0 || !near.rows.contains(&at.row) {
            return None;
        }
        let rows = i64::from(at.row - near.rows.start);
        near.code.as_ref().ok()?.filled(source, rows, 1, scratch)
    }

    /// Reads the formula cells of a sheet's strips, which are ordered by column and row.
    pub fn read(
        sheet: &eoc_model::Table,
        strips: &[Strip],
        mut pause: impl FnMut() -> Result<(), Error>,
    ) -> Result<Vec<Self>, Error> {
        let mut found: Vec<Self> = Vec::new();
        let mut scratch = String::new();
        let plain = sheet.formula_regions().is_empty();
        let mut alone = false;
        for strip in strips {
            pause()?;
            for (row, source) in sheet.formulas_at(strip.first_row, strip.column, strip.rows) {
                let at = Address {
                    table: strip.table,
                    row,
                    column: strip.column,
                };
                // A region fixes the extent of its own formula, so it never joins a fill.
                let region = !plain
                    && sheet
                        .formula_region(row, strip.column)
                        .is_some_and(|r| r.fixed() || r.kind == eoc_model::FormulaKind::Dynamic);
                if !region
                    && !alone
                    && let Some(last) = found.last_mut()
                    && last.continues(at, source, &mut scratch)
                {
                    last.rows.end = row + 1;
                    continue;
                }
                alone = region;
                let beside = Self::beside(&found, at, source, &mut scratch);
                let shared = beside.is_some();
                found.push(Self {
                    table: strip.table,
                    column: strip.column,
                    rows: row..row + 1,
                    code: beside.map_or_else(|| crate::formula::parse(source), Ok),
                    shared,
                });
            }
            if scratch.capacity() > super::memory::RETAINED_TEXT {
                scratch = String::new();
            }
        }
        Ok(found)
    }

    /// Joins the results of neighbouring readers.
    pub fn join(parts: impl IntoIterator<Item = Vec<Self>>, sheet: &eoc_model::Table) -> Vec<Self> {
        let mut joined: Vec<Self> = Vec::new();
        let mut scratch = String::new();
        let grouped = |s: &Self| {
            sheet
                .formula_region(s.rows.start, s.column)
                .is_some_and(|r| r.fixed() || r.kind == eoc_model::FormulaKind::Dynamic)
        };
        for part in parts {
            let mut items = part.into_iter();
            if let (Some(last), Some(first)) = (joined.last_mut(), items.as_slice().first())
                && !grouped(last)
                && !grouped(first)
                && let Some(source) = sheet.formula(first.rows.start, first.column)
                && last.continues(
                    Address {
                        table: first.table,
                        row: first.rows.start,
                        column: first.column,
                    },
                    source,
                    &mut scratch,
                )
            {
                last.rows.end = first.rows.end;
                items.next();
            }
            joined.extend(items);
        }
        joined
    }

    pub fn formula(&self, row: u32) -> Parsed {
        match &self.code {
            Ok(code) => Ok(code.moved(i64::from(row - self.rows.start))),
            Err(error) => Err(error.clone()),
        }
    }
}
