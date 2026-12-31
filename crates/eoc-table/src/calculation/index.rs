use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellAddress as Address, CellRange, ObjectId};

use super::contains;

#[derive(Default)]
pub(super) struct Index {
    by_input: BTreeMap<Bucket, BTreeMap<Address, Vec<CellRange>>>,
    by_formula: BTreeMap<Address, Vec<CellRange>>,
    ranges: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Bucket {
    sheet: ObjectId,
    axis: Axis,
    level: u32,
    index: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Axis {
    Cell(u32),
    Row,
    Column,
}

fn point(cell: Address) -> Bucket {
    Bucket {
        sheet: cell.table,
        axis: Axis::Cell(cell.row),
        level: 0,
        index: cell.column,
    }
}

// Split the shorter axis into aligned powers of two. Whole columns need only one bucket.
fn buckets(range: CellRange, mut visit: impl FnMut(Bucket)) {
    if range.column_count == 1 && range.row_count == 1 {
        visit(point(super::origin(range)));
        return;
    }
    let (axis, mut index, mut remaining) = if range.row_count <= range.column_count {
        (Axis::Row, range.first_row, range.row_count)
    } else {
        (Axis::Column, range.first_column, range.column_count)
    };
    while remaining != 0 {
        let level = index.trailing_zeros().min(remaining.ilog2());
        visit(Bucket {
            sheet: range.table,
            axis,
            level,
            index: index >> level,
        });
        remaining -= 1 << level;
        index += 1 << level;
    }
}

impl Index {
    /// Each range is kept with its formula and in at least one bucket.
    pub fn bytes(&self) -> usize {
        let entry = size_of::<(Address, Vec<CellRange>)>();
        self.by_formula.len() * entry
            + self.ranges * (2 * size_of::<CellRange>() + size_of::<Bucket>() + entry)
    }

    pub fn inputs(&self, at: Address) -> &[CellRange] {
        self.by_formula.get(&at).map_or(&[], Vec::as_slice)
    }

    pub fn users_in(&self, area: CellRange, users: &mut BTreeSet<Address>) {
        let size = u64::from(area.row_count) * u64::from(area.column_count);
        if size <= self.by_formula.len().min(32) as u64 {
            for cell in super::members(area) {
                self.users(cell, users);
            }
            return;
        }
        users.extend(self.by_formula.iter().filter_map(|(&cell, ranges)| {
            ranges
                .iter()
                .any(|&r| super::overlaps(area, r))
                .then_some(cell)
        }));
    }

    pub fn clear(&mut self, at: Address) {
        if let Some(ranges) = self.by_formula.remove(&at) {
            self.ranges -= ranges.len();
            for range in ranges {
                buckets(range, |key| {
                    if let Some(users) = self.by_input.get_mut(&key) {
                        users.remove(&at);
                        if users.is_empty() {
                            self.by_input.remove(&key);
                        }
                    }
                });
            }
        }
    }

    pub fn set(&mut self, at: Address, ranges: Vec<CellRange>) {
        if self.inputs(at) == ranges {
            return;
        }
        self.clear(at);
        for &range in &ranges {
            buckets(range, |key| {
                self.by_input
                    .entry(key)
                    .or_default()
                    .entry(at)
                    .or_default()
                    .push(range);
            });
        }
        self.ranges += ranges.len();
        self.by_formula.insert(at, ranges);
    }

    pub fn users(&self, cell: Address, users: &mut BTreeSet<Address>) {
        if let Some(direct) = self.by_input.get(&point(cell)) {
            users.extend(direct.keys().copied());
        }
        for (axis, coordinate, depth) in [
            (Axis::Row, cell.row, eoc_model::WORKSHEET_ROWS.ilog2()),
            (
                Axis::Column,
                cell.column,
                eoc_model::WORKSHEET_COLUMNS.ilog2(),
            ),
        ] {
            for level in 0..=depth {
                let key = Bucket {
                    sheet: cell.table,
                    axis,
                    level,
                    index: coordinate >> level,
                };
                if let Some(entries) = self.by_input.get(&key) {
                    users.extend(entries.iter().filter_map(|(&owner, ranges)| {
                        ranges.iter().any(|&r| contains(r, cell)).then_some(owner)
                    }));
                }
            }
        }
    }
}
