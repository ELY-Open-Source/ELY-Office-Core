use std::collections::BTreeMap;

use super::{Edit, Range, TableError};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct Regions<T>(Vec<Region<T>>);

#[derive(Clone, Debug, Eq, PartialEq)]
struct Region<T> {
    rows: Range<u32>,
    columns: Range<u32>,
    value: T,
    max_end: u32,
}

impl<T: Clone + Eq> Regions<T> {
    pub(super) fn get(&self, row: u32, column: u32) -> Option<&T> {
        let end = self.0.partition_point(|b| b.rows.start <= row);
        let mut blocks = &self.0[..end];
        while let Some((last, rest)) = blocks.split_last() {
            if last.max_end <= row {
                break;
            }
            if rest.last().is_none_or(|b| b.rows.start != last.rows.start) {
                if row < last.rows.end && last.columns.contains(&column) {
                    return Some(&last.value);
                }
                blocks = rest;
                continue;
            }
            // Rectangles starting on the same row have disjoint, ordered column intervals.
            let first = blocks.partition_point(|b| b.rows.start < last.rows.start);
            let (prior, same) = blocks.split_at(first);
            let i = same.partition_point(|b| b.columns.end <= column);
            if let Some(b) = same.get(i)
                && b.columns.start <= column
                && row < b.rows.end
            {
                return Some(&b.value);
            }
            blocks = prior;
        }
        None
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (Range<u32>, Range<u32>, &T)> + '_ {
        self.0
            .iter()
            .map(|b| (b.rows.clone(), b.columns.clone(), &b.value))
    }

    /// Whether every cell has the same value, however the rectangles are cut.
    pub(super) fn covers_same(&self, other: &Self) -> bool {
        const MOST: usize = 1 << 24;
        if self == other {
            return true;
        }
        if self.0.len().saturating_mul(other.0.len()) > MOST {
            return false;
        }
        let size = |rows: &Range<u32>, columns: &Range<u32>| {
            u64::from(rows.end.saturating_sub(rows.start))
                * u64::from(columns.end.saturating_sub(columns.start))
        };
        let total = |regions: &Self| -> u64 {
            let sizes = regions.0.iter().map(|b| size(&b.rows, &b.columns));
            sizes.sum()
        };
        let shared = |a: &Range<u32>, b: &Range<u32>| a.start.max(b.start)..a.end.min(b.end);
        let pairs = self
            .0
            .iter()
            .flat_map(|a| other.0.iter().map(move |b| (a, b)));
        let common: u64 = pairs
            .filter(|(a, b)| a.value == b.value)
            .map(|(a, b)| size(&shared(&a.rows, &b.rows), &shared(&a.columns, &b.columns)))
            .sum();
        common == total(self) && common == total(other)
    }

    pub(super) fn fits(&self, rows: u32, columns: u32) -> bool {
        self.0
            .iter()
            .all(|b| b.rows.end <= rows && b.columns.end <= columns)
    }

    fn normalize(&mut self) {
        self.0
            .sort_unstable_by_key(|b| (b.rows.start, b.rows.end, b.columns.start));
        self.0.dedup_by(|next, last| {
            if next.value != last.value {
                return false;
            }
            if next.rows == last.rows && next.columns.start == last.columns.end {
                last.columns.end = next.columns.end;
                return true;
            }
            false
        });
        self.0
            .sort_unstable_by_key(|b| (b.columns.start, b.columns.end, b.rows.start));
        self.0.dedup_by(|next, last| {
            if next.value != last.value {
                return false;
            }
            if next.columns == last.columns && next.rows.start == last.rows.end {
                last.rows.end = next.rows.end;
                return true;
            }
            false
        });
        self.0
            .sort_unstable_by_key(|b| (b.rows.start, b.columns.start));
        let mut end = 0;
        for block in &mut self.0 {
            end = end.max(block.rows.end);
            block.max_end = end;
        }
    }

