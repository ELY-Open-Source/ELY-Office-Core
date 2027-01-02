//! Project the formula records separately from the sparse storage of their cells.
use std::collections::BTreeMap;

use eoc_model::{
    CellRange, CellValue, FormulaKind, FormulaRegion, LOST_REFERENCE, Model, ModelError, ObjectId,
    Table,
};

use super::{
    Change, Result, Tables, contains, error, first, intersection, pending, single, table,
    translated,
};
use crate::calculation::DataTable;

type Groups = BTreeMap<ObjectId, Vec<FormulaRegion>>;

fn region(area: CellRange, kind: FormulaKind) -> FormulaRegion {
    FormulaRegion {
        rows: area.first_row..area.first_row + area.row_count,
        columns: area.first_column..area.first_column + area.column_count,
        kind,
    }
}

fn retain_destination(
    keep: &mut Vec<FormulaRegion>,
    group: &FormulaRegion,
    area: CellRange,
    to: CellRange,
) -> Result<()> {
    let Some(overwritten) = intersection(area, to) else {
        keep.push(group.clone());
        return Ok(());
    };
    if overwritten == area {
        return Ok(());
    }
    if group.fixed() {
        return Err(ModelError::InvalidRange(area));
    }
    if group.kind == FormulaKind::Dynamic && !contains(to, area.first_row, area.first_column) {
        keep.push(region(single(first(area)), FormulaKind::Dynamic));
    }
    Ok(())
}

impl Change<'_> {
    fn placed_group(
        self,
        group: &FormulaRegion,
        from: CellRange,
        to: CellRange,
    ) -> Result<Option<FormulaRegion>> {
        let area = group.range(from.table);
        if matches!(group.kind, FormulaKind::Shared { .. }) {
            // The copied cells already carry their individual shifted expressions.
            return Ok(None);
        }
        let Some(part) = intersection(from, area) else {
            return Ok(None);
        };
        let whole = if part == area {
            match self {
                Self::Rows { order, .. } => order
                    .portions(area)
                    .next()
                    .and_then(|(before, after)| (before == area).then_some(after)),
                Self::Swap(swap) => swap.whole(area),
                _ => Some(translated(area, from, to)),
            }
        } else {
            None
        };
        if let Some(destination) = whole {
            return Ok(Some(region(destination, group.kind.clone())));
        }
        if group.fixed() || !contains(from, area.first_row, area.first_column) {
            return Err(ModelError::InvalidRange(area));
        }
        // The old spill's dimensions are a cache. Only its source travels with a partial selection.
        let mut anchor = single(first(area));
        match self {
            Self::Rows { order, .. } => anchor.first_row = order.target(anchor.first_row),
            Self::Swap(swap) => anchor = single(swap.cell(first(anchor))),
            _ => anchor = translated(anchor, from, to),
        }
        Ok(Some(region(anchor, FormulaKind::Dynamic)))
    }

    pub(super) fn transfer_groups(self, model: &Model, plans: &mut Tables) -> Result<Groups> {
        let (from, to, copy) = self.areas()?;
        let mut out = Groups::new();
        for group in table(model, from.table)?.formula_regions() {
            if let Some(incoming) = self.placed_group(group, from, to)? {
                out.entry(to.table).or_default().push(incoming);
            }
        }
        let removed = (!copy && from.table != to.table).then_some(from.table);
        for id in removed.into_iter().chain([to.table]) {
            let source = table(model, id)?;
            if source.formula_regions().is_empty() {
                continue;
            }
            let keep = out.entry(id).or_default();
            for group in source.formula_regions() {
                let area = group.range(id);
                if !copy && intersection(area, from).is_some() {
                    continue;
                }
                retain_destination(keep, group, area, to)?;
            }
            // A temporary remove/set pair must not discard other members before the move is complete.
            pending(model, plans, id)?
                .set_formula_regions(Vec::new())
                .map_err(error)?;
        }
        Ok(out)
    }
}

/// How far the first copies of a source are cut in a destination that holds it, so that the source
/// itself stays as it is.
pub(crate) fn phase(source: CellRange, destination: CellRange) -> (u32, u32) {
    if intersection(source, destination) != Some(source) {
        return (0, 0);
    }
    (
        (source.first_row - destination.first_row) % source.row_count,
        (source.first_column - destination.first_column) % source.column_count,
    )
}

