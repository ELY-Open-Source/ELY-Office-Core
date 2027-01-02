mod rows;
pub use rows::{MovedFormula, PlacedFormula};

use std::collections::BTreeMap;
use std::ops::{Index, Range, RangeInclusive};
use std::sync::Arc;

use perennial::OrdMap;
use perennial::ordmap::DiffItem;

use super::{Cell, Table, TableError};
use crate::TextFormat;

#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    Blank,
    Text(String),
    Number(f64),
    Boolean(bool),
    Error(String),
    Formula(String),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum CellKind {
    Blank,
    Text,
    Number,
    Boolean,
    Error,
    Formula,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum Data {
    Blank,
    Text,
    Number(u64),
    Boolean(bool),
    Error,
    Formula(Arc<str>),
}

impl Data {
    fn kind(&self) -> CellKind {
        match self {
            Self::Blank => CellKind::Blank,
            Self::Text => CellKind::Text,
            Self::Number(_) => CellKind::Number,
            Self::Boolean(_) => CellKind::Boolean,
            Self::Error => CellKind::Error,
            Self::Formula(_) => CellKind::Formula,
        }
    }
}

type Key = (u32, u32);
type CellDiff<'a> = DiffItem<'a, Key, Cell>;
const BLOCK_ROWS: u32 = crate::cells::BLOCK_ROWS;
const KINDS: usize = CellKind::Formula as usize + 1;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Entry {
    cell: Cell,
    data: Data,
    number_format: Option<Arc<str>>,
    runs: Option<Arc<Vec<TextFormat>>>,
}

impl crate::Table {
    /// Memory of one stored cell without its text.
    pub const CELL_BYTES: usize = size_of::<(Key, Entry)>();
}

impl Entry {
    fn input(&self) -> Option<crate::CalculatedValue> {
        use crate::CalculatedValue as Value;
        Some(match &self.data {
            Data::Number(bits) => Value::Number(f64::from_bits(*bits)),
            Data::Boolean(b) => Value::Boolean(*b),
            Data::Text => Value::Text(self.cell.text.clone()),
            Data::Error => Value::Error(self.cell.text.clone()),
            Data::Blank | Data::Formula(_) => return None,
        })
    }
}

/// Which rows of a block hold each kind of cell in one column.
#[derive(Clone, Copy, Debug)]
struct Marks {
    column: u32,
    kinds: [u64; KINDS],
    formatted: u64,
}

impl Marks {
    fn is_empty(&self) -> bool {
        self.kinds == [0; KINDS]
    }

    fn filled(&self) -> u64 {
        let all = self.kinds.iter().fold(0, |all, rows| all | rows);
        all & !self.kinds[CellKind::Blank as usize]
    }
}

#[derive(Clone, Debug, Default)]
struct Block {
    entries: OrdMap<Key, Entry>,
    marks: Vec<Marks>,
}

// The marks follow from the entries.
impl PartialEq for Block {
    fn eq(&self, other: &Self) -> bool {
        self.entries.ptr_eq(&other.entries) || self.entries == other.entries
    }
}

impl Eq for Block {}

impl Block {
    fn mark(&mut self, (row, column): Key, kind: Option<CellKind>, formatted: bool) {
        let at = match self.marks.binary_search_by_key(&column, |m| m.column) {
            Ok(at) => at,
            Err(at) => {
                let empty = Marks {
                    column,
                    kinds: [0; KINDS],
                    formatted: 0,
                };
                self.marks.insert(at, empty);
                at
            }
        };
        let marks = &mut self.marks[at];
        let bit = 1 << (row % BLOCK_ROWS);
        for rows in marks.kinds.iter_mut().chain([&mut marks.formatted]) {
            *rows &= !bit;
        }
        if let Some(kind) = kind {
            marks.kinds[kind as usize] |= bit;
            if formatted {
                marks.formatted |= bit;
            }
        } else if marks.is_empty() {
            self.marks.remove(at);
        }
    }

    /// Marked cells of a block in row order.
    fn marked<F: Fn(&Marks) -> u64>(
        &self,
        block: u32,
        columns: Range<u32>,
        rows: F,
    ) -> impl Iterator<Item = Key> + use<F> {
        let first = self.marks.partition_point(|m| m.column < columns.start);
        let strips: Vec<_> = self.marks[first..]
            .iter()
            .take_while(|m| m.column < columns.end)
            .map(|m| (m.column, rows(m)))
            .filter(|&(_, rows)| rows != 0)
            .collect();
        let mut present = strips.iter().fold(0, |all, &(_, rows)| all | rows);
        let mut next = 0;
        std::iter::from_fn(move || {
            while present != 0 {
                let bit = present.trailing_zeros();
                while let Some(&(column, rows)) = strips.get(next) {
                    next += 1;
                    if rows >> bit & 1 == 1 {
                        return Some((block * BLOCK_ROWS + bit, column));
                    }
                }
                next = 0;
                present &= present - 1;
            }
            None
        })
    }
}

// Row blocks retain ordered sparse anchors, including the text projections used by shared tables.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Cells {
    blocks: OrdMap<u32, Block>,
}

