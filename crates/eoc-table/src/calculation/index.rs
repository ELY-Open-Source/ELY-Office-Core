use std::collections::BTreeMap;

use eoc_model::{CellAddress as Address, CellRange, CellSet, ObjectId};

use super::formulas::Strip;
use super::{contains, overlaps};

/// Inputs of the formulas that do not belong to a run.
#[derive(Default)]
pub(super) struct Index {
    points: BTreeMap<Address, Vec<Address>>,
    pointed: CellSet,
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
    Row,
    Column,
}

fn point(range: CellRange) -> bool {
    range.column_count == 1 && range.row_count == 1
}

// Split the shorter axis into aligned powers of two. Whole columns need only one bucket.
fn buckets(range: CellRange, mut visit: impl FnMut(Bucket)) {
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

    pub fn clear(&mut self, at: Address) {
        let Some(ranges) = self.by_formula.remove(&at) else {
            return;
        };
        self.ranges -= ranges.len();
        for range in ranges {
            if point(range) {
                let cell = range.start();
                if let Some(users) = self.points.get_mut(&cell) {
                    users.retain(|&user| user != at);
                    if users.is_empty() {
                        self.points.remove(&cell);
                        self.pointed.remove(&cell);
                    }
                }
                continue;
            }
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

    pub fn set(&mut self, at: Address, ranges: Vec<CellRange>) {
        if self.inputs(at) == ranges {
            return;
        }
        self.clear(at);
        for &range in &ranges {
            if point(range) {
                let users = self.points.entry(range.start()).or_default();
                if users.is_empty() {
                    self.pointed.insert(range.start());
                }
                if !users.contains(&at) {
                    users.push(at);
                }
                continue;
            }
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

    /// Formulas with an input of several cells that overlaps the area.
    fn wide(&self, area: CellRange, mut emit: impl FnMut(Address, CellRange)) {
        if self.by_input.is_empty() {
            return;
        }
        for (axis, lines, depth) in [
            (Axis::Row, area.rows(), eoc_model::WORKSHEET_ROWS.ilog2()),
            (
                Axis::Column,
                area.columns(),
                eoc_model::WORKSHEET_COLUMNS.ilog2(),
            ),
        ] {
            for level in 0..=depth {
                let key = |index: u32| Bucket {
                    sheet: area.table,
                    axis,
                    level,
                    index: index >> level,
                };
                let keys = key(lines.start)..=key(lines.end - 1);
                for (&owner, ranges) in self.by_input.range(keys).flat_map(|(_, users)| users) {
                    for &range in ranges.iter().filter(|&&range| overlaps(range, area)) {
                        emit(owner, range);
                    }
                }
            }
        }
    }

    pub fn users_in(&self, area: CellRange, users: &mut CellSet) {
        self.wide(area, |owner, _| {
            users.insert(owner);
        });
        for cell in self.pointed.range(area) {
            users.extend(self.points[&cell].iter().copied());
        }
    }

    pub fn users(&self, cell: Address, users: &mut CellSet) {
        if let Some(direct) = self.points.get(&cell) {
            users.extend(direct.iter().copied());
        }
        self.wide(super::scenario::single(cell), |owner, range| {
            debug_assert!(contains(range, cell));
            users.insert(owner);
        });
    }

    /// Formulas that read any of the changed cells.
    pub fn readers(&self, changed: &[Strip], users: &mut CellSet) {
        for strip in changed {
            let rows = strip.rows
                & self
                    .pointed
                    .rows(strip.table, strip.first_row, strip.column);
            for cell in (Strip { rows, ..*strip }).cells() {
                users.extend(self.points[&cell].iter().copied());
            }
        }
        if self.by_input.is_empty() {
            return;
        }
        // One query per column covers all its changed rows. Only gaps need an exact check.
        let mut columns = BTreeMap::<(ObjectId, u32), Vec<Strip>>::new();
        for strip in changed {
            let list = columns.entry((strip.table, strip.column)).or_default();
            list.push(*strip);
        }
        for ((table, column), mut strips) in columns {
            strips.sort_unstable_by_key(|s| s.first_row);
            // Rows of one block may have been reached in several steps.
            strips.dedup_by(|next, kept| {
                let same = next.first_row == kept.first_row;
                if same {
                    kept.rows |= next.rows;
                }
                same
            });
            let (first, last) = (strips[0].span(), strips[strips.len() - 1].span());
            let area = CellRange {
                table,
                first_row: first.start,
                first_column: column,
                row_count: last.end - first.start,
                column_count: 1,
            };
            self.wide(area, |owner, range| {
                let rows = range.rows();
                let from = strips.partition_point(|s| s.span().end <= rows.start);
                let hit = strips[from..]
                    .iter()
                    .take_while(|s| s.first_row < rows.end)
                    .any(|s| super::formulas::window(s.first_row, &rows) & s.rows != 0);
                if hit {
                    users.insert(owner);
                }
            });
        }
    }
}