/// The copies of a line of cells that reach one part of it: where each begins in the source and in
/// the destination, and its length.
pub(crate) fn tiles(
    size: u32,
    whole: u32,
    phase: u32,
    part: std::ops::Range<u32>,
) -> impl Iterator<Item = (u32, u32, u32)> + Clone {
    let cut = (phase > 0).then(|| (size - phase, 0, phase.min(whole)));
    let full = (phase..whole).step_by(size as usize);
    let full = full.map(move |at| (0, at, size.min(whole - at)));
    let reaches =
        move |&(from, _, count): &(u32, u32, u32)| from < part.end && part.start < from + count;
    cut.into_iter().chain(full).filter(reaches)
}

pub(crate) fn fill_groups(
    from: &Table,
    target: &Table,
    source: CellRange,
    destination: CellRange,
) -> Result<Vec<FormulaRegion>> {
    let mut groups = Vec::new();
    for g in target.formula_regions() {
        retain_destination(&mut groups, g, g.range(destination.table), destination)?;
    }
    for group in from.formula_regions() {
        if matches!(group.kind, FormulaKind::Shared { .. }) {
            continue;
        }
        let Some(piece) = intersection(source, group.range(source.table)) else {
            continue;
        };
        let dr = piece.first_row - source.first_row;
        let dc = piece.first_column - source.first_column;
        let (down, right) = phase(source, destination);
        let (height, width) = (destination.row_count, destination.column_count);
        let rows = tiles(source.row_count, height, down, dr..dr + piece.row_count);
        let columns = dc..dc + piece.column_count;
        let columns = tiles(source.column_count, width, right, columns);
        for (row, i, row_count) in rows {
            for (column, j, column_count) in columns.clone() {
                let from = CellRange {
                    table: source.table,
                    first_row: source.first_row + row,
                    first_column: source.first_column + column,
                    row_count,
                    column_count,
                };
                let to = CellRange {
                    table: destination.table,
                    first_row: destination.first_row + i,
                    first_column: destination.first_column + j,
                    ..from
                };
                let change = Change::Transfer {
                    from,
                    to,
                    copy: true,
                };
                if let Some(next) = change.placed_group(group, from, to)? {
                    groups
                        .try_reserve(1)
                        .map_err(|_| ModelError::ResourceLimit)?;
                    groups.push(next);
                }
            }
        }
    }
    Ok(groups)
}

pub(crate) fn rewritten(before: &Table, after: &mut Table) -> Result<()> {
    if before.formula_regions().is_empty() {
        return Ok(());
    }
    let changed = |(r, c)| before.formula(r, c) != after.formula(r, c);
    let mut regions = before.formula_regions().to_vec();
    regions.retain_mut(|group| {
        if let FormulaKind::Shared { members, .. } = &group.kind {
            return !members.iter().copied().any(changed);
        }
        if group.kind == FormulaKind::Dynamic && changed(group.anchor()) {
            group.rows.end = group.rows.start + 1;
            group.columns.end = group.columns.start + 1;
        }
        true
    });
    after.set_formula_regions(regions).map_err(error)
}

/// A what-if table without one of its input cells can never be calculated again. Its results show the
/// error of Excel, which keeps the dead formula behind them. `landed` are cells that come from another
/// sheet: a table that moved away from its inputs is refused.
pub(super) fn release_tables(
    model: &Model,
    id: ObjectId,
    draft: &mut Table,
    landed: Option<CellRange>,
) -> Result<()> {
    let lost = |group: &FormulaRegion| {
        let area = group.range(id);
        group.kind == FormulaKind::DataTable
            && landed.is_none_or(|cells| intersection(area, cells).is_none())
            && DataTable::lost_input(model, draft, area)
    };
    let (gone, left): (Vec<_>, Vec<_>) = draft.formula_regions().iter().cloned().partition(lost);
    if gone.is_empty() {
        return Ok(());
    }
    draft.set_formula_regions(left).map_err(error)?;
    for group in gone {
        for row in group.rows.clone() {
            for column in group.columns.clone() {
                let value = CellValue::Error(LOST_REFERENCE.into());
                draft.set_value(row, column, value).map_err(error)?;
            }
        }
    }
    Ok(())
}

pub(crate) fn validate_tables(model: &Model, id: ObjectId, draft: &Table) -> Result<()> {
    for group in draft.formula_regions() {
        if group.kind == FormulaKind::DataTable {
            let area = group.range(id);
            DataTable::from_table(model, draft, area)
                .map_err(|_| ModelError::InvalidRange(area))?;
        }
    }
    Ok(())
}