impl Index<&Key> for Cells {
    type Output = Cell;

    fn index(&self, key: &Key) -> &Cell {
        &self.blocks[&(key.0 / BLOCK_ROWS)].entries[key].cell
    }
}

impl Cells {
    #[cfg(test)]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        self.blocks.ptr_eq(&other.blocks)
    }

    fn entry(&self, key: &Key) -> Option<&Entry> {
        self.blocks.get(&(key.0 / BLOCK_ROWS))?.entries.get(key)
    }

    pub(super) fn data(&self, key: &Key) -> Option<&Data> {
        self.entry(key).map(|e| &e.data)
    }

    pub(super) fn get(&self, key: &Key) -> Option<&Cell> {
        self.entry(key).map(|e| &e.cell)
    }

    fn entry_bytes(entry: &Entry) -> usize {
        let formula = match &entry.data {
            Data::Formula(source) => source.len(),
            _ => 0,
        };
        crate::Table::CELL_BYTES
            + entry.cell.text.len()
            + formula
            + entry.number_format.as_ref().map_or(0, |code| code.len())
            + entry.runs.as_ref().map_or(0, |r| size_of_val(r.as_slice()))
    }

    pub(super) fn total_bytes(&self) -> usize {
        self.blocks
            .values()
            .flat_map(|block| block.entries.values())
            .map(Self::entry_bytes)
            .sum()
    }

    pub(super) fn changed_bytes(&self, other: &Self) -> usize {
        self.diff(other)
            .filter_map(|change| match change {
                DiffItem::Add(key, _) | DiffItem::Remove(key, _) => self.entry(key),
                DiffItem::Update { old: (key, _), .. } => self.entry(key),
            })
            .map(Self::entry_bytes)
            .sum()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (&Key, &Cell)> {
        self.blocks
            .values()
            .flat_map(|block| block.entries.iter().map(|(key, entry)| (key, &entry.cell)))
    }

    pub(super) fn range(&self, range: RangeInclusive<Key>) -> impl Iterator<Item = (&Key, &Cell)> {
        self.blocks
            .range(range.start().0 / BLOCK_ROWS..=range.end().0 / BLOCK_ROWS)
            .flat_map(move |(_, block)| {
                let entries = block.entries.range(range.clone());
                entries.map(|(key, e)| (key, &e.cell))
            })
    }

    pub(super) fn insert(&mut self, key: Key, cell: Cell, data: Data) {
        let old = self.entry(&key);
        let number_format = old.and_then(|e| e.number_format.clone());
        let runs = old
            .filter(|e| data == Data::Text && e.data == data && e.cell.text == cell.text)
            .and_then(|e| e.runs.clone());
        self.put(
            key,
            Entry {
                cell,
                data,
                number_format,
                runs,
            },
        );
    }

    pub(super) fn project(
        &self,
        key: Key,
        target: Key,
        cell: Cell,
        other: &mut Self,
    ) -> Result<(), TableError> {
        let old = self.entry(&key).ok_or(TableError::InvalidCell {
            row: key.0,
            column: key.1,
        })?;
        other.put(
            target,
            Entry {
                cell,
                data: old.data.clone(),
                number_format: old.number_format.clone(),
                runs: old.runs.clone(),
            },
        );
        Ok(())
    }

    fn put(&mut self, key: Key, entry: Entry) {
        let block = key.0 / BLOCK_ROWS;
        let kind = entry.data.kind();
        let formatted = entry.cell.style.is_some() || entry.number_format.is_some();
        if let Some(old) = self.entry(&key)
            && *old == entry
        {
            return;
        }
        if self.blocks.get(&block).is_none() {
            self.blocks.insert(block, Block::default());
        }
        if let Some(cells) = self.blocks.get_mut(&block) {
            cells.entries.insert(key, entry);
            cells.mark(key, Some(kind), formatted);
        }
    }

    pub(super) fn remove(&mut self, key: &Key) -> Option<Cell> {
        let block = key.0 / BLOCK_ROWS;
        let cells = self.blocks.get_mut(&block)?;
        let old = cells.entries.remove(key)?;
        cells.mark(*key, None, false);
        if cells.entries.is_empty() {
            self.blocks.remove(&block);
        }
        Some(old.cell)
    }

    pub(crate) fn diff<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = CellDiff<'a>> {
        self.blocks.diff(&other.blocks).flat_map(|change| {
            let mut added = None;
            let mut removed = None;
            let mut updated = None;
            match change {
                DiffItem::Add(_, block) => added = Some(block),
                DiffItem::Remove(_, block) => removed = Some(block),
                DiffItem::Update {
                    old: (_, a),
                    new: (_, b),
                } => updated = Some(a.entries.diff(&b.entries)),
            }
            added
                .into_iter()
                .flat_map(|b| b.entries.iter())
                .map(|(k, e)| DiffItem::Add(k, &e.cell))
                .chain(
                    removed
                        .into_iter()
                        .flat_map(|b| b.entries.iter())
                        .map(|(k, e)| DiffItem::Remove(k, &e.cell)),
                )
                .chain(updated.into_iter().flatten().map(|change| match change {
                    DiffItem::Add(k, e) => DiffItem::Add(k, &e.cell),
                    DiffItem::Remove(k, e) => DiffItem::Remove(k, &e.cell),
                    DiffItem::Update {
                        old: (k, a),
                        new: (l, b),
                    } => DiffItem::Update {
                        old: (k, &a.cell),
                        new: (l, &b.cell),
                    },
                }))
        })
    }
}

