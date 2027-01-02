use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Cell, CellAddress, CellDirection, CellLook, CellRange, CellValue, Model, ModelError, ObjectId,
    StructuredTable, Table, WorksheetGrid,
};

use crate::workbook::{is_protected, takes_formats};

use super::{
    Change, Result, Tables, contains, error, first, intersection, pending, table, translated,
};

#[derive(Clone)]
enum Attribute {
    Wrap,
    Bold,
    Unlocked,
    Concealed,
    Direction(CellDirection),
    Look(Arc<CellLook>),
}

fn attributes(
    grid: &WorksheetGrid,
    id: ObjectId,
) -> impl Iterator<Item = (CellRange, Attribute)> + '_ {
    let area = move |r: Range<u32>, c: Range<u32>| CellRange {
        table: id,
        first_row: r.start,
        first_column: c.start,
        row_count: r.end - r.start,
        column_count: c.end - c.start,
    };
    grid.wrapped()
        .map(move |(r, c)| (area(r, c), Attribute::Wrap))
        .chain(
            grid.bold_ranges()
                .map(move |(r, c)| (area(r, c), Attribute::Bold)),
        )
        .chain(
            grid.unlocked()
                .map(move |(r, c)| (area(r, c), Attribute::Unlocked)),
        )
        .chain(
            grid.concealed()
                .map(move |(r, c)| (area(r, c), Attribute::Concealed)),
        )
        .chain(
            grid.directions()
                .map(move |(r, c, v)| (area(r, c), Attribute::Direction(v))),
        )
        .chain(
            grid.looks()
                .map(move |(r, c, look)| (area(r, c), Attribute::Look(look.clone()))),
        )
}

fn clear_formats(table: &mut Table, area: CellRange, keep_locks: bool) -> Result<()> {
    if table.grid().is_none() {
        return Ok(());
    }
    let grid = table.grid_mut();
    let r = area.first_row..area.first_row + area.row_count;
    let c = area.first_column..area.first_column + area.column_count;
    if !keep_locks {
        grid.set_locked(r.clone(), c.clone(), true).map_err(error)?;
    }
    grid.set_concealed(r.clone(), c.clone(), false)
        .map_err(error)?;
    grid.set_bold(r.clone(), c.clone(), false).map_err(error)?;
    grid.set_wrap(r.clone(), c.clone(), false).map_err(error)?;
    grid.set_look(r.clone(), c.clone(), None).map_err(error)?;
    grid.set_direction(r, c, None).map_err(error)
}

fn set_format(grid: &mut WorksheetGrid, area: CellRange, attr: Attribute) -> Result<()> {
    let rows = area.first_row..area.first_row + area.row_count;
    let columns = area.first_column..area.first_column + area.column_count;
    match attr {
        Attribute::Bold => grid.set_bold(rows, columns, true),
        Attribute::Wrap => grid.set_wrap(rows, columns, true),
        Attribute::Unlocked => grid.set_locked(rows, columns, false),
        Attribute::Concealed => grid.set_concealed(rows, columns, true),
        Attribute::Direction(dir) => grid.set_direction(rows, columns, dir),
        Attribute::Look(look) => grid.set_look(rows, columns, Some(look)),
    }
    .map_err(error)
}

/// The table around a cell.
fn holder(sheet: &Table, at: CellAddress) -> Option<&StructuredTable> {
    let mut tables = sheet.structured_tables().iter();
    tables.find(|list| list.rows.contains(&at.row) && list.column_range().contains(&at.column))
}

pub(super) fn spanned(
    table: ObjectId,
    (first_row, first_column): (u32, u32),
    cell: &Cell,
) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column,
        row_count: cell.row_span,
        column_count: cell.column_span,
    }
}

