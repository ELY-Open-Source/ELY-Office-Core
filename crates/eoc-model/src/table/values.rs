use std::collections::BTreeMap;
use std::ops::{Index, Range, RangeInclusive};
use std::sync::Arc;

use perennial::ordmap::DiffItem;
use perennial::{OrdMap, OrdSet};

use super::{Cell, Table, TableError};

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
const BLOCK_ROWS: u32 = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Entry {
    cell: Cell,
    data: Data,
    number_format: Option<Arc<str>>,
}

// Row blocks retain ordered sparse anchors, including the text projections used by shared tables.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Cells {
    blocks: OrdMap<u32, OrdMap<Key, Entry>>,
    kinds: OrdSet<(CellKind, Key)>,
    formatted: OrdSet<Key>,
}

impl Index<&Key> for Cells {
    type Output = Cell;

    fn index(&self, key: &Key) -> &Cell {
        &self.blocks[&(key.0 / BLOCK_ROWS)][key].cell
    }
}

impl Cells {
    #[cfg(test)]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        self.blocks.ptr_eq(&other.blocks)
    }

    fn entry(&self, key: &Key) -> Option<&Entry> {
        self.blocks.get(&(key.0 / BLOCK_ROWS))?.get(key)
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
        size_of::<(Key, Entry)>()
            + entry.cell.text.len()
            + formula
            + entry.number_format.as_ref().map_or(0, |code| code.len())
    }

    pub(super) fn total_bytes(&self) -> usize {
        self.blocks
            .values()
            .flat_map(|block| block.values())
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
            .flat_map(|block| block.iter().map(|(key, entry)| (key, &entry.cell)))
    }

    pub(super) fn range(&self, range: RangeInclusive<Key>) -> impl Iterator<Item = (&Key, &Cell)> {
        self.blocks
            .range(range.start().0 / BLOCK_ROWS..=range.end().0 / BLOCK_ROWS)
            .flat_map(move |(_, block)| block.range(range.clone()).map(|(key, e)| (key, &e.cell)))
    }

    pub(super) fn insert(&mut self, key: Key, cell: Cell, data: Data) {
        let number_format = self.entry(&key).and_then(|e| e.number_format.clone());
        self.put(
            key,
            Entry {
                cell,
                data,
                number_format,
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
        let old = if let Some(cells) = self.blocks.get_mut(&block) {
            cells.insert(key, entry)
        } else {
            let mut cells = OrdMap::new();
            cells.insert(key, entry);
            self.blocks.insert(block, cells);
            None
        };
        if old.as_ref().is_none_or(|e| e.data.kind() != kind) {
            if let Some(entry) = old {
                self.kinds.remove(&(entry.data.kind(), key));
            }
            self.kinds.insert((kind, key));
        }
        if formatted != self.formatted.contains(&key) {
            if formatted {
                self.formatted.insert(key);
            } else {
                self.formatted.remove(&key);
            }
        }
    }

    pub(super) fn remove(&mut self, key: &Key) -> Option<Cell> {
        let block = key.0 / BLOCK_ROWS;
        let cells = self.blocks.get_mut(&block)?;
        let old = cells.remove(key)?;
        if cells.is_empty() {
            self.blocks.remove(&block);
        }
        self.kinds.remove(&(old.data.kind(), *key));
        if old.cell.style.is_some() || old.number_format.is_some() {
            self.formatted.remove(key);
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
                } => updated = Some(a.diff(b)),
            }
            added
                .into_iter()
                .flat_map(|b| b.iter())
                .map(|(k, e)| DiffItem::Add(k, &e.cell))
                .chain(
                    removed
                        .into_iter()
                        .flat_map(|b| b.iter())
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
        self.cells
            .kinds
            .range((kind, (0, 0))..=(kind, (u32::MAX, u32::MAX)))
            .map(|&(_, key)| key)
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
        use crate::CalculatedValue as Value;
        self.entries_in(rows, columns).filter_map(|(key, entry)| {
            let value = match &entry.data {
                Data::Number(bits) => Value::Number(f64::from_bits(*bits)),
                Data::Boolean(b) => Value::Boolean(*b),
                Data::Text => Value::Text(entry.cell.text.clone()),
                Data::Error => Value::Error(entry.cell.text.clone()),
                Data::Blank | Data::Formula(_) => return None,
            };
            Some((key, value))
        })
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
                let by_row = block.len() > BLOCK_ROWS as usize;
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
        self.entries_in(rows, columns)
            .filter_map(|(key, entry)| (entry.data != Data::Blank).then_some(key))
    }

    pub fn formatted_cells(&self) -> impl Iterator<Item = (u32, u32)> {
        self.cells.formatted.iter().copied()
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
        if let Some(entry) = self
            .cells
            .blocks
            .get_mut(&(row / BLOCK_ROWS))
            .and_then(|block| block.get_mut(&key))
        {
            entry.number_format = code.map(Arc::from);
            if entry.cell.style.is_some() || entry.number_format.is_some() {
                self.cells.formatted.insert(key);
            } else {
                self.cells.formatted.remove(&key);
            }
        } else {
            self.cells.put(
                key,
                Entry {
                    cell: Cell::default(),
                    data: Data::Blank,
                    number_format: code.map(Arc::from),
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
            CellValue::Boolean(value) => if *value { "TRUE" } else { "FALSE" }.into(),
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
