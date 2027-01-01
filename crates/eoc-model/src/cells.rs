//! Ordered maps of cells for calculation. Filled columns share row masks instead of one tree node per cell.
use std::collections::BTreeSet;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use perennial::OrdMap;

use crate::{CellAddress, CellRange, ObjectId};

/// Rows in one block, which is also the width of a strip's mask.
pub const BLOCK_ROWS: u32 = 64;
const BAND: u32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Spot {
    table: ObjectId,
    block: u32,
    band: u32,
}

impl Spot {
    fn of(cell: CellAddress) -> Self {
        Self {
            table: cell.table,
            block: cell.row / BLOCK_ROWS,
            band: cell.column / BAND,
        }
    }

    fn line(self) -> (ObjectId, u32) {
        (self.table, self.block)
    }
}

/// The cells of one column in one block of rows. Values follow the set bits of the mask.
#[derive(Clone, Debug, PartialEq)]
struct Strip<V> {
    column: u32,
    rows: u64,
    values: Vec<V>,
}

fn rank(rows: u64, bit: u32) -> usize {
    (rows & ((1 << bit) - 1)).count_ones() as usize
}

/// The bits that lie in the rows, for the block that starts at the first row.
pub fn block_window(first_row: u32, rows: &Range<u32>) -> u64 {
    window(first_row / BLOCK_ROWS, rows)
}

/// The bits of a block's mask that lie in the rows.
pub(crate) fn window(block: u32, rows: &Range<u32>) -> u64 {
    let base = block * BLOCK_ROWS;
    let start = rows.start.saturating_sub(base);
    let end = rows.end.saturating_sub(base).min(BLOCK_ROWS);
    if start >= end {
        return 0;
    }
    (u64::MAX << start) & (u64::MAX >> (BLOCK_ROWS - end))
}

/// A borrowed strip: the first row of its block, its mask and the values of the set bits.
#[derive(Debug)]
pub struct Cells<'a, V> {
    pub table: ObjectId,
    pub first_row: u32,
    pub column: u32,
    pub rows: u64,
    pub values: &'a [V],
}

impl<V> Clone for Cells<'_, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V> Copy for Cells<'_, V> {}

impl<'a, V> Cells<'a, V> {
    pub fn get(&self, row: u32) -> Option<&'a V> {
        let bit = row - self.first_row;
        (self.rows >> bit & 1 == 1).then(|| &self.values[rank(self.rows, bit)])
    }
}

type Block<V> = Vec<Strip<V>>;

pub struct CellMap<V> {
    blocks: OrdMap<Spot, Arc<Block<V>>>,
    len: usize,
}

/// An ordered set of cells in the same blocks.
#[derive(Clone, Default, PartialEq)]
pub struct CellSet(CellMap<()>);

impl Eq for CellSet {}

impl<V> Default for CellMap<V> {
    fn default() -> Self {
        Self {
            blocks: OrdMap::new(),
            len: 0,
        }
    }
}

impl<V> Clone for CellMap<V> {
    fn clone(&self) -> Self {
        Self {
            blocks: self.blocks.clone(),
            len: self.len,
        }
    }
}

impl<V: Clone + PartialEq> PartialEq for CellMap<V> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len
            && (self.ptr_eq(other)
                || self
                    .blocks
                    .iter()
                    .zip(other.blocks.iter())
                    .all(|((a, x), (b, y))| a == b && (Arc::ptr_eq(x, y) || x == y)))
    }
}

impl<V: Clone + fmt::Debug> fmt::Debug for CellMap<V> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_map().entries(self.iter()).finish()
    }
}

/// Row-major cells of one block row, whose bands may be split over several entries.
struct Line<'a, V> {
    table: ObjectId,
    base: u32,
    strips: Vec<(&'a Strip<V>, u64)>,
    present: u64,
    next: usize,
}