impl Change<'_> {
    pub(super) fn areas(self) -> Result<(CellRange, CellRange, bool)> {
        match self {
            Self::Transfer { from, to, copy } => Ok((from, to, copy)),
            Self::Rows { range, .. } => Ok((range, range, false)),
            Self::Swap(swap) => Ok((swap.range, swap.range, false)),
            Self::Structure { .. } => Err(ModelError::InvalidLocation),
        }
    }

    pub(super) fn pieces(
        self,
        input: CellRange,
        mut apply: impl FnMut(CellRange, CellRange) -> Result<()>,
    ) -> Result<()> {
        let (from, to, _) = self.areas()?;
        let Some(area) = intersection(input, from) else {
            return Ok(());
        };
        if let Self::Rows { order, .. } = self {
            for (source, destination) in order.portions(area) {
                apply(source, destination)?;
            }
        } else if let Self::Swap(swap) = self {
            for (source, destination) in swap.portions(area) {
                apply(source, destination)?;
            }
        } else {
            apply(area, translated(area, from, to))?;
        }
        Ok(())
    }

    fn check_merges(self, sheet: &Table, id: ObjectId) -> Result<()> {
        let (from, to, copy) = self.areas()?;
        for ((first_row, first_column), cell) in sheet.merged_cells() {
            let area = spanned(id, (first_row, first_column), cell);
            if let Self::Swap(swap) = self {
                if intersection(area, swap.cut()).is_some_and(|part| part != area) {
                    return Err(ModelError::InvalidRange(area));
                }
                continue;
            }
            let source = intersection(area, from);
            // A copy keeps the part of a merged area that it takes. A move takes the merged cells apart
            // that it lands on.
            if !copy && source.is_some_and(|part| part != area)
                || copy && intersection(area, to).is_some_and(|part| part != area)
            {
                return Err(ModelError::InvalidRange(area));
            }
            if source.is_some()
                && let Self::Rows { order, .. } = self
                && order
                    .portions(area)
                    .next()
                    .is_none_or(|(old, _)| old != area)
            {
                return Err(ModelError::InvalidRange(area));
            }
        }
        Ok(())
    }

    pub(super) fn transfer(self, model: &Model, plans: &mut Tables) -> Result<()> {
        let (from, to, copy) = self.areas()?;
        let source = table(model, from.table)?;
        self.check_merges(source, from.table)?;
        if from.table != to.table {
            self.check_merges(table(model, to.table)?, to.table)?;
        }
        let groups = self.transfer_groups(model, plans)?;
        if let Self::Rows { range, order } = self {
            let target = pending(model, plans, range.table)?;
            super::rows::reorder(source, target, range, order)?;
            for (id, regions) in groups {
                pending(model, plans, id)?
                    .set_formula_regions(regions)
                    .map_err(error)?;
            }
            return Ok(());
        }
        let contents_only = copy && !takes_formats(model, to.table);
        // A copy leaves the lock of a protected target. Only open cells can move away, and their place stays open.
        let keep_locks = is_protected(model, if copy { to.table } else { from.table });
        for region in [(!copy && from != to).then_some(from), Some(to)]
            .into_iter()
            .flatten()
        {
            let target = pending(model, plans, region.table)?;
            if target.document_layout().is_some() {
                return Err(ModelError::InvalidRange(region));
            }
            if !copy {
                for ((row, column), cell) in table(model, region.table)?.merged_cells() {
                    let area = spanned(region.table, (row, column), cell);
                    let moves = matches!(self, Self::Swap(swap) if swap.whole(area).is_some());
                    if target.cell(row, column).is_some_and(Cell::is_merged)
                        && intersection(area, region).is_some()
                        && !moves
                    {
                        target.split(row, column).map_err(error)?;
                    }
                }
            }
            for ((r, c), _) in table(model, region.table)?.cells() {
                if contains(region, r, c) {
                    if contents_only {
                        target.set_value(r, c, CellValue::Blank).map_err(error)?;
                    } else {
                        target.remove(r, c);
                    }
                }
            }
            if !contents_only {
                clear_formats(
                    target,
                    region,
                    keep_locks && is_protected(model, region.table),
                )?;
            }
        }
        let target = pending(model, plans, to.table)?;
        for ((row, column), item) in source.cells() {
            if !contains(from, row, column) {
                continue;
            }
            let old = spanned(from.table, (row, column), item);
            let apart = match self {
                Self::Swap(swap) => swap.whole(old).is_none(),
                // Excel leaves merged cells out of a copy to a protected worksheet.
                _ if copy => is_protected(model, to.table),
                _ => intersection(old, to).is_some(),
            };
            let corner = CellRange {
                row_count: 1,
                column_count: 1,
                ..old
            };
            self.pieces(if apart { corner } else { old }, |before, after| {
                let mut cell = item.clone();
                if apart {
                    (cell.row_span, cell.column_span) = (1, 1);
                } else if copy {
                    (cell.row_span, cell.column_span) = (after.row_count, after.column_count);
                }
                let mut value = source.value(row, column);
                if before != after
                    && let CellValue::Formula(expr) = &mut value
                {
                    if let Self::Transfer { copy: false, .. } = self
                        && let Some(list) = holder(source, first(before))
                        && (after.table != before.table
                            || holder(source, first(after)).is_none_or(|next| next.id != list.id))
                    {
                        *expr = crate::structured::named(expr, &list.name)?;
                    }
                    *expr = self.placed_formula(model, expr, first(before), first(after))?;
                    cell.text.clear();
                }
                if contents_only {
                    return target
                        .set_value(after.first_row, after.first_column, value)
                        .map_err(error);
                }
                target
                    .set_typed(after.first_row, after.first_column, cell, value)
                    .map_err(error)?;
                target
                    .set_number_format(
                        after.first_row,
                        after.first_column,
                        source.number_format(row, column).map(str::to_owned),
                    )
                    .map_err(error)?;
                let runs = source.rich_text(row, column).to_vec();
                target
                    .set_rich_text(after.first_row, after.first_column, runs)
                    .map_err(error)
            })?;
        }
        if let Some(grid) = source.grid().filter(|_| !contents_only) {
            let stays = keep_locks && is_protected(model, to.table);
            for (range, attr) in attributes(grid, from.table) {
                if stays && matches!(attr, Attribute::Unlocked) {
                    continue;
                }
                self.pieces(range, |_, area| {
                    set_format(target.grid_mut(), area, attr.clone())
                })?;
            }
        }
        for (id, regions) in groups {
            pending(model, plans, id)?
                .set_formula_regions(regions)
                .map_err(error)?;
        }
        Ok(())
    }
}
