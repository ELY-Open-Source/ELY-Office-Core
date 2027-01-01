use super::*;
use eoc_model::{ChangeSet, FormulaRegion, ObjectId, Table};
use std::ops::Range;

#[derive(Default)]
pub(super) struct Delta {
    pub cells: BTreeSet<Address>,
    pub span_only: BTreeSet<Address>,
    pub bindings: bool,
    pub external: bool,
    pub groups: Vec<CellRange>,
    pub structures: Vec<CellRange>,
    pub added: BTreeSet<ObjectId>,
    pub removed: BTreeSet<ObjectId>,
    pub visibility: BTreeMap<ObjectId, Visibility>,
    pub precision: BTreeSet<ObjectId>,
}

// Visibility changes are differences of sparse spans. An outline or filter can mask a manual change.
#[derive(Default)]
pub(super) struct Visibility {
    filtered: Vec<Range<u32>>,
    hidden: Vec<Range<u32>>,
}

impl Visibility {
    fn between(before: &Table, after: &Table) -> Self {
        let mut bounds = BTreeSet::new();
        for grid in [before, after].into_iter().filter_map(Table::grid) {
            let rows = &grid.rows;
            for range in rows.filtered().chain(rows.hidden()).chain(
                rows.groups()
                    .filter_map(|(range, collapsed)| collapsed.then_some(range)),
            ) {
                bounds.insert(range.start);
                bounds.insert(range.end);
            }
        }
        let mut delta = Self::default();
        let mut points = bounds.into_iter().peekable();
        while let Some(start) = points.next() {
            let Some(&end) = points.peek() else { break };
            if before.is_filtered_out(start) != after.is_filtered_out(start) {
                delta.filtered.push(start..end);
            }
            let hidden = |sheet: &Table| sheet.grid().is_some_and(|g| g.rows.is_hidden(start));
            if hidden(before) != hidden(after) {
                delta.hidden.push(start..end);
            }
        }
        delta
    }

    pub fn intersects(&self, input: CellRange, hidden: bool) -> bool {
        let ranges = if hidden { &self.hidden } else { &self.filtered };
        let i = ranges.partition_point(|r| r.end <= input.first_row);
        ranges
            .get(i)
            .is_some_and(|r| r.start < input.first_row + input.row_count)
    }
}

fn outputs(id: ObjectId, sheet: &Table) -> BTreeMap<Address, &FormulaRegion> {
    sheet
        .formula_regions()
        .iter()
        .filter(|r| r.fixed() || r.kind == FormulaKind::Dynamic)
        .map(|r| (origin(r.range(id)), r))
        .collect()
}

fn formulas(id: ObjectId, sheet: &Table) -> impl Iterator<Item = Address> + '_ {
    sheet
        .indexed_cells(CellKind::Formula)
        .map(move |(row, column)| Address {
            table: id,
            row,
            column,
        })
}

