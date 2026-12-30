//! Project the formula records separately from the sparse storage of their cells.
use std::collections::BTreeMap;

use eoc_model::{CellRange, FormulaKind, FormulaRegion, Model, ModelError, ObjectId, Table};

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
        // Start a tile only if it reaches this group, including a clipped final tile.
        let dr = piece.first_row - source.first_row;
        let dc = piece.first_column - source.first_column;
        if dr >= destination.row_count || dc >= destination.column_count {
            continue;
        }
        for i in (0..destination.row_count - dr).step_by(source.row_count as usize) {
            for j in (0..destination.column_count - dc).step_by(source.column_count as usize) {
                let from = CellRange {
                    row_count: source.row_count.min(destination.row_count - i),
                    column_count: source.column_count.min(destination.column_count - j),
                    ..source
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
