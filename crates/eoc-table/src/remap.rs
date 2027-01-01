//! Workbook edits project a single immutable source into one transaction.
mod annotations;
mod drawings;
mod groups;
mod keys;
mod order;
mod references;
mod rows;
#[cfg(test)]
mod tests;
mod transfer;

use crate::{
    edit::{Axis, Resize},
    workbook::table,
};
use eoc_model::{
    CellAddress, CellKind, CellRange, CellValue, Chart, CommentId, DefinedName, Model, ModelError,
    Object, ObjectId, SheetAnnotations, Table, TableError, Transaction,
};
use std::collections::BTreeMap;

pub(crate) use groups::{fill_groups, rewritten, validate_tables};
pub use order::{SortKey, permute_rows, sort_confirmed, sort_rows};

type Result<T> = std::result::Result<T, ModelError>;
type Tables = BTreeMap<ObjectId, Table>;

#[derive(Clone, Copy)]
enum Change<'a> {
    Structure {
        sheet: ObjectId,
        axis: Axis,
        at: u32,
        count: u32,
        length: u32,
        op: Resize,
    },
    Transfer {
        from: CellRange,
        to: CellRange,
        copy: bool,
    },
    Rows {
        range: CellRange,
        order: &'a order::Order,
    },
}

pub fn copy_range(
    tx: &mut Transaction<'_>,
    source: CellRange,
    destination: CellAddress,
) -> Result<()> {
    relocate(tx, source, destination, true)
}

pub fn move_range(
    tx: &mut Transaction<'_>,
    source: CellRange,
    destination: CellAddress,
) -> Result<()> {
    relocate(tx, source, destination, false)
}

fn relocate(
    tx: &mut Transaction<'_>,
    from: CellRange,
    destination: CellAddress,
    copy: bool,
) -> Result<()> {
    let to = CellRange {
        table: destination.table,
        first_row: destination.row,
        first_column: destination.column,
        ..from
    };
    for area in [from, to] {
        if !area.fits(table(tx.model(), area.table)?) {
            return Err(ModelError::InvalidRange(area));
        }
    }
    if from == to {
        return Ok(());
    }
    Change::Transfer { from, to, copy }.apply(tx, Tables::new())
}

pub(crate) fn resize(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
    next: Table,
) -> Result<()> {
    let length = if axis == Axis::Rows {
        next.rows()
    } else {
        next.columns()
    };
    Change::Structure {
        sheet,
        axis,
        at,
        count,
        length,
        op,
    }
    .apply(tx, Tables::from([(sheet, next)]))
}

fn single(cell: CellAddress) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count: 1,
        column_count: 1,
    }
}

fn first(area: CellRange) -> CellAddress {
    CellAddress {
        table: area.table,
        row: area.first_row,
        column: area.first_column,
    }
}

fn intersection(a: CellRange, b: CellRange) -> Option<CellRange> {
    if a.table != b.table {
        return None;
    }
    let row = a.first_row.max(b.first_row);
    let column = a.first_column.max(b.first_column);
    let bottom = (a.first_row + a.row_count).min(b.first_row + b.row_count);
    let end = (a.first_column + a.column_count).min(b.first_column + b.column_count);
    (row < bottom && column < end).then(|| CellRange {
        first_row: row,
        first_column: column,
        row_count: bottom - row,
        column_count: end - column,
        ..a
    })
}

fn contains(area: CellRange, row: u32, column: u32) -> bool {
    (area.first_row..area.first_row + area.row_count).contains(&row)
        && (area.first_column..area.first_column + area.column_count).contains(&column)
}

fn translated(area: CellRange, from: CellRange, to: CellRange) -> CellRange {
    CellRange {
        table: to.table,
        first_row: to.first_row + (area.first_row - from.first_row),
        first_column: to.first_column + (area.first_column - from.first_column),
        ..area
    }
}