    pub(super) fn set(
        &mut self,
        rows: Range<u32>,
        columns: Range<u32>,
        value: Option<T>,
    ) -> Result<(), TableError> {
        if rows.is_empty() || columns.is_empty() {
            return Err(TableError::EmptySpan {
                row: rows.start,
                column: columns.start,
            });
        }
        let ordered = self.0.last().is_none_or(|b| {
            if b.max_end <= rows.start {
                return true;
            }
            if b.rows != rows || b.max_end != rows.end || b.columns.end > columns.start {
                return false;
            }
            let prior = self
                .0
                .partition_point(|block| block.rows.start < rows.start);
            prior == 0 || self.0[prior - 1].max_end <= rows.start
        });
        if ordered {
            if let Some(value) = value {
                if let Some(last) = self.0.last_mut()
                    && last.rows == rows
                    && last.columns.end == columns.start
                    && last.value == value
                {
                    last.columns.end = columns.end;
                    return Ok(());
                }
                if let Some(last) = self.0.last_mut()
                    && last.rows.end == rows.start
                    && last.columns == columns
                    && last.value == value
                {
                    last.rows.end = rows.end;
                    last.max_end = rows.end;
                    return Ok(());
                }
                self.0
                    .try_reserve(1)
                    .map_err(|_| TableError::ResourceLimit)?;
                self.0.push(Region {
                    max_end: rows.end,
                    rows,
                    columns,
                    value,
                });
            }
            return Ok(());
        }
        let (mut result, _) = self.without(&rows, &columns)?;
        if let Some(value) = value {
            result
                .0
                .try_reserve(1)
                .map_err(|_| TableError::ResourceLimit)?;
            result.0.push(Region {
                rows,
                columns,
                value,
                max_end: 0,
            });
        }
        result.normalize();
        *self = result;
        Ok(())
    }

    /// Whether some region covers only a part of the area's rows.
    pub(super) fn differ(&self, rows: &Range<u32>, columns: &Range<u32>) -> bool {
        self.0.iter().any(|b| {
            let (r, c) = (&b.rows, &b.columns);
            r.start < rows.end
                && rows.start < r.end
                && c.start < columns.end
                && columns.start < c.end
                && (r.start > rows.start || r.end < rows.end)
        })
    }

    pub(super) fn reorder(
        &mut self,
        rows: &Range<u32>,
        columns: &Range<u32>,
        place: impl Fn(Range<u32>) -> Vec<Range<u32>>,
    ) -> Result<(), TableError> {
        if !self.differ(rows, columns) {
            return Ok(());
        }
        let (mut result, inside) = self.without(rows, columns)?;
        for region in inside {
            let placed = place(region.rows);
            result
                .0
                .try_reserve(placed.len())
                .map_err(|_| TableError::ResourceLimit)?;
            result.0.extend(placed.into_iter().map(|rows| Region {
                rows,
                columns: region.columns.clone(),
                value: region.value.clone(),
                max_end: 0,
            }));
        }
        result.normalize();
        *self = result;
        Ok(())
    }

    /// The regions outside the area, not yet normalized, and the parts inside it.
    fn without(
        &self,
        rows: &Range<u32>,
        columns: &Range<u32>,
    ) -> Result<(Self, Vec<Region<T>>), TableError> {
        let mut result = Self(Vec::new());
        let mut inside = Vec::new();
        result
            .0
            .try_reserve(self.0.len())
            .map_err(|_| TableError::ResourceLimit)?;
        for (r, c, old) in self.iter() {
            let top = rows.start.max(r.start);
            let bottom = rows.end.min(r.end);
            let left = columns.start.max(c.start);
            let right = columns.end.min(c.end);
            if top >= bottom || left >= right {
                result
                    .0
                    .try_reserve(1)
                    .map_err(|_| TableError::ResourceLimit)?;
                result.0.push(Region {
                    rows: r,
                    columns: c,
                    value: old.clone(),
                    max_end: 0,
                });
                continue;
            }
            // The two full-width strips and two middle strips partition the surviving area.
            result
                .0
                .try_reserve(4)
                .map_err(|_| TableError::ResourceLimit)?;
            for (rows, columns) in [
                (r.start..top, c.clone()),
                (bottom..r.end, c.clone()),
                (top..bottom, c.start..left),
                (top..bottom, right..c.end),
            ] {
                if !rows.is_empty() && !columns.is_empty() {
                    result.0.push(Region {
                        rows,
                        columns,
                        value: old.clone(),
                        max_end: 0,
                    });
                }
            }
            inside
                .try_reserve(1)
                .map_err(|_| TableError::ResourceLimit)?;
            inside.push(Region {
                rows: top..bottom,
                columns: left..right,
                value: old.clone(),
                max_end: 0,
            });
        }
        Ok((result, inside))
    }