pub(super) fn validate_code(row: u32, column: u32, code: &str) -> Result<(), TableError> {
    if code.is_empty() || code.contains('\0') {
        return Err(TableError::InvalidCell { row, column });
    }
    if code.encode_utf16().take(255).count() == 255 {
        return Err(TableError::ResourceLimit);
    }
    Ok(())
}

// Each layer is disjoint. Touching edges cancel even when the source rectangles differ.
type Edges = [usize; 4];

struct FormatSweep<'a> {
    codes: Vec<&'a str>,
    index: BTreeMap<&'a str, usize>,
    events: BTreeMap<Key, Edges>,
    remaining: usize,
}

impl<'a> FormatSweep<'a> {
    fn mark(
        &mut self,
        rows: Range<u32>,
        cols: Range<u32>,
        layer: usize,
        code: &'a str,
    ) -> Result<(), TableError> {
        let id = if let Some(&id) = self.index.get(code) {
            id
        } else {
            self.remaining = self
                .remaining
                .checked_sub(size_of::<(&str, &str, usize)>())
                .ok_or(TableError::ResourceLimit)?;
            let id = self.codes.len();
            self.index.insert(code, id);
            self.codes.push(code);
            id
        };
        for row in [rows.start, rows.end] {
            for col in [cols.start, cols.end] {
                let key = (row, col);
                let edges = match self.events.entry(key) {
                    std::collections::btree_map::Entry::Vacant(slot) => {
                        self.remaining = self
                            .remaining
                            .checked_sub(size_of::<(Key, Edges)>())
                            .ok_or(TableError::ResourceLimit)?;
                        slot.insert([0; 4])
                    }
                    std::collections::btree_map::Entry::Occupied(slot) => slot.into_mut(),
                };
                edges[layer] ^= id;
                if *edges == [0; 4] {
                    self.events.remove(&key);
                    self.remaining += size_of::<(Key, Edges)>();
                }
            }
        }
        Ok(())
    }