/// A range after a part of it was moved, as Excel has it. Only a whole edge takes the range along or
/// shortens it: in its own direction on the sheet, or away to another one.
fn reshaped(area: CellRange, part: CellRange, from: CellRange, to: CellRange) -> CellRange {
    let lines = |r: CellRange, rows: bool| {
        let (start, count) = if rows {
            (r.first_row, r.row_count)
        } else {
            (r.first_column, r.column_count)
        };
        i64::from(start)..i64::from(start) + i64::from(count)
    };
    for rows in [true, false] {
        let (whole, cut) = (lines(area, rows), lines(part, rows));
        let leading = cut.start == whole.start;
        if lines(part, !rows) != lines(area, !rows) || !leading && cut.end != whole.end {
            continue;
        }
        let rest = if leading {
            cut.end..whole.end
        } else {
            whole.start..cut.start
        };
        let kept = if from.table != to.table {
            rest
        } else {
            let way = lines(to, rows).start - lines(from, rows).start;
            let moved = cut.start + way..cut.end + way;
            let beyond = if leading {
                moved.start >= whole.end
            } else {
                moved.end <= whole.start
            };
            if beyond || lines(to, !rows) != lines(from, !rows) {
                return area;
            }
            rest.start.min(moved.start)..rest.end.max(moved.end)
        };
        let (start, count) = (kept.start as u32, (kept.end - kept.start) as u32);
        return if rows {
            CellRange {
                first_row: start,
                row_count: count,
                ..area
            }
        } else {
            CellRange {
                first_column: start,
                column_count: count,
                ..area
            }
        };
    }
    area
}

fn error(e: TableError) -> ModelError {
    match e {
        TableError::ResourceLimit => ModelError::ResourceLimit,
        _ => ModelError::InvalidLocation,
    }
}

fn pending<'a>(model: &Model, tables: &'a mut Tables, id: ObjectId) -> Result<&'a mut Table> {
    use std::collections::btree_map::Entry;
    Ok(match tables.entry(id) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(table(model, id)?.clone()),
    })
}