    /// Blocks that meet the range, in no particular order.
    fn overlapping(
        &self,
        rows: &Range<u32>,
        columns: &Range<u32>,
    ) -> impl Iterator<Item = &Region<T>> {
        let end = self.0.partition_point(|b| b.rows.start < rows.end);
        self.0[..end]
            .iter()
            .rev()
            .take_while(|b| b.max_end > rows.start)
            .filter(|b| {
                b.rows.end > rows.start
                    && b.columns.start < columns.end
                    && columns.start < b.columns.end
            })
    }

    /// Disjoint parts covering the whole range, with `None` between the stored blocks.
    pub(super) fn pieces(
        &self,
        rows: Range<u32>,
        columns: Range<u32>,
    ) -> Vec<(Range<u32>, Range<u32>, Option<&T>)> {
        let mut blocks: Vec<_> = self.overlapping(&rows, &columns).collect();
        blocks.sort_unstable_by_key(|b| b.rows.start);
        let mut blocks = blocks.into_iter().peekable();
        let mut active = BTreeMap::<u32, &Region<T>>::new();
        let mut edges = vec![rows.start, rows.end];
        for block in self.overlapping(&rows, &columns) {
            edges.push(block.rows.start.max(rows.start));
            edges.push(block.rows.end.min(rows.end));
        }
        edges.sort_unstable();
        edges.dedup();
        let mut parts: Vec<(Range<u32>, Range<u32>, Option<&T>)> = Vec::new();
        let mut previous = 0..0;
        for band in edges.windows(2) {
            let first = parts.len();
            let mut at = columns.start;
            active.retain(|_, block| block.rows.end > band[0]);
            while let Some(block) = blocks.next_if(|b| b.rows.start <= band[0]) {
                active.insert(block.columns.start, block);
            }
            for block in active.values() {
                let start = block.columns.start.max(columns.start);
                let end = block.columns.end.min(columns.end);
                if at < start {
                    parts.push((band[0]..band[1], at..start, None));
                }
                parts.push((band[0]..band[1], start..end, Some(&block.value)));
                at = end;
            }
            if at < columns.end {
                parts.push((band[0]..band[1], at..columns.end, None));
            }
            let same = parts.len() - first == previous.len()
                && parts[previous.clone()]
                    .iter()
                    .zip(&parts[first..])
                    .all(|(a, b)| a.1 == b.1 && a.2 == b.2);
            if same {
                for part in &mut parts[previous.clone()] {
                    part.0.end = band[1];
                }
                parts.truncate(first);
            } else {
                previous = first..parts.len();
            }
        }
        parts
    }