    fn collect(before: &'a Table, after: &'a Table, max_bytes: usize) -> Result<Self, TableError> {
        let mut sweep = Self {
            codes: vec![""],
            index: BTreeMap::new(),
            events: BTreeMap::new(),
            remaining: max_bytes,
        };
        for (table, layer) in [(before, 0), (after, 2)] {
            if let Some(grid) = table.grid() {
                for (rows, cols, code) in grid.number_format_ranges() {
                    sweep.mark(rows, cols, layer, code)?;
                }
            }
            for ((row, col), code) in table.number_formats() {
                sweep.mark(row..row + 1, col..col + 1, layer + 1, code)?;
            }
        }
        Ok(sweep)
    }

    fn visit(
        self,
        mut work: usize,
        mut emit: impl FnMut(Range<u32>, Range<u32>, Option<&str>) -> Result<bool, TableError>,
    ) -> Result<bool, TableError> {
        let mut active = BTreeMap::new();
        let mut events = self.events.into_iter().peekable();
        while let Some(((row, col), change)) = events.next() {
            let entry = active.entry(col).or_insert([0; 4]);
            toggle(entry, change);
            if *entry == [0; 4] {
                active.remove(&col);
            }
            let Some(&((next, _), _)) = events.peek() else {
                break;
            };
            if next == row {
                continue;
            }
            work = work
                .checked_sub(active.len())
                .ok_or(TableError::ResourceLimit)?;
            let mut left = 0;
            let mut values = [0; 4];
            for (&right, &change) in &active {
                let [base, cell, inherited, explicit] = values;
                let old = if cell == 0 { base } else { cell };
                let target = if explicit == 0 { inherited } else { explicit };
                if target != old && left < right {
                    let code = self.codes.get(target).ok_or(TableError::InvalidLayout)?;
                    if !emit(row..next, left..right, (target != 0).then_some(*code))? {
                        return Ok(false);
                    }
                }
                toggle(&mut values, change);
                left = right;
            }
        }
        if !active.is_empty() {
            return Err(TableError::InvalidLayout);
        }
        Ok(true)
    }
}

fn toggle(values: &mut Edges, other: Edges) {
    for (value, change) in values.iter_mut().zip(other) {
        *value ^= change;
    }
}

/// What a cell with a logical value holds and shows, as in Excel. Files store other words.
pub fn logical_text(value: bool) -> &'static str {
    if value { "TRUE" } else { "FALSE" }
}

impl Table {
    pub fn same_number_formats(&self, other: &Self, max_bytes: usize) -> Result<bool, TableError> {
        if self.number_formats().eq(other.number_formats())
            && self
                .grid()
                .into_iter()
                .flat_map(super::WorksheetGrid::number_format_ranges)
                .eq(other
                    .grid()
                    .into_iter()
                    .flat_map(super::WorksheetGrid::number_format_ranges))
        {
            return Ok(true);
        }
        FormatSweep::collect(self, other, max_bytes)?
            .visit(max_bytes / size_of::<u32>(), |_, _, _| Ok(false))
    }

    /// Report disjoint row bands and the target code. None clears a previous code.
    pub fn number_format_changes(
        &self,
        target: &Self,
        max_bytes: usize,
        mut emit: impl FnMut(Range<u32>, Range<u32>, Option<&str>) -> Result<(), TableError>,
    ) -> Result<(), TableError> {
        FormatSweep::collect(self, target, max_bytes)?.visit(
            max_bytes / size_of::<u32>(),
            |rows, cols, code| {
                emit(rows, cols, code)?;
                Ok(true)
            },
        )?;
        Ok(())
    }

    /// Cells whose content, kind or format differs, in row order. Shared blocks are not read.
    pub fn changed_cells<'a>(&'a self, other: &'a Self) -> impl Iterator<Item = (u32, u32)> + 'a {
        self.cells
            .diff(&other.cells)
            .map(crate::changes::changed_key)
    }