impl<'a, V> Iterator for Line<'a, V> {
    type Item = (CellAddress, &'a V);

    fn next(&mut self) -> Option<Self::Item> {
        while self.present != 0 {
            let bit = self.present.trailing_zeros();
            while let Some(&(strip, rows)) = self.strips.get(self.next) {
                self.next += 1;
                if rows >> bit & 1 == 1 {
                    let cell = CellAddress {
                        table: self.table,
                        row: self.base + bit,
                        column: strip.column,
                    };
                    return Some((cell, &strip.values[rank(strip.rows, bit)]));
                }
            }
            self.next = 0;
            self.present &= self.present - 1;
        }
        None
    }
}

impl<V: Clone> CellMap<V> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        self.blocks.ptr_eq(&other.blocks)
    }

    fn find(&self, cell: CellAddress) -> Option<(&Strip<V>, u32)> {
        let block = self.blocks.get(&Spot::of(cell))?;
        let at = block
            .binary_search_by_key(&cell.column, |s| s.column)
            .ok()?;
        let bit = cell.row % BLOCK_ROWS;
        (block[at].rows >> bit & 1 == 1).then_some((&block[at], bit))
    }

    pub fn get(&self, cell: &CellAddress) -> Option<&V> {
        let (strip, bit) = self.find(*cell)?;
        Some(&strip.values[rank(strip.rows, bit)])
    }

    pub fn contains_key(&self, cell: &CellAddress) -> bool {
        self.find(*cell).is_some()
    }

    pub fn insert(&mut self, cell: CellAddress, value: V) -> Option<V> {
        let spot = Spot::of(cell);
        let bit = cell.row % BLOCK_ROWS;
        let Some(block) = self.blocks.get_mut(&spot) else {
            let strip = Strip {
                column: cell.column,
                rows: 1 << bit,
                values: vec![value],
            };
            self.blocks.insert(spot, Arc::new(vec![strip]));
            self.len += 1;
            return None;
        };
        let block = Arc::make_mut(block);
        let at = match block.binary_search_by_key(&cell.column, |s| s.column) {
            Ok(at) => at,
            Err(at) => {
                let strip = Strip {
                    column: cell.column,
                    rows: 0,
                    values: Vec::new(),
                };
                block.insert(at, strip);
                at
            }
        };
        let strip = &mut block[at];
        let slot = rank(strip.rows, bit);
        if strip.rows >> bit & 1 == 1 {
            return Some(std::mem::replace(&mut strip.values[slot], value));
        }
        strip.rows |= 1 << bit;
        strip.values.insert(slot, value);
        self.len += 1;
        None
    }

    pub fn remove(&mut self, cell: &CellAddress) -> Option<V> {
        self.find(*cell)?;
        let spot = Spot::of(*cell);
        let bit = cell.row % BLOCK_ROWS;
        let block = Arc::make_mut(self.blocks.get_mut(&spot)?);
        let at = block
            .binary_search_by_key(&cell.column, |s| s.column)
            .ok()?;
        let strip = &mut block[at];
        let value = strip.values.remove(rank(strip.rows, bit));
        strip.rows &= !(1 << bit);
        if strip.rows == 0 {
            block.remove(at);
            if block.is_empty() {
                self.blocks.remove(&spot);
            }
        }
        self.len -= 1;
        Some(value)
    }

    /// Removes the masked cells of one strip.
    pub fn remove_rows(&mut self, table: ObjectId, first_row: u32, column: u32, rows: u64) {
        let spot = Spot::of(CellAddress {
            table,
            row: first_row,
            column,
        });
        let Some(block) = self.blocks.get(&spot) else {
            return;
        };
        let shared = shared_rows(block, column, rows);
        if shared == 0 {
            return;
        }
        self.len -= shared.count_ones() as usize;
        let mut next = Block::clone(block);
        if let Ok(at) = next.binary_search_by_key(&column, |s| s.column) {
            let rows = next[at].rows & !shared;
            if rows == 0 {
                next.remove(at);
            } else {
                next[at].values = pick(&next[at], rows);
                next[at].rows = rows;
            }
        }
        if next.is_empty() {
            self.blocks.remove(&spot);
        } else {
            self.blocks.insert(spot, Arc::new(next));
        }
    }

    /// Replaces the masked cells of one strip. Values follow the set bits.
    pub fn put(&mut self, table: ObjectId, first_row: u32, column: u32, rows: u64, values: Vec<V>) {
        assert_eq!(first_row % BLOCK_ROWS, 0);
        assert_eq!(rows.count_ones() as usize, values.len());
        if rows == 0 {
            return;
        }
        let spot = Spot::of(CellAddress {
            table,
            row: first_row,
            column,
        });
        let strip = Strip {
            column,
            rows,
            values,
        };
        let Some(block) = self.blocks.get_mut(&spot) else {
            self.len += strip.values.len();
            self.blocks.insert(spot, Arc::new(vec![strip]));
            return;
        };
        let block = Arc::make_mut(block);
        match block.binary_search_by_key(&column, |s| s.column) {
            Err(at) => {
                self.len += strip.values.len();
                block.insert(at, strip);
            }
            Ok(at) => {
                let old = &mut block[at];
                self.len += (rows & !old.rows).count_ones() as usize;
                if old.rows & !rows == 0 {
                    *old = strip;
                    return;
                }
                let kept = std::mem::take(&mut old.values);
                let (mut kept, mut added) = (kept.into_iter(), strip.values.into_iter());
                let all = old.rows | rows;
                let mut merged = Vec::with_capacity(all.count_ones() as usize);
                let mut rest = all;
                while rest != 0 {
                    let bit = rest.isolate_lowest_one();
                    let previous = (old.rows & bit != 0).then(|| kept.next()).flatten();
                    let value = if rows & bit != 0 {
                        added.next()
                    } else {
                        previous
                    };
                    merged.extend(value);
                    rest &= rest - 1;
                }
                old.rows = all;
                old.values = merged;
            }
        }
    }

    /// Adds every cell of the other map and replaces values present in both.
    pub fn merge(&mut self, other: &Self) {
        if self.is_empty() {
            *self = other.clone();
            return;
        }
        for (&spot, block) in other.blocks.iter() {
            let own = self.blocks.get(&spot);
            if own.is_some_and(|own| Arc::ptr_eq(own, block)) {
                continue;
            }
            if own.is_none_or(|own| covers(block, own)) {
                let old = own.map_or(0, |own| size(own));
                self.len = self.len - old + size(block);
                self.blocks.insert(spot, Arc::clone(block));
                continue;
            }
            for strip in block.iter() {
                self.put(
                    spot.table,
                    spot.block * BLOCK_ROWS,
                    strip.column,
                    strip.rows,
                    strip.values.clone(),
                );
            }
        }
    }

    pub fn remove_table(&mut self, table: ObjectId) {
        let first = Spot {
            table,
            block: 0,
            band: 0,
        };
        let spots: Vec<_> = self
            .blocks
            .range(first..)
            .map(|(spot, _)| *spot)
            .take_while(|spot| spot.table == table)
            .collect();
        for spot in spots {
            self.len -= self.blocks.remove(&spot).map_or(0, |block| size(&block));
        }
    }

    /// Removes every cell that the other map holds.
    pub fn subtract(&mut self, cells: &CellSet) {
        let other = &cells.0;
        if self.blocks.len() > other.blocks.len() {
            for (spot, block) in other.blocks.iter() {
                let Some(own) = self.blocks.get(spot) else {
                    continue;
                };
                let next = without(own, block);
                let left = next.as_ref().map_or(size(own), size);
                self.len -= size(own) - left;
                match next {
                    Some(rest) if rest.is_empty() => drop(self.blocks.remove(spot)),
                    Some(rest) => drop(self.blocks.insert(*spot, Arc::new(rest))),
                    None => {}
                }
            }
            return;
        }
        let mut kept = Self::new();
        for (&spot, own) in self.blocks.iter() {
            let next = match other.blocks.get(&spot) {
                Some(block) => without(own, block).map(Arc::new),
                None => None,
            };
            let block = next.unwrap_or_else(|| Arc::clone(own));
            if !block.is_empty() {
                kept.len += size(&block);
                kept.blocks.insert(spot, block);
            }
        }
        *self = kept;
    }

    fn lines(&self, area: Option<CellRange>) -> impl Iterator<Item = Line<'_, V>> {
        let first = area.map(|a| Spot::of(a.start()));
        let mut blocks = match first {
            Some(spot) => self.blocks.range(Spot { band: 0, ..spot }..),
            None => self.blocks.range(..),
        }
        .take_while(move |(spot, _)| {
            area.is_none_or(|a| spot.table == a.table && spot.block * BLOCK_ROWS < a.rows().end)
        })
        .peekable();
        std::iter::from_fn(move || {
            let spot = *blocks.peek()?.0;
            let mask = area.map_or(u64::MAX, |a| window(spot.block, &a.rows()));
            let mut line = Line {
                table: spot.table,
                base: spot.block * BLOCK_ROWS,
                strips: Vec::new(),
                present: 0,
                next: 0,
            };
            while let Some((_, block)) = blocks.next_if(|(other, _)| other.line() == spot.line()) {
                for strip in block.iter() {
                    let rows = strip.rows & mask;
                    if rows != 0 && area.is_none_or(|a| a.columns().contains(&strip.column)) {
                        line.strips.push((strip, rows));
                        line.present |= rows;
                    }
                }
            }
            Some(line)
        })
    }

    /// Cells in address order.
    pub fn iter(&self) -> impl Iterator<Item = (CellAddress, &V)> {
        self.lines(None).flatten()
    }

    pub fn keys(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.iter().map(|(cell, _)| cell)
    }

    pub fn first(&self) -> Option<CellAddress> {
        self.keys().next()
    }

    pub fn range(&self, area: CellRange) -> impl Iterator<Item = (CellAddress, &V)> {
        self.lines(Some(area)).flatten()
    }

    pub fn table(&self, table: ObjectId) -> impl Iterator<Item = (CellAddress, &V)> {
        self.range(CellRange {
            table,
            first_row: 0,
            first_column: 0,
            row_count: u32::MAX,
            column_count: u32::MAX,
        })
    }

    /// Strips in block order, then by column. Rows outside the block's mask are absent.
    pub fn strips(&self) -> impl Iterator<Item = Cells<'_, V>> {
        self.blocks
            .iter()
            .flat_map(|(&spot, block)| block.iter().map(move |strip| cells(spot, strip)))
    }

    pub fn strip(&self, table: ObjectId, row: u32, column: u32) -> Option<Cells<'_, V>> {
        let spot = Spot::of(CellAddress { table, row, column });
        let block = self.blocks.get(&spot)?;
        let at = block.binary_search_by_key(&column, |s| s.column).ok()?;
        Some(cells(spot, &block[at]))
    }

    pub fn intersects(&self, area: CellRange) -> bool {
        self.lines(Some(area)).any(|line| line.present != 0)
    }
}