impl Change<'_> {
    fn changes_targets(self) -> bool {
        matches!(
            self,
            Self::Structure { .. } | Self::Transfer { copy: false, .. }
        )
    }

    fn reference(self, area: CellRange) -> Result<Option<CellRange>> {
        match self {
            Self::Structure {
                sheet,
                axis,
                at,
                count,
                length,
                op,
            } if sheet == area.table => {
                let mut result = area;
                let (start, size) = match axis {
                    Axis::Rows => (&mut result.first_row, &mut result.row_count),
                    Axis::Columns => (&mut result.first_column, &mut result.column_count),
                };
                if *size == length && *start == 0 {
                    return Ok(Some(area));
                }
                let end = *start + *size;
                let (lo, hi) = match op {
                    Resize::Insert => {
                        let lo = if *start >= at {
                            start
                                .checked_add(count)
                                .ok_or(ModelError::InvalidRange(area))?
                        } else {
                            *start
                        };
                        let hi = if end > at {
                            end.checked_add(count)
                                .ok_or(ModelError::InvalidRange(area))?
                        } else {
                            end
                        };
                        if lo >= length {
                            return Ok(None);
                        }
                        if hi > length {
                            return Err(ModelError::InvalidRange(area));
                        }
                        (lo, hi)
                    }
                    Resize::Delete => {
                        let map = |x: u32| x - x.saturating_sub(at).min(count);
                        (map(*start), map(end))
                    }
                };
                if hi == lo {
                    return Ok(None);
                }
                *start = lo;
                *size = hi - lo;
                Ok(Some(result))
            }
            Self::Transfer {
                from,
                to,
                copy: false,
            } => match intersection(area, from) {
                Some(part) if part == area => Ok(Some(translated(area, from, to))),
                Some(part) => Ok(Some(reshaped(area, part, from, to))),
                None if intersection(area, to) == Some(area) => Ok(None),
                None => Ok(Some(area)),
            },
            _ => Ok(Some(area)),
        }
    }

    fn require(self, range: CellRange) -> Result<CellRange> {
        self.reference(range)?
            .ok_or(ModelError::InvalidRange(range))
    }

    fn chart(self, source: &Chart) -> Result<Option<Chart>> {
        let mut chart = source.clone();
        for series in &mut chart.series {
            series.values = self.require(series.values)?;
            series.categories = series
                .categories
                .map(|area| self.require(area))
                .transpose()?;
            if let Some(at) = series.name_cell {
                series.name_cell = Some(first(self.require(single(at))?));
            }
            if let Some(pivot) = &mut series.pivot {
                let names = pivot.name_cells.map(|area| self.require(area));
                pivot.name_cells = names.transpose()?;
            }
        }
        chart.validate()?;
        Ok((&chart != source).then_some(chart))
    }

    fn comment_changes(self, model: &Model) -> Result<Vec<(CommentId, Option<CellAddress>)>> {
        let mut changes = Vec::new();
        let mut add = |id: CommentId, target: Option<CellAddress>| -> Result<()> {
            if target.is_none() && model.cell_note_visible(id)?.is_none() {
                return Err(ModelError::ReadOnly);
            }
            changes
                .try_reserve(1)
                .map_err(|_| ModelError::ResourceLimit)?;
            changes.push((id, target));
            Ok(())
        };
        match self {
            Self::Transfer { from, to, copy } => {
                for (at, id) in model.cell_comments(to.table) {
                    if contains(to, at.row, at.column)
                        && (copy || from.table != to.table || !contains(from, at.row, at.column))
                    {
                        return Err(ModelError::CommentInUse(id));
                    }
                }
                for (at, id) in model.cell_comments(from.table) {
                    if contains(from, at.row, at.column) {
                        if copy && model.cell_note_visible(id)?.is_none() {
                            return Err(ModelError::ReadOnly);
                        }
                        add(id, Some(first(translated(single(at), from, to))))?;
                    }
                }
            }
            Self::Rows { range, order } => {
                for (at, id) in model.cell_comments(range.table) {
                    if contains(range, at.row, at.column) {
                        let row = order.target(at.row);
                        if row != at.row {
                            add(id, Some(CellAddress { row, ..at }))?;
                        }
                    }
                }
            }
            Self::Structure {
                sheet,
                axis,
                at,
                count,
                length,
                op,
            } => {
                let source = table(model, sheet)?;
                for (address, id) in model.cell_comments(sheet) {
                    let mut dest = address;
                    let index = match axis {
                        Axis::Rows => &mut dest.row,
                        Axis::Columns => &mut dest.column,
                    };
                    if *index < at {
                        continue;
                    }
                    match op {
                        Resize::Insert => {
                            if *index >= length - count {
                                return Err(ModelError::CommentInUse(id));
                            }
                            *index += count;
                        }
                        Resize::Delete if *index >= at + count => *index -= count,
                        Resize::Delete => {
                            // A surviving merge keeps the original cell at its new top-left edge.
                            let span =
                                source.cell(address.row, address.column).map_or(
                                    1,
                                    |c| match axis {
                                        Axis::Rows => c.row_span,
                                        Axis::Columns => c.column_span,
                                    },
                                );
                            if *index + span <= at + count {
                                add(id, None)?;
                                continue;
                            }
                            *index = at;
                        }
                    }
                    if dest != address {
                        add(id, Some(dest))?;
                    }
                }
            }
        }
        Ok(changes)
    }

    fn formulas(self, model: &Model, plans: &mut Tables, id: ObjectId) -> Result<()> {
        let current = plans.get(&id).unwrap_or(table(model, id)?);
        let mut updated = None;
        for (row, column) in current.indexed_cells(CellKind::Formula) {
            if let Self::Transfer { to, .. } = self
                && to.table == id
                && contains(to, row, column)
            {
                continue;
            }
            let source = current
                .formula(row, column)
                .ok_or(ModelError::InvalidFormula)?;
            if let Some(new) = self.formula(model, source, Some(id), Some(id))? {
                let draft = updated.get_or_insert_with(|| current.clone());
                if !draft.formula_regions().is_empty() {
                    draft.set_formula_regions(Vec::new()).map_err(error)?;
                }
                draft
                    .set_value(row, column, CellValue::Formula(new))
                    .map_err(error)?;
            }
        }
        if let Some(mut new) = updated {
            rewritten(current, &mut new)?;
            plans.insert(id, new);
        }
        Ok(())
    }

    /// Where a cell stands afterwards, if it is still there.
    fn place(self, cell: CellAddress) -> Option<CellAddress> {
        match self {
            Self::Structure {
                sheet,
                axis,
                at,
                count,
                op,
                ..
            } => {
                let mut next = cell;
                let index = match axis {
                    Axis::Rows => &mut next.row,
                    Axis::Columns => &mut next.column,
                };
                if cell.table == sheet && *index >= at {
                    *index = match op {
                        Resize::Insert => *index + count,
                        Resize::Delete => index.checked_sub(count).filter(|index| *index >= at)?,
                    };
                }
                Some(next)
            }
            Self::Transfer { from, to, copy } => {
                let within = |area: CellRange| {
                    cell.table == area.table && contains(area, cell.row, cell.column)
                };
                if !copy && within(from) {
                    return Some(CellAddress {
                        table: to.table,
                        row: to.first_row + (cell.row - from.first_row),
                        column: to.first_column + (cell.column - from.first_column),
                    });
                }
                (!within(to)).then_some(cell)
            }
            Self::Rows { range, order } => Some(
                if cell.table == range.table && contains(range, cell.row, cell.column) {
                    CellAddress {
                        row: order.target(cell.row),
                        ..cell
                    }
                } else {
                    cell
                },
            ),
        }
    }

    fn apply(self, tx: &mut Transaction<'_>, mut plans: Tables) -> Result<()> {
        let model = tx.model();
        model.check_complete()?;
        let comments = self.comment_changes(model)?;
        if !matches!(self, Self::Structure { .. }) {
            self.transfer(model, &mut plans)?;
        }
        let mut charts = Vec::new();
        let mut names = Vec::new();
        if self.changes_targets() {
            for &id in model.order() {
                if model.sheet(id).is_some() {
                    self.formulas(model, &mut plans, id)?;
                } else if let Object::Chart(chart) = model.object(id)?
                    && let Some(changed) = self.chart(chart)?
                {
                    charts.push((id, changed));
                }
            }
            for name in model.defined_names() {
                if crate::organize::is_database(model, name) {
                    continue;
                }
                let mut projected = self.formula(model, &name.formula, name.sheet, name.sheet)?;
                if let Self::Structure {
                    sheet,
                    axis,
                    at,
                    count,
                    op,
                    ..
                } = self
                    && let Some(formula) = crate::structured::project_name(
                        model,
                        sheet,
                        axis,
                        at,
                        count,
                        op,
                        projected.as_deref().unwrap_or(&name.formula),
                    )?
                {
                    projected = Some(formula);
                }
                if let Some(formula) = projected {
                    names.push(DefinedName {
                        formula,
                        ..name.clone()
                    });
                }
            }
        }
        self.annotations(model, &mut plans)?;
        self.drawings(model, &mut plans)?;
        if let Self::Structure {
            sheet,
            axis,
            at,
            count,
            op,
            ..
        } = self
        {
            crate::structured::resize(
                model,
                &mut plans,
                sheet,
                axis,
                at..at + count,
                op,
                |source| self.formula(model, source, Some(sheet), Some(sheet)),
            )?;
        }
        crate::structured::rewrite_templates(model, &mut plans, |owner, source| {
            self.formula(model, source, Some(owner), Some(owner))
        })?;
        let mut kept = None;
        if let Self::Structure {
            sheet,
            axis,
            at,
            count,
            op,
            ..
        } = self
        {
            crate::organize::resize_filters(model, &mut plans, sheet, axis, at, count, op)?;
            kept = crate::pivot::resize(model, &mut plans, sheet, axis, at, count, op)?;
        }
        for (&id, draft) in &plans {
            validate_tables(model, id, draft)?;
        }
        for (&id, changed) in &plans {
            crate::organize::sync_database(tx, id, changed)?;
        }
        let results = tx
            .model()
            .last_results(plans.keys().copied(), |at| self.place(at));
        if comments.is_empty() {
            for (id, changed) in plans {
                tx.replace(id, Object::Table(changed))?;
            }
        } else {
            let copy = matches!(self, Self::Transfer { copy: true, .. });
            tx.replace_commented_sheets(plans, &comments, copy)?;
        }
        tx.keep_last_results(results);
        for name in names {
            tx.set_defined_name(name)?;
        }
        for (id, changed) in charts {
            tx.replace(id, Object::Chart(changed))?;
        }
        if let Some(kept) = kept {
            tx.set_kept_pivots(kept);
        }
        Ok(())
    }
}