    /// Fonts of single characters. Each run replaces the font of the cell for its bytes.
    pub fn rich_text(&self, row: u32, column: u32) -> &[TextFormat] {
        self.cells
            .entry(&(row, column))
            .and_then(|entry| entry.runs.as_deref())
            .map_or(&[], Vec::as_slice)
    }

    /// Any change of the text removes the runs again.
    pub fn set_rich_text(
        &mut self,
        row: u32,
        column: u32,
        runs: Vec<TextFormat>,
    ) -> Result<(), TableError> {
        if self.rich_text(row, column) == runs {
            return Ok(());
        }
        let invalid = TableError::InvalidCell { row, column };
        let mut entry = self.cells.entry(&(row, column)).ok_or(invalid)?.clone();
        if !runs.is_empty()
            && (entry.data != Data::Text
                || crate::formatting::validate_formats(&entry.cell.text, &runs).is_err())
        {
            return Err(invalid);
        }
        entry.runs = (!runs.is_empty()).then(|| Arc::new(runs));
        self.cells.put((row, column), entry);
        Ok(())
    }

    pub fn same_value(&self, other: &Self, row: u32, column: u32) -> bool {
        let key = (row, column);
        fn input(t: &Table, key: (u32, u32)) -> (&Data, &str, u32, u32) {
            match t.cells.entry(&key) {
                Some(e) => (&e.data, &e.cell.text, e.cell.row_span, e.cell.column_span),
                None => (&Data::Blank, "", 1, 1),
            }
        }
        input(self, key) == input(other, key)
    }

    pub fn allocated_blocks(&self) -> usize {
        self.cells.blocks.len()
    }

    pub fn indexed_cells(&self, kind: CellKind) -> impl Iterator<Item = (u32, u32)> {
        self.cells.blocks.iter().flat_map(move |(&index, block)| {
            block.marked(index, 0..u32::MAX, move |m| m.kinds[kind as usize])
        })
    }

    /// Rows of the 64-row block starting at first_row whose cell in this column has the kind.
    pub fn kind_rows(&self, kind: CellKind, first_row: u32, column: u32) -> u64 {
        let Some(block) = self.cells.blocks.get(&(first_row / BLOCK_ROWS)) else {
            return 0;
        };
        let found = block.marks.binary_search_by_key(&column, |m| m.column);
        found.map_or(0, |at| block.marks[at].kinds[kind as usize])
    }

    /// Columns with a cell of the kind in one block, each with its rows.
    pub fn kind_columns(&self, kind: CellKind, first_row: u32) -> impl Iterator<Item = (u32, u64)> {
        let block = self.cells.blocks.get(&(first_row / BLOCK_ROWS));
        block
            .into_iter()
            .flat_map(|b| &b.marks)
            .map(move |m| (m.column, m.kinds[kind as usize]))
            .filter(|&(_, rows)| rows != 0)
    }

    /// First rows of the blocks that hold any cell.
    pub fn block_rows(&self) -> impl Iterator<Item = u32> {
        self.cells.blocks.keys().map(|index| index * BLOCK_ROWS)
    }

    /// Allocated anchors in row-major order, including styled blanks and merged cells.
    pub fn cells_in(
        &self,
        rows: Range<u32>,
        columns: Range<u32>,
    ) -> impl Iterator<Item = ((u32, u32), &Cell)> {
        self.entries_in(rows, columns)
            .map(|(key, entry)| (key, &entry.cell))
    }

    /// Stored inputs in row order. Formula results belong to the calculation snapshot.
    pub fn inputs_in(
        &self,
        rows: Range<u32>,
        columns: Range<u32>,
    ) -> impl Iterator<Item = ((u32, u32), crate::CalculatedValue)> {
        self.entries_in(rows, columns)
            .filter_map(|(key, entry)| Some((key, entry.input()?)))
    }