fn size<V>(block: &Block<V>) -> usize {
    block.iter().map(|s| s.values.len()).sum()
}

fn shared_rows<V>(block: &Block<V>, column: u32, rows: u64) -> u64 {
    block
        .binary_search_by_key(&column, |s| s.column)
        .map_or(0, |at| block[at].rows & rows)
}

/// None when the blocks share no cell.
fn without<V: Clone, W>(own: &Block<V>, other: &Block<W>) -> Option<Block<V>> {
    let mut removed = false;
    let mut next = Vec::new();
    for strip in own {
        let shared = shared_rows(other, strip.column, strip.rows);
        removed |= shared != 0;
        let rows = strip.rows & !shared;
        if rows != 0 {
            next.push(Strip {
                column: strip.column,
                rows,
                values: pick(strip, rows),
            });
        }
    }
    removed.then_some(next)
}

fn covers<V>(block: &Block<V>, other: &Block<V>) -> bool {
    other
        .iter()
        .all(|s| shared_rows(block, s.column, s.rows) == s.rows)
}

fn cells<V>(spot: Spot, strip: &Strip<V>) -> Cells<'_, V> {
    Cells {
        table: spot.table,
        first_row: spot.block * BLOCK_ROWS,
        column: strip.column,
        rows: strip.rows,
        values: &strip.values,
    }
}