    /// Replace disjoint ranges in one pass.
    pub(super) fn patch(
        &mut self,
        patches: Vec<(Range<u32>, Range<u32>, Option<T>)>,
    ) -> Result<(), TableError> {
        if patches.is_empty() {
            return Ok(());
        }
        let mut index = Regions(
            patches
                .iter()
                .map(|(rows, columns, _)| Region {
                    rows: rows.clone(),
                    columns: columns.clone(),
                    value: (),
                    max_end: 0,
                })
                .collect(),
        );
        index.normalize();
        let mut next = Self(Vec::new());
        next.0
            .try_reserve(self.0.len() + patches.len())
            .map_err(|_| TableError::ResourceLimit)?;
        for block in &self.0 {
            if index
                .overlapping(&block.rows, &block.columns)
                .next()
                .is_none()
            {
                next.0.push(block.clone());
                continue;
            }
            for (rows, columns, patched) in index.pieces(block.rows.clone(), block.columns.clone())
            {
                if patched.is_none() {
                    next.0.push(Region {
                        rows,
                        columns,
                        value: block.value.clone(),
                        max_end: 0,
                    });
                }
            }
        }
        for (rows, columns, value) in patches {
            if let Some(value) = value {
                next.0.push(Region {
                    rows,
                    columns,
                    value,
                    max_end: 0,
                });
            }
        }
        next.normalize();
        *self = next;
        Ok(())
    }

    /// Changes what inserted tracks took from the one before them. `change` also sees what stands behind.
    pub(super) fn adjust(
        &mut self,
        by_row: bool,
        edit: Edit,
        change: impl Fn(&T, Option<&T>) -> Option<T>,
    ) -> Result<(), TableError> {
        let track = |index: u32| {
            let parts = if by_row {
                self.pieces(index..index + 1, 0..u32::MAX)
            } else {
                self.pieces(0..u32::MAX, index..index + 1)
            };
            let along = parts.into_iter().map(|(rows, columns, value)| {
                let span = if by_row { columns } else { rows };
                (span, value)
            });
            along.collect::<Vec<_>>()
        };
        let before = track(edit.at - 1);
        if before.iter().all(|(_, value)| value.is_none()) {
            return Ok(());
        }
        let behind = track(edit.at + edit.count);
        let inserted = edit.at..edit.at + edit.count;
        let mut patches = Vec::new();
        let (mut i, mut j) = (0, 0);
        while let (Some((a, left)), Some((b, right))) = (before.get(i), behind.get(j)) {
            let span = a.start.max(b.start)..a.end.min(b.end);
            if !span.is_empty() {
                let value = left.and_then(|left| change(left, *right));
                if value.as_ref() != *left {
                    patches.push(if by_row {
                        (inserted.clone(), span, value)
                    } else {
                        (span, inserted.clone(), value)
                    });
                }
            }
            i += usize::from(a.end <= b.end);
            j += usize::from(b.end <= a.end);
        }
        self.patch(patches)
    }

    /// The first tracks take what whole tracks across them have. Those reach the end of the sheet.
    pub(super) fn cross(
        &mut self,
        by_row: bool,
        count: u32,
        length: u32,
    ) -> Result<(), TableError> {
        let mut first = Vec::new();
        for (mut rows, mut columns, value) in self.iter() {
            let axis = if by_row { &mut rows } else { &mut columns };
            if axis.end == length && axis.len() > 1 {
                *axis = 0..count;
                first.push(Region {
                    rows,
                    columns,
                    value: value.clone(),
                    max_end: 0,
                });
            }
        }
        if first.is_empty() {
            return Ok(());
        }
        self.0
            .try_reserve(first.len())
            .map_err(|_| TableError::ResourceLimit)?;
        self.0.append(&mut first);
        self.normalize();
        Ok(())
    }

    pub(super) fn resized(&self, by_row: bool, edit: Edit) -> Result<Self, TableError> {
        let mut next = Self(Vec::new());
        next.0
            .try_reserve(self.0.len())
            .map_err(|_| TableError::ResourceLimit)?;
        for (mut rows, mut columns, value) in self.iter() {
            let axis = if by_row { &mut rows } else { &mut columns };
            // Inserted tracks take what stands right before them.
            let grows = edit.insert && edit.at > 0 && axis.end == edit.at;
            let Some(projected) = edit.project(axis)? else {
                continue;
            };
            *axis = projected;
            if grows {
                axis.end += edit.count;
            }
            next.0.push(Region {
                rows,
                columns,
                value: value.clone(),
                max_end: 0,
            });
        }
        next.normalize();
        Ok(next)
    }
}
