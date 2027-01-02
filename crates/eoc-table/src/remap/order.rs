use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{
    Capability, CellAddress, CellRange, DiagnosticKind, Document, FilterCondition, Model,
    ModelError, Snapshot, Transaction,
};

use super::keys::Keys;
use super::{Change, Result, Tables, contains, intersection, table};
use crate::workbook::is_protected;

/// Absolute zero-based key column. Empty cells follow populated cells in both directions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SortKey {
    pub column: u32,
    pub descending: bool,
}

/// Runs of old rows, each with the new row of its first member.
#[derive(Default)]
pub(super) struct Order {
    runs: Vec<(Range<u32>, u32)>,
    pub(super) comparisons: usize,
}

impl Order {
    fn add(&mut self, start: u32, end: u32, target: u32) -> Result<()> {
        if start >= end {
            return Ok(());
        }
        if let Some((previous, at)) = self.runs.last_mut()
            && previous.end == start
            && *at + (start - previous.start) == target
        {
            previous.end = end;
        } else {
            self.runs
                .try_reserve(1)
                .map_err(|_| ModelError::ResourceLimit)?;
            self.runs.push((start..end, target));
        }
        Ok(())
    }

    pub(super) fn target(&self, row: u32) -> u32 {
        let i = self.runs.partition_point(|(old, _)| old.end <= row);
        self.runs
            .get(i)
            .filter(|(old, _)| old.contains(&row))
            .map_or(row, |(old, at)| *at + (row - old.start))
    }

    pub(super) fn portions(
        &self,
        original: CellRange,
    ) -> impl Iterator<Item = (CellRange, CellRange)> + '_ {
        let start = original.first_row;
        let end = start + original.row_count;
        let i = self.runs.partition_point(|(old, _)| old.end <= start);
        self.runs[i..]
            .iter()
            .take_while(move |(old, _)| old.start < end)
            .map(move |(old, at)| {
                let first_row = start.max(old.start);
                let row_count = end.min(old.end) - first_row;
                let from = CellRange {
                    first_row,
                    row_count,
                    ..original
                };
                let to = CellRange {
                    first_row: *at + (first_row - old.start),
                    ..from
                };
                (from, to)
            })
    }

    /// New rows with the old row of the first of them, from top to bottom.
    pub(super) fn moves(&self) -> Vec<(Range<u32>, u32)> {
        let mut moves: Vec<_> = self
            .runs
            .iter()
            .map(|(old, at)| (*at..at + (old.end - old.start), old.start))
            .collect();
        moves.sort_unstable_by_key(|(new, _)| new.start);
        moves
    }

    fn prepare(mut self, range: CellRange) -> Result<Self> {
        self.runs.sort_unstable_by_key(|(old, _)| old.start);
        let mut edge = range.first_row;
        for (old, _) in &self.runs {
            if old.start != edge {
                return Err(ModelError::InvalidRange(range));
            }
            edge = old.end;
        }
        if edge != range.first_row + range.row_count {
            return Err(ModelError::InvalidRange(range));
        }
        Ok(self)
    }

    fn apply(self, tx: &mut Transaction<'_>, range: CellRange) -> Result<()> {
        self.prepare(range)?.publish(tx, range, Tables::new())
    }

    fn apply_sort(self, tx: &mut Transaction<'_>, range: CellRange) -> Result<()> {
        let plans = self.project_filters(tx.model(), range)?;
        self.publish(tx, range, plans)
    }

    fn publish(self, tx: &mut Transaction<'_>, range: CellRange, plans: Tables) -> Result<()> {
        if self.runs.iter().all(|(old, new)| old.start == *new) {
            return Ok(());
        }
        Change::Rows {
            range,
            order: &self,
        }
        .apply(tx, plans)
    }

    // Project runs of excluded rows through the same pieces as the cells, including sparse gaps.
    fn excluded(&self, range: CellRange, old: &[Range<u32>]) -> Result<Vec<Range<u32>>> {
        let mut spans = Vec::new();
        for span in old {
            let source = CellRange {
                first_row: span.start,
                row_count: span.end - span.start,
                ..range
            };
            for (_, dest) in self.portions(source) {
                spans
                    .try_reserve(1)
                    .map_err(|_| ModelError::ResourceLimit)?;
                spans.push(dest.first_row..dest.first_row + dest.row_count);
            }
        }
        spans.sort_unstable_by_key(|r| r.start);
        spans.dedup_by(|next, previous| {
            if next.start > previous.end {
                return false;
            }
            previous.end = previous.end.max(next.end);
            true
        });
        Ok(spans)
    }

    fn project_filters(&self, model: &Model, range: CellRange) -> Result<Tables> {
        let sheet = table(model, range.table)?;
        let rows = range.first_row..range.first_row + range.row_count;
        let columns = range.first_column..range.first_column + range.column_count;
        let mut updated = None;
        for (index, filter) in sheet.filters().iter().enumerate() {
            if rows.start >= filter.rows.end || rows.end <= filter.rows.start {
                continue;
            }
            let affected = filter
                .criteria
                .iter()
                .filter(|rule| columns.contains(&(filter.columns.start + rule.column)))
                .count();
            if affected == 0 {
                continue;
            }
            if affected != filter.criteria.len() || rows != (filter.rows.start + 1..filter.rows.end)
            {
                return Err(ModelError::InvalidRange(range));
            }
            if filter
                .criteria
                .iter()
                .any(|c| matches!(c.condition, FilterCondition::Preserved))
            {
                return Err(ModelError::ReadOnly);
            }
            let excluded = self.excluded(range, &filter.excluded)?;
            if excluded != filter.excluded {
                updated.get_or_insert_with(|| sheet.filters().to_vec())[index].excluded = excluded;
            }
        }
        let mut plans = Tables::new();
        if let Some(filters) = updated {
            let mut next = sheet.clone();
            next.set_filters(filters).map_err(super::error)?;
            plans.insert(range.table, next);
        }
        Ok(plans)
    }
}