fn pick<V: Clone>(strip: &Strip<V>, rows: u64) -> Vec<V> {
    if rows == strip.rows {
        return strip.values.clone();
    }
    let mut values = Vec::with_capacity(rows.count_ones() as usize);
    let mut rest = rows;
    while rest != 0 {
        values.push(strip.values[rank(strip.rows, rest.trailing_zeros())].clone());
        rest &= rest - 1;
    }
    values
}

impl CellSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.0.len
    }

    pub fn is_empty(&self) -> bool {
        self.0.len == 0
    }

    pub fn contains(&self, cell: &CellAddress) -> bool {
        self.0.contains_key(cell)
    }

    /// Whether the cell was absent.
    pub fn insert(&mut self, cell: CellAddress) -> bool {
        self.0.insert(cell, ()).is_none()
    }

    /// Whether the cell was present.
    pub fn remove(&mut self, cell: &CellAddress) -> bool {
        self.0.remove(cell).is_some()
    }

    pub fn first(&self) -> Option<CellAddress> {
        self.iter().next()
    }

    pub fn pop_first(&mut self) -> Option<CellAddress> {
        let cell = self.first()?;
        self.remove(&cell);
        Some(cell)
    }

    /// Cells in address order.
    pub fn iter(&self) -> impl Iterator<Item = CellAddress> + '_ {
        self.0.keys()
    }

    pub fn range(&self, area: CellRange) -> impl Iterator<Item = CellAddress> + '_ {
        self.0.range(area).map(|(cell, ())| cell)
    }

    pub fn table(&self, table: ObjectId) -> impl Iterator<Item = CellAddress> + '_ {
        self.0.table(table).map(|(cell, ())| cell)
    }

    pub fn strips(&self) -> impl Iterator<Item = Cells<'_, ()>> {
        self.0.strips()
    }

    /// Every table with a cell in the set, once.
    pub fn tables(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let mut last = None;
        self.strips()
            .map(|strip| strip.table)
            .filter(move |&table| last.replace(table) != Some(table))
    }

    /// Rows of this column that belong to the set, in the 64-row block that holds the row.
    pub fn rows(&self, table: ObjectId, row: u32, column: u32) -> u64 {
        self.0.strip(table, row, column).map_or(0, |s| s.rows)
    }

    /// Adds rows of one block and returns those that were absent.
    pub fn insert_rows(&mut self, table: ObjectId, first_row: u32, column: u32, rows: u64) -> u64 {
        let added = rows & !self.rows(table, first_row, column);
        let values = vec![(); added.count_ones() as usize];
        self.0.put(table, first_row, column, added, values);
        added
    }

    pub fn remove_rows(&mut self, table: ObjectId, first_row: u32, column: u32, rows: u64) {
        self.0.remove_rows(table, first_row, column, rows);
    }

    pub fn intersects(&self, area: CellRange) -> bool {
        self.0.intersects(area)
    }

    pub fn merge(&mut self, other: &Self) {
        self.0.merge(&other.0);
    }

    pub fn subtract(&mut self, other: &Self) {
        self.0.subtract(other);
    }

    /// The cells that both sets hold.
    pub fn common(&self, other: &Self) -> Self {
        let mut found = Self::new();
        let (few, many) = if self.0.blocks.len() <= other.0.blocks.len() {
            (&self.0, &other.0)
        } else {
            (&other.0, &self.0)
        };
        for (&spot, block) in few.blocks.iter() {
            let Some(own) = many.blocks.get(&spot) else {
                continue;
            };
            if Arc::ptr_eq(own, block) {
                found.0.len += size(block);
                found.0.blocks.insert(spot, Arc::clone(block));
                continue;
            }
            for strip in block.iter() {
                let rows = shared_rows(own, strip.column, strip.rows);
                found.insert_rows(spot.table, spot.block * BLOCK_ROWS, strip.column, rows);
            }
        }
        found
    }
}

