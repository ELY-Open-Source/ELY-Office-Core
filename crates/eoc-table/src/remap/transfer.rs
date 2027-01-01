use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    CellDirection, CellLook, CellRange, CellValue, Model, ModelError, ObjectId, Table,
    WorksheetGrid,
};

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

fn clear_formats(table: &mut Table, area: CellRange) -> Result<()> {
    if table.grid().is_none() {
        return Ok(());
    }
    let grid = table.grid_mut();
    let r = area.first_row..area.first_row + area.row_count;
    let c = area.first_column..area.first_column + area.column_count;
    grid.set_locked(r.clone(), c.clone(), true).map_err(error)?;
    grid.set_concealed(r.clone(), c.clone(), false)
        .map_err(error)?;
    grid.set_bold(r.clone(), c.clone(), false).map_err(error)?;
    grid.set_wrap(r.clone(), c.clone(), false).map_err(error)?;
    grid.set_look(r.clone(), c.clone(), None).map_err(error)?;
    grid.set_direction(r, c, CellDirection::default())
        .map_err(error)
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

impl Change<'_> {
    pub(super) fn areas(self) -> Result<(CellRange, CellRange, bool)> {
        match self {
            Self::Transfer { from, to, copy } => Ok((from, to, copy)),
            Self::Rows { range, .. } => Ok((range, range, false)),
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
        } else {
            apply(area, translated(area, from, to))?;
        }
        Ok(())
    }

    fn check_merges(self, sheet: &Table, id: ObjectId) -> Result<()> {
        let (from, to, copy) = self.areas()?;
        for ((first_row, first_column), cell) in sheet.merged_cells() {
            let area = CellRange {
                table: id,
                first_row,
                first_column,
                row_count: cell.row_span,
                column_count: cell.column_span,
            };
            let source = intersection(area, from);
            if source.is_some_and(|part| part != area)
                || (copy || source.is_none())
                    && intersection(area, to).is_some_and(|part| part != area)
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
        for region in [(!copy && from != to).then_some(from), Some(to)]
            .into_iter()
            .flatten()
        {
            let target = pending(model, plans, region.table)?;
            if target.document_layout().is_some() {
                return Err(ModelError::InvalidRange(region));
            }
            for ((r, c), _) in table(model, region.table)?.cells() {
                if contains(region, r, c) {
                    target.remove(r, c);
                }
            }
            clear_formats(target, region)?;
        }
        let target = pending(model, plans, to.table)?;
        for ((row, column), item) in source.cells() {
            if !contains(from, row, column) {
                continue;
            }
            let old = CellRange {
                table: from.table,
                first_row: row,
                first_column: column,
                row_count: item.row_span,
                column_count: item.column_span,
            };
            self.pieces(old, |before, after| {
                let mut cell = item.clone();
                let mut value = source.value(row, column);
                if before != after
                    && let CellValue::Formula(expr) = &mut value
                {
                    *expr = self.placed_formula(model, expr, first(before), first(after))?;
                    cell.text.clear();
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
        if let Some(grid) = source.grid() {
            for (range, attr) in attributes(grid, from.table) {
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