    fn entries_at(
        &self,
        first_row: u32,
        column: u32,
        mut rows: u64,
    ) -> impl Iterator<Item = (u32, &Entry)> {
        let block = self.cells.blocks.get(&(first_row / BLOCK_ROWS));
        std::iter::from_fn(move || {
            let block = block?;
            while rows != 0 {
                let row = first_row + rows.trailing_zeros();
                rows &= rows - 1;
                if let Some(entry) = block.entries.get(&(row, column)) {
                    return Some((row, entry));
                }
            }
            None
        })
    }

    /// Formula sources of the masked rows of one block, from top to bottom.
    pub fn formulas_at(
        &self,
        first_row: u32,
        column: u32,
        rows: u64,
    ) -> impl Iterator<Item = (u32, &str)> {
        self.entries_at(first_row, column, rows)
            .filter_map(|(row, entry)| match &entry.data {
                Data::Formula(source) => Some((row, &**source)),
                _ => None,
            })
    }

    /// Cells of the masked rows of one block, from top to bottom.
    pub fn cells_at(
        &self,
        first_row: u32,
        column: u32,
        rows: u64,
    ) -> impl Iterator<Item = (u32, &Cell)> {
        self.entries_at(first_row, column, rows)
            .map(|(row, entry)| (row, &entry.cell))
    }

    /// Stored values of the masked rows of one block. Blank cells and formulas are left out.
    pub fn inputs_at(
        &self,
        first_row: u32,
        column: u32,
        rows: u64,
    ) -> impl Iterator<Item = (u32, crate::CalculatedValue)> {
        self.entries_at(first_row, column, rows)
            .filter_map(|(row, entry)| Some((row, entry.input()?)))
    }

    fn entries_in(
        &self,
        rows: Range<u32>,
        columns: Range<u32>,
    ) -> impl Iterator<Item = (Key, &Entry)> {
        let first = rows.start / BLOCK_ROWS;
        let last = (rows.end.saturating_sub(1) / BLOCK_ROWS).max(first);
        self.cells
            .blocks
            .range(first..=last)
            .flat_map(move |(&index, block)| {
                let base = index * BLOCK_ROWS;
                let start = rows.start.max(base);
                let end = rows.end.min(base.saturating_add(BLOCK_ROWS));
                // Probe rows of a dense block independently so narrow pages skip unrelated columns.
                let by_row = block.entries.len() > BLOCK_ROWS as usize;
                let count = if columns.is_empty() || start >= end {
                    0
                } else if by_row {
                    end - start
                } else {
                    1
                };
                let (left, right) = (columns.start, columns.end);
                (0..count).flat_map(move |offset| {
                    let row = start + offset;
                    let bottom = if by_row { row } else { end - 1 };
                    block
                        .entries
                        .range((row, left)..(bottom, right))
                        .filter_map(move |(&key, value)| {
                            (left <= key.1 && key.1 < right).then_some((key, value))
                        })
                })
            })
    }

    pub fn occupied(
        &self,
        rows: Range<u32>,
        columns: Range<u32>,
    ) -> impl Iterator<Item = (u32, u32)> {
        let first = rows.start / BLOCK_ROWS;
        let last = (rows.end.saturating_sub(1) / BLOCK_ROWS).max(first);
        let blocks = self.cells.blocks.range(first..=last);
        blocks.flat_map(move |(&index, block)| {
            let window = crate::cells::window(index, &rows);
            block.marked(index, columns.clone(), move |m| m.filled() & window)
        })
    }

    pub fn formatted_cells(&self) -> impl Iterator<Item = (u32, u32)> {
        let blocks = self.cells.blocks.iter();
        blocks.flat_map(|(&index, block)| block.marked(index, 0..u32::MAX, |m| m.formatted))
    }

    pub fn number_format(&self, row: u32, column: u32) -> Option<&str> {
        self.cells
            .entry(&(row, column))
            .and_then(|entry| entry.number_format.as_deref())
            .or_else(|| self.grid()?.number_format(row, column))
    }

    /// Explicit single-cell codes. The grid exposes inherited areas without expanding them.
    pub fn number_formats(&self) -> impl Iterator<Item = ((u32, u32), &str)> {
        self.formatted_cells().filter_map(|key| {
            self.cells
                .entry(&key)?
                .number_format
                .as_deref()
                .map(|code| (key, code))
        })
    }