impl fmt::Debug for CellSet {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_set().entries(self.iter()).finish()
    }
}

impl PartialEq<BTreeSet<CellAddress>> for CellSet {
    fn eq(&self, other: &BTreeSet<CellAddress>) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter().copied())
    }
}

impl<const N: usize> From<[CellAddress; N]> for CellSet {
    fn from(cells: [CellAddress; N]) -> Self {
        cells.into_iter().collect()
    }
}

impl<V: Clone> From<&CellMap<V>> for CellSet {
    fn from(cells: &CellMap<V>) -> Self {
        let mut set = Self::new();
        for strip in cells.strips() {
            set.insert_rows(strip.table, strip.first_row, strip.column, strip.rows);
        }
        set
    }
}

impl<V: Clone> Extend<(CellAddress, V)> for CellMap<V> {
    fn extend<I: IntoIterator<Item = (CellAddress, V)>>(&mut self, items: I) {
        for (cell, value) in items {
            self.insert(cell, value);
        }
    }
}

impl Extend<CellAddress> for CellSet {
    fn extend<I: IntoIterator<Item = CellAddress>>(&mut self, items: I) {
        for cell in items {
            self.insert(cell);
        }
    }
}

impl<V: Clone> FromIterator<(CellAddress, V)> for CellMap<V> {
    fn from_iter<I: IntoIterator<Item = (CellAddress, V)>>(items: I) -> Self {
        let mut map = Self::new();
        map.extend(items);
        map
    }
}

impl FromIterator<CellAddress> for CellSet {
    fn from_iter<I: IntoIterator<Item = CellAddress>>(items: I) -> Self {
        let mut set = Self::new();
        set.extend(items);
        set
    }
}

#[cfg(test)]
mod tests;