impl Delta {
    pub fn between(before: &Model, after: &Model, change: &ChangeSet) -> Result<Self, ModelError> {
        let mut delta = Self::default();
        let precision = !after.calculation_settings().full_precision;
        for cell in change.cells.iter() {
            if before.sheet(cell.table).is_none() || after.sheet(cell.table).is_none() {
                continue;
            }
            let old = table(before, cell.table)?;
            let new = table(after, cell.table)?;
            let precision_changed = precision
                && old.number_format(cell.row, cell.column)
                    != new.number_format(cell.row, cell.column);
            if !old.same_value(new, cell.row, cell.column) || precision_changed {
                delta.cells.insert(cell);
                if let Some(anchor) = group_anchor(after, cell)? {
                    delta.cells.insert(anchor);
                } else if !precision_changed
                    && let Some(source) = old.formula(cell.row, cell.column)
                    && new.formula(cell.row, cell.column) == Some(source)
                    && old.cell(cell.row, cell.column).map(|c| &c.text)
                        == new.cell(cell.row, cell.column).map(|c| &c.text)
                    && group_anchor(before, cell)?.is_none()
                {
                    // A scalar cache survives merging its anchor. Users can still depend on its geometry.
                    delta.span_only.insert(cell);
                }
            }
        }
        for &id in &change.removed {
            if before.sheet(id).is_some() {
                delta.removed.insert(id);
                delta.cells.extend(formulas(id, table(before, id)?));
            }
        }
        for &id in &change.inserted {
            if after.sheet(id).is_some() {
                delta.added.insert(id);
                delta.cells.extend(formulas(id, table(after, id)?));
            }
        }
        delta.external = !change.external.is_empty();
        delta.bindings =
            !delta.added.is_empty() || !delta.removed.is_empty() || !change.reordered.is_empty();
        if !change.workbook {
            return Ok(delta);
        }
        delta.bindings |= before.workbook_links().ne(after.workbook_links())
            || before.defined_names().ne(after.defined_names())
            || before
                .order()
                .iter()
                .any(|&id| before.sheet(id).map(|s| &s.name) != after.sheet(id).map(|s| &s.name));
        for &id in &change.updated {
            if before.sheet(id).is_none() || after.sheet(id).is_none() {
                continue;
            }
            let old = table(before, id)?;
            let new = table(after, id)?;
            let visibility = Visibility::between(old, new);
            if !visibility.hidden.is_empty() || !visibility.filtered.is_empty() {
                delta.visibility.insert(id, visibility);
            }
            if old.formula_regions() != new.formula_regions() {
                let left = outputs(id, old);
                let right = outputs(id, new);
                for (a, b) in [(&left, &right), (&right, &left)] {
                    for (&at, region) in a {
                        if b.get(&at) != Some(region) {
                            delta.groups.push(region.range(id));
                            delta.cells.insert(at);
                        }
                    }
                }
            }
            if old.structured_tables() != new.structured_tables() {
                delta.bindings = true;
                let rectangles = |sheet: &Table| {
                    sheet
                        .structured_tables()
                        .iter()
                        .map(|t| (t.id, t.range(id)))
                        .collect::<BTreeMap<_, _>>()
                };
                let left = rectangles(old);
                let right = rectangles(new);
                for (a, b) in [(&left, &right), (&right, &left)] {
                    delta
                        .structures
                        .extend(a.iter().filter_map(|(key, &area)| {
                            (b.get(key) != Some(&area)).then_some(area)
                        }));
                }
            }
            if precision
                && old
                    .grid()
                    .into_iter()
                    .flat_map(|g| g.number_format_ranges())
                    .ne(new
                        .grid()
                        .into_iter()
                        .flat_map(|g| g.number_format_ranges()))
            {
                delta.precision.insert(id);
                for at in formulas(id, new) {
                    if old.number_format(at.row, at.column) != new.number_format(at.row, at.column)
                    {
                        delta.cells.insert(at);
                    }
                }
                for at in new
                    .indexed_cells(CellKind::Number)
                    .map(|(row, column)| Address {
                        table: id,
                        row,
                        column,
                    })
                {
                    if old.number_format(at.row, at.column) != new.number_format(at.row, at.column)
                    {
                        delta.cells.insert(at);
                    }
                }
            }
        }
        Ok(delta)
    }

    pub fn metadata(&self) -> bool {
        self.bindings || self.external || !self.groups.is_empty() || !self.visibility.is_empty()
    }

    pub fn settings(before: &Model, after: &Model, changes: &ChangeSet) -> Option<Expansion> {
        let old = before.calculation_settings();
        let new = after.calculation_settings();
        if old.date_system != new.date_system
            || old.full_precision != new.full_precision
            || old.whole_characters != new.whole_characters
            || old.iterate != new.iterate
            || new.iterate
                && (old.iterate_count != new.iterate_count
                    || old.iterate_delta != new.iterate_delta)
        {
            return Some(Expansion::CalculationSettings);
        }
        for &id in &changes.updated {
            match (before.sheet(id), after.sheet(id)) {
                (Some(_), Some(_)) => {
                    if let (Ok(a), Ok(b)) = (table(before, id), table(after, id))
                        && (a.rows() != b.rows() || a.columns() != b.columns())
                    {
                        return Some(Expansion::SheetDimensions);
                    }
                }
                (None, None) => {}
                _ => return Some(Expansion::SheetDimensions),
            }
        }
        None
    }

    pub fn changed_precision(
        &self,
        old: &Model,
        new: &Model,
        at: Address,
    ) -> Result<bool, ModelError> {
        Ok(self.precision.contains(&at.table)
            && table(old, at.table)?.number_format(at.row, at.column)
                != table(new, at.table)?.number_format(at.row, at.column))
    }
}