    /// Retain the source code independently of its value. Parsing is a worksheet operation.
    pub fn set_number_format(
        &mut self,
        row: u32,
        column: u32,
        code: Option<String>,
    ) -> Result<(), TableError> {
        self.check_anchor(row, column)?;
        if let Some(s) = &code {
            validate_code(row, column, s)?;
        } else if self
            .grid()
            .is_some_and(|grid| grid.number_format(row, column).is_some())
        {
            self.grid_mut()
                .set_number_format(row..row + 1, column..column + 1, None)?;
        }
        let key = (row, column);
        if self
            .cells
            .entry(&key)
            .and_then(|entry| entry.number_format.as_deref())
            == code.as_deref()
        {
            return Ok(());
        }
        if self.cells.entry(&key).is_some()
            && let Some(block) = self.cells.blocks.get_mut(&(row / BLOCK_ROWS))
            && let Some(entry) = block.entries.get_mut(&key)
        {
            entry.number_format = code.map(Arc::from);
            let formatted = entry.cell.style.is_some() || entry.number_format.is_some();
            let kind = entry.data.kind();
            block.mark(key, Some(kind), formatted);
        } else {
            self.cells.put(
                key,
                Entry {
                    cell: Cell::default(),
                    data: Data::Blank,
                    number_format: code.map(Arc::from),
                    runs: None,
                },
            );
        }
        Ok(())
    }

    pub fn cell_kind(&self, row: u32, column: u32) -> CellKind {
        self.cells
            .data(&(row, column))
            .map_or(CellKind::Blank, Data::kind)
    }

    /// Whether the cell holds text, not a formula, with a line feed.
    pub fn has_line_break(&self, row: u32, column: u32) -> bool {
        let entry = self.cells.entry(&(row, column));
        entry.is_some_and(|e| e.data == Data::Text && e.cell.text.contains('\n'))
    }

    pub fn formula(&self, row: u32, column: u32) -> Option<&str> {
        match self.cells.data(&(row, column))? {
            Data::Formula(source) => Some(source),
            _ => None,
        }
    }

    pub fn value(&self, row: u32, column: u32) -> CellValue {
        let Some(entry) = self.cells.entry(&(row, column)) else {
            return CellValue::Blank;
        };
        match &entry.data {
            Data::Blank => CellValue::Blank,
            Data::Text => CellValue::Text(entry.cell.text.clone()),
            Data::Number(bits) => CellValue::Number(f64::from_bits(*bits)),
            Data::Boolean(value) => CellValue::Boolean(*value),
            Data::Error => CellValue::Error(entry.cell.text.clone()),
            Data::Formula(source) => CellValue::Formula(source.to_string()),
        }
    }

    pub fn set_value(&mut self, row: u32, column: u32, value: CellValue) -> Result<(), TableError> {
        let mut cell = self.cell(row, column).cloned().unwrap_or_default();
        cell.text = match &value {
            CellValue::Blank | CellValue::Formula(_) => String::new(),
            CellValue::Text(s) | CellValue::Error(s) => s.clone(),
            CellValue::Number(number) => number.to_string(),
            CellValue::Boolean(value) => logical_text(*value).into(),
        };
        self.set_typed(row, column, cell, value)
    }

    pub fn set_typed(
        &mut self,
        row: u32,
        column: u32,
        cell: Cell,
        value: CellValue,
    ) -> Result<(), TableError> {
        let data = match value {
            CellValue::Blank if cell.text.is_empty() => Data::Blank,
            CellValue::Text(text) if text == cell.text => Data::Text,
            CellValue::Number(n) if n.is_finite() => Data::Number(n.to_bits()),
            CellValue::Boolean(b) => Data::Boolean(b),
            CellValue::Error(code) if code == cell.text && !code.is_empty() => Data::Error,
            CellValue::Formula(source)
                if source.starts_with('=') && !source[1..].trim().is_empty() =>
            {
                Data::Formula(source.into())
            }
            _ => return Err(TableError::InvalidCell { row, column }),
        };
        self.set_data(row, column, cell, data)
    }
}
