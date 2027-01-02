//! Workbook edits project a single immutable source into one transaction.
mod annotations;
pub(crate) use annotations::outside;
mod drawings;
mod groups;
pub(crate) use groups::{phase, tiles};
mod keys;
mod links;
mod order;
mod references;
pub(crate) use references::localised;
mod rows;
mod rules;
pub use rules::changed_rules;
mod swap;
#[cfg(test)]
mod tests;
mod transfer;

use crate::{
    edit::{Axis, Resize},
    structured::Written,
    workbook::table,
};
use eoc_model::{
    CellAddress, CellKind, CellRange, CellValue, Chart, CommentId, DefinedName, Model, ModelError,
    Object, ObjectId, SheetAnnotations, Table, TableError, Transaction,
};
use std::collections::BTreeMap;

pub(crate) use groups::{fill_groups, rewritten, validate_tables};
pub use order::{SortKey, permute_rows, sort_confirmed, sort_rows};
pub use swap::insert_cut;
use swap::{Swap, across, lines, with_lines};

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
    Swap(Swap),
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

pub(crate) fn intersection(a: CellRange, b: CellRange) -> Option<CellRange> {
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

/// A range that moved cells land on. Excel cuts an edge off if they cover it and reach beyond it.
fn trimmed(area: CellRange, to: CellRange) -> CellRange {
    let Some(part) = intersection(area, to) else {
        return area;
    };
    let cut = |(start, count): (u32, u32), (from, size): (u32, u32)| {
        let (end, last) = (start + count, from + size);
        if from < start && last < end {
            (last, end - last)
        } else if start < from && end < last {
            (start, from - start)
        } else {
            (start, count)
        }
    };
    let mut next = area;
    if part.column_count == area.column_count {
        let (own, other) = (
            (area.first_row, area.row_count),
            (to.first_row, to.row_count),
        );
        (next.first_row, next.row_count) = cut(own, other);
    } else if part.row_count == area.row_count {
        let own = (area.first_column, area.column_count);
        (next.first_column, next.column_count) = cut(own, (to.first_column, to.column_count));
    }
    next
}

/// Whether moved cells land on this whole line of an area.
fn covers(area: CellRange, to: CellRange, axis: Axis, line: u32) -> bool {
    let (own, over) = (lines(area, across(axis)), lines(to, across(axis)));
    lines(to, axis).contains(&line) && over.start <= own.start && own.end <= over.end
}

/// The ends of an area along one axis that belong to a part over its edge: the first, the last.
fn edges(area: CellRange, part: CellRange, axis: Axis) -> [bool; 2] {
    let (whole, cut) = (lines(area, axis), lines(part, axis));
    [cut.start == whole.start, cut.end == whole.end]
}

/// An area of which only a part of one edge was moved, while the cells land on the whole edge across.
/// Excel then follows the moved part, or drops the last line if the part lies at its end.
fn cornered(area: CellRange, part: CellRange, from: CellRange, to: CellRange) -> Option<CellRange> {
    for axis in [Axis::Rows, Axis::Columns] {
        let whole = lines(area, axis);
        let [first, last] = edges(area, part, axis);
        let covered = first && covers(area, to, axis, whole.end - 1)
            || last && covers(area, to, axis, whole.start);
        let cross = across(axis);
        let [begins, ends] = edges(area, part, cross);
        if !covered || begins && ends {
            continue;
        }
        if begins {
            return Some(translated(part, from, to));
        }
        if ends {
            let own = lines(area, cross);
            let shorter = with_lines(area, cross, own.start..own.end - 1);
            return Some(trimmed(shorter, to));
        }
    }
    None
}

/// A range after a part of it was moved, as Excel has it. Only a whole edge takes the range along or
/// shortens it: in its own direction on the sheet, or away to another one.
fn reshaped(area: CellRange, part: CellRange, from: CellRange, to: CellRange) -> CellRange {
    let here = from.table == to.table;
    if here && let Some(new) = cornered(area, part, from, to) {
        return new;
    }
    for axis in [Axis::Rows, Axis::Columns] {
        let (whole, cut) = (lines(area, axis), lines(part, axis));
        let ([leading, trailing], cross) = (edges(area, part, axis), across(axis));
        if lines(part, cross) != lines(area, cross) || !leading && !trailing {
            continue;
        }
        let rest = if leading {
            cut.end..whole.end
        } else {
            whole.start..cut.start
        };
        if !here {
            return with_lines(area, axis, rest);
        }
        let far = if leading { whole.end - 1 } else { whole.start };
        let covered = covers(area, to, axis, far);
        let moved = translated(part, from, to);
        if lines(to, cross) != lines(from, cross) {
            return if covered { moved } else { area };
        }
        let (landing, source, new) = (lines(to, axis), lines(from, axis), lines(moved, axis));
        let (beyond, outside) = if leading {
            (landing.start >= whole.end, source.start < whole.start)
        } else {
            (landing.end <= whole.start, source.end > whole.end)
        };
        if beyond {
            return area;
        }
        // Cells that came from outside of the range cut it off where they land.
        let kept = match (outside && !covered, leading) {
            (true, true) => new.start..whole.end,
            (true, false) => whole.start..new.end,
            (false, _) => rest.start.min(new.start)..rest.end.max(new.end),
        };
        return with_lines(area, axis, kept);
    }
    if here { trimmed(area, to) } else { area }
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
            Self::Structure { .. } | Self::Transfer { copy: false, .. } | Self::Swap(_)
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
                None => Ok(Some(trimmed(area, to))),
            },
            Self::Swap(swap) => Ok(Some(swap.reference(area))),
            _ => Ok(Some(area)),
        }
    }

    fn require(self, range: CellRange) -> Result<CellRange> {
        self.reference(range)?
            .ok_or(ModelError::InvalidRange(range))
    }

    fn chart(self, source: &Chart, follow: bool) -> Result<Option<Chart>> {
        let mut chart = source.clone();
        for series in &mut chart.series {
            let old = series.values;
            series.values = old.map(|area| self.require(area)).transpose()?;
            self.points(series, old, follow);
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
            for bars in &mut series.look.errors {
                for range in bars.ranges_mut() {
                    *range = self.require(*range)?;
                }
            }
        }
        chart.validate()?;
        Ok((&chart != source).then_some(chart))
    }

    fn comment_changes(self, model: &Model) -> Result<Vec<(CommentId, Option<CellAddress>)>> {
        let mut changes = Vec::new();
        let mut add = |id: CommentId, target: Option<CellAddress>| -> Result<()> {
            if target.is_none()
                && model.cell_note_visible(id)?.is_none()
                && !model.allows_cell_threads()
            {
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
                        if copy
                            && model.cell_note_visible(id)?.is_none()
                            && !model.allows_cell_threads()
                        {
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
            Self::Swap(swap) => {
                for (at, id) in model.cell_comments(swap.range.table) {
                    if contains(swap.range, at.row, at.column) {
                        add(id, Some(swap.cell(at)))?;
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
                        // Excel drops the comment of a merged area with the track that holds its first cell.
                        Resize::Delete => {
                            add(id, None)?;
                            continue;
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
            if let Self::Transfer { to, .. } | Self::Swap(Swap { range: to, .. }) = self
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
            Self::Swap(swap) => Some(swap.cell(cell)),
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
                    && let Some(changed) = self.chart(chart, model.chart_points_follow())?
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
        self.links(model, &mut plans)?;
        let tabs = self.tabs(model)?;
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
        if let Self::Transfer { from, to, copy } = self {
            if !copy && let Some(left) = plans.get_mut(&from.table) {
                crate::structured::settle(model, from, Written::Entered, left)?;
            }
            if let Some(grid) = plans.get_mut(&to.table) {
                crate::structured::land(model, to, grid)?;
            }
        }
        let mut kept = None;
        if let Self::Swap(swap) = self {
            kept = swap.sheet(model, &mut plans)?;
        }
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
        let landed = match self {
            Self::Transfer { from, to, .. } if from.table != to.table => Some(to),
            _ => None,
        };
        for (&id, draft) in &mut plans {
            if self.changes_targets() {
                groups::release_tables(model, id, draft, landed)?;
            }
            validate_tables(model, id, draft)?;
        }
        let lost = crate::slicers::drop_orphans(model, &mut plans)?;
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
        for (part, drawings) in tabs {
            tx.set_tab_drawings(&part, drawings)?;
        }
        tx.keep_last_results(results);
        for name in names.into_iter().filter(|name| !lost.contains(&name.name)) {
            tx.set_defined_name(name)?;
        }
        for name in lost {
            tx.remove_defined_name(None, &name)?;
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