/// Source rows in destination order, using absolute sheet coordinates.
pub fn permute_rows(tx: &mut Transaction<'_>, range: CellRange, source_rows: &[u32]) -> Result<()> {
    if !range.fits(table(tx.model(), range.table)?) || source_rows.len() != range.row_count as usize
    {
        return Err(ModelError::InvalidRange(range));
    }
    let mut order = Order::default();
    for (offset, &old) in source_rows.iter().enumerate() {
        if !contains(range, old, range.first_column) {
            return Err(ModelError::InvalidRange(range));
        }
        order.add(old, old + 1, range.first_row + offset as u32)?;
    }
    order.apply(tx, range)
}

pub(super) fn sorted(
    model: &Model,
    range: CellRange,
    keys: &[SortKey],
    confirmed: Option<&Snapshot>,
) -> Result<Order> {
    let sheet = table(model, range.table)?;
    if is_protected(model, range.table) && !model.sheet_permissions(range.table).sort {
        return Err(ModelError::Restricted {
            object: Some(range.table),
            level: Capability::ReadOnly,
            reason: DiagnosticKind::ProtectedRegion,
        });
    }
    if keys.is_empty() || !range.fits(sheet) {
        return Err(ModelError::InvalidRange(range));
    }
    let mut columns = BTreeSet::new();
    for key in keys {
        if !contains(range, range.first_row, key.column) || !columns.insert(key.column) {
            return Err(ModelError::InvalidRange(range));
        }
    }
    let validate = |group| {
        if let Some(area) = intersection(range, group)
            && let Some(&column) = columns
                .range(area.first_column..area.first_column + area.column_count)
                .next()
        {
            return Err(ModelError::UnconfirmedCell(CellAddress {
                table: range.table,
                row: area.first_row,
                column,
            }));
        }
        Ok(())
    };
    if let Some(source) = confirmed {
        source
            .unconfirmed_arrays(range.table)?
            .try_for_each(validate)?;
    } else {
        sheet
            .formula_regions()
            .iter()
            .filter(|g| g.fixed() || g.kind == eoc_model::FormulaKind::Dynamic)
            .map(|g| g.range(range.table))
            .try_for_each(validate)?;
    }
    let keys = Keys::read(sheet, range, keys, confirmed)?;
    let (populated, comparisons) = keys.sorted()?;
    let mut order = Order {
        comparisons,
        ..Order::default()
    };
    let mut next = range.first_row;
    for old in populated {
        order.add(old, old + 1, next)?;
        next += 1;
    }
    // Runs of empty keys retain input order, including rows with data in non-key columns.
    let mut start = range.first_row;
    for &old in &keys.rows {
        order.add(start, old, next)?;
        next += old - start;
        start = old + 1;
    }
    order.add(start, range.first_row + range.row_count, next)?;
    let order = order.prepare(range)?;
    if let Some(source) = confirmed {
        for (_, spill) in source.spills() {
            if let Some(touched) = intersection(range, spill)
                && order
                    .portions(touched)
                    .any(|(from, to)| from != to && from != spill)
            {
                return Err(ModelError::InvalidRange(spill));
            }
        }
    }
    Ok(order)
}

pub fn sort_rows(tx: &mut Transaction<'_>, range: CellRange, keys: &[SortKey]) -> Result<()> {
    sorted(tx.model(), range, keys, None)?.apply_sort(tx, range)
}

/// Formula keys must come from the exact snapshot used for the atomic sort.
pub fn sort_confirmed(
    document: &Document,
    snapshot: &Snapshot,
    range: CellRange,
    keys: &[SortKey],
) -> Result<Snapshot> {
    let current = document.checked_snapshot(snapshot.version())?;
    let order = sorted(current.model(), range, keys, Some(&current))?;
    document.edit(current.version(), |tx| order.apply_sort(tx, range))
}
