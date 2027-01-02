mod decimals;
mod look;
mod spread;
pub(crate) use decimals::format_letters;
pub use decimals::{change_decimals, decimal_places};
pub use look::{BorderEdit, set_borders, set_font, set_rich_text, update_look};

use crate::rules::carry::{Carry, Way, follow};
use crate::structured::{Written, settle};
use crate::{
    formula,
    workbook::{is_protected, table, takes_formats},
};
use eoc_model::{
    Cell, CellAddress, CellRange, CellValue, EditTarget, ModelError, NewContent, Object, ObjectId,
    Table, TableError, Transaction, WorksheetGrid,
};

pub(crate) fn error(e: TableError) -> ModelError {
    match e {
        TableError::ResourceLimit => ModelError::ResourceLimit,
        _ => ModelError::InvalidLocation,
    }
}

pub fn set_annotations(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    annotations: eoc_model::SheetAnnotations,
) -> Result<(), ModelError> {
    let mut next = table(tx.model(), id)?.clone();
    for rule in &annotations.rules {
        for source in &rule.formulas {
            formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
        }
    }
    next.set_annotations(annotations).map_err(error)?;
    tx.replace(id, Object::Table(next))
}

pub fn set_value(
    tx: &mut Transaction<'_>,
    address: CellAddress,
    value: CellValue,
) -> Result<(), ModelError> {
    tx.model().check_edit_target(EditTarget::Cell(address))?;
    let mut sheet = table(tx.model(), address.table)?.clone();
    set_cell(tx.model(), &mut sheet, address, value)?;
    let area = CellRange {
        table: address.table,
        first_row: address.row,
        first_column: address.column,
        row_count: 1,
        column_count: 1,
    };
    settle(tx.model(), area, Written::Entered, &mut sheet)?;
    tx.replace(address.table, Object::Table(sheet))
}

/// Writes the cells of a range from left to right and top to bottom, as one entry.
pub fn set_values(
    tx: &mut Transaction<'_>,
    range: CellRange,
    values: impl IntoIterator<Item = CellValue>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), ModelError> {
    let mut sheet = table(tx.model(), range.table)?.clone();
    if !range.fits(&sheet) {
        return Err(ModelError::InvalidRange(range));
    }
    let mut values = values.into_iter();
    for row in range.first_row..range.first_row + range.row_count {
        if cancelled() {
            return Err(ModelError::Cancelled);
        }
        for column in range.first_column..range.first_column + range.column_count {
            let at = CellAddress {
                table: range.table,
                row,
                column,
            };
            tx.model().check_edit_target(EditTarget::Cell(at))?;
            let value = values.next().ok_or(ModelError::InvalidRange(range))?;
            set_cell(tx.model(), &mut sheet, at, value)?;
        }
    }
    if values.next().is_some() {
        return Err(ModelError::InvalidRange(range));
    }
    settle(tx.model(), range, Written::Entered, &mut sheet)?;
    tx.replace(range.table, Object::Table(sheet))
}

/// Takes the contents out of a range, and leaves its formats.
pub fn clear_values(tx: &mut Transaction<'_>, range: CellRange) -> Result<(), ModelError> {
    let old = table(tx.model(), range.table)?;
    if !range.fits(old) {
        return Err(ModelError::InvalidRange(range));
    }
    let mut sheet = old.clone();
    let rows = range.first_row..range.first_row + range.row_count;
    let columns = range.first_column..range.first_column + range.column_count;
    for ((row, column), _) in old.cells_in(rows, columns) {
        let at = CellAddress {
            table: range.table,
            row,
            column,
        };
        tx.model().check_edit_target(EditTarget::Cell(at))?;
        set_cell(tx.model(), &mut sheet, at, CellValue::Blank)?;
    }
    settle(tx.model(), range, Written::Entered, &mut sheet)?;
    tx.replace(range.table, Object::Table(sheet))
}

/// A formula as the document keeps it.
pub(crate) fn entered(
    model: &eoc_model::Model,
    sheet: Option<ObjectId>,
    source: &str,
) -> Result<String, ModelError> {
    let parsed = formula::parse(source).map_err(|_| ModelError::InvalidFormula)?;
    let defined = |name: &str| {
        sheet.is_some_and(|sheet| model.defined_name(Some(sheet), name).is_some())
            || model.defined_name(None, name).is_some()
    };
    formula::entered(&parsed, defined).map_err(|_| ModelError::InvalidFormula)
}

pub(crate) fn set_cell(
    model: &eoc_model::Model,
    sheet: &mut Table,
    address: CellAddress,
    mut value: CellValue,
) -> Result<(), ModelError> {
    model.admits(NewContent::Value(&value))?;
    if sheet
        .formula_region(address.row, address.column)
        .is_some_and(|group| group.fixed())
        || !sheet.is_anchor(address.row, address.column)
    {
        return Err(ModelError::InvalidCell(address));
    }
    if value == CellValue::Blank {
        // Clearing the contents of a cell takes its link away as well.
        let mut links = sheet.links().to_vec();
        links.retain(|link| {
            link.rows != (address.row..address.row + 1)
                || link.columns != (address.column..address.column + 1)
        });
        if links.len() != sheet.links().len() {
            sheet.set_links(links).map_err(error)?;
        }
    }
    match &mut value {
        CellValue::Formula(source) => {
            if !source.starts_with('=') {
                return Err(ModelError::InvalidFormula);
            }
            *source = entered(model, Some(address.table), source)?;
        }
        CellValue::Number(value) if !value.is_finite() => {
            return Err(ModelError::InvalidNumber(address));
        }
        _ => {}
    }
    sheet
        .set_value(address.row, address.column, value)
        .map_err(error)?;
    wrap_breaks(sheet, address)?;
    crate::structured::on_set(model, address, sheet)
}

/// Excel wraps a cell whose entered text has a line break, even after wrapping was switched off, and
/// fits the height of its row again.
pub(crate) fn wrap_breaks(sheet: &mut Table, at: CellAddress) -> Result<(), ModelError> {
    let wrapped = sheet
        .grid()
        .is_some_and(|grid| grid.is_wrapped(at.row, at.column));
    if !wrapped && !sheet.has_line_break(at.row, at.column) {
        return Ok(());
    }
    let (rows, columns) = (at.row..at.row + 1, at.column..at.column + 1);
    let grid = sheet.grid_mut();
    if !wrapped {
        grid.set_wrap(rows.clone(), columns, true).map_err(error)?;
    }
    grid.rows.refit(rows).map_err(error)
}

pub fn set_array_formula(
    tx: &mut Transaction<'_>,
    range: CellRange,
    formula: &str,
) -> Result<(), ModelError> {
    let parsed = formula::parse(formula).map_err(|_| ModelError::InvalidFormula)?;
    let source = if parsed.legacy_array() {
        &formula[1..formula.len() - 1]
    } else if formula.starts_with('=') {
        formula
    } else {
        return Err(ModelError::InvalidFormula);
    };
    let source = entered(tx.model(), Some(range.table), source)?;
    write_array(tx, range, Some(&source))
}

pub fn clear_array_formula(tx: &mut Transaction<'_>, range: CellRange) -> Result<(), ModelError> {
    write_array(tx, range, None)
}

fn write_array(
    tx: &mut Transaction<'_>,
    range: CellRange,
    formula: Option<&str>,
) -> Result<(), ModelError> {
    use eoc_model::{FormulaKind, FormulaRegion};
    let mut sheet = table(tx.model(), range.table)?.clone();
    if !range.fits(&sheet) {
        return Err(ModelError::InvalidRange(range));
    }
    let anchor = CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    };
    tx.model().check_edit_target(EditTarget::Cell(anchor))?;
    if sheet
        .pivots()
        .iter()
        .flat_map(|pivot| pivot.areas())
        .any(|own| crate::calculation::overlaps(own, range))
    {
        return Err(ModelError::InvalidRange(range));
    }
    let mut regions = sheet.formula_regions().to_vec();
    let region = FormulaRegion {
        rows: range.first_row..range.first_row + range.row_count,
        columns: range.first_column..range.first_column + range.column_count,
        kind: FormulaKind::Array,
    };
    if let Some(pos) = regions.iter().position(|g| *g == region) {
        regions.remove(pos);
    } else if formula.is_none() || sheet.formula_region(anchor.row, anchor.column).is_some() {
        return Err(ModelError::InvalidRange(range));
    }
    sheet.set_formula_regions(regions.clone()).map_err(error)?;
    let value = if let Some(source) = formula {
        regions.push(region);
        CellValue::Formula(source.into())
    } else {
        CellValue::Blank
    };
    sheet
        .set_value(anchor.row, anchor.column, value)
        .map_err(error)?;
    sheet.set_formula_regions(regions).map_err(error)?;
    tx.replace(range.table, Object::Table(sheet))
}

pub fn set_number_format(
    tx: &mut Transaction<'_>,
    address: CellAddress,
    code: Option<String>,
) -> Result<(), ModelError> {
    tx.model().check_cell_format(address)?;
    if let Some(code) = &code {
        crate::format::NumberFormat::parse(code).map_err(|e| match e {
            crate::format::FormatError::Limit => ModelError::ResourceLimit,
            _ => ModelError::InvalidCell(address),
        })?;
        tx.model().admits(NewContent::NumberFormat(code))?;
    }
    let mut sheet = table(tx.model(), address.table)?.clone();
    sheet
        .set_number_format(address.row, address.column, code)
        .map_err(error)?;
    tx.replace(address.table, Object::Table(sheet))
}

pub fn configure(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    apply: impl FnOnce(&mut WorksheetGrid) -> Result<(), TableError>,
) -> Result<(), ModelError> {
    let original = table(tx.model(), id)?;
    let mut next = original.clone();
    apply(next.grid_mut()).map_err(error)?;
    crate::drawings::hold(original, &mut next)?;
    if original.grid().is_none()
        && next
            .grid()
            .is_some_and(|grid| grid == &WorksheetGrid::default())
    {
        return Ok(());
    }
    tx.replace(id, Object::Table(next))
}

pub fn merge(tx: &mut Transaction<'_>, range: CellRange) -> Result<(), ModelError> {
    let sheet = table(tx.model(), range.table)?;
    if !range.fits(sheet) {
        return Err(ModelError::InvalidRange(range));
    }
    let first = (range.first_row, range.first_column);
    let rows = range.first_row..range.first_row + range.row_count;
    let cols = range.first_column..range.first_column + range.column_count;
    for ((row, column), cell) in sheet.cells() {
        if (row, column) != first
            && rows.contains(&row)
            && cols.contains(&column)
            && (cell.style.is_some()
                || sheet.number_format(row, column).is_some()
                || sheet.value(row, column) != CellValue::Blank)
        {
            return Err(ModelError::InvalidCell(CellAddress {
                table: range.table,
                row,
                column,
            }));
        }
    }
    let mut next = sheet.clone();
    next.merge(first.0, first.1, range.row_count, range.column_count)
        .map_err(error)?;
    tx.replace(range.table, Object::Table(next))
}

pub fn split(tx: &mut Transaction<'_>, anchor: CellAddress) -> Result<(), ModelError> {
    let mut next = table(tx.model(), anchor.table)?.clone();
    next.split(anchor.row, anchor.column)
        .map_err(|_| ModelError::InvalidCell(anchor))?;
    tx.replace(anchor.table, Object::Table(next))
}

/// The filled cells, together with the cells above or below them that they continue.
fn continued(source: CellRange, filled: CellRange) -> CellRange {
    let start = source.first_row.min(filled.first_row);
    let end = (source.first_row + source.row_count).max(filled.first_row + filled.row_count);
    let columns = |area: CellRange| (area.table, area.first_column, area.column_count);
    if columns(source) != columns(filled) || end - start > source.row_count + filled.row_count {
        return filled;
    }
    CellRange {
        first_row: start,
        row_count: end - start,
        ..filled
    }
}

/// Repeats the source over the destination as Ctrl+D and Ctrl+R do in Excel: contents without series, the whole look, merged
/// cells, conditional formats, validations and links. Notes stay behind. A protected worksheet that refuses formats
/// takes the contents only.
pub fn fill(
    tx: &mut Transaction<'_>,
    source: CellRange,
    destination: CellRange,
    cell_limit: usize,
) -> Result<(), ModelError> {
    let from = table(tx.model(), source.table)?;
    let target = table(tx.model(), destination.table)?;
    for (range, sheet) in [(source, from), (destination, target)] {
        if !range.fits(sheet) {
            return Err(ModelError::InvalidRange(range));
        }
    }
    if u64::from(destination.row_count) * u64::from(destination.column_count) > cell_limit as u64 {
        return Err(ModelError::ResourceLimit);
    }
    let groups = crate::remap::fill_groups(from, target, source, destination)?;
    let guarded = is_protected(tx.model(), destination.table);
    let contents_only = !takes_formats(tx.model(), destination.table);
    let spread = spread::Spread {
        source,
        destination,
    };
    let merges = spread.merges(from)?;
    let mut result = target.clone();
    if !result.formula_regions().is_empty() {
        result.set_formula_regions(Vec::new()).map_err(error)?;
    }
    let (down, right) = crate::remap::phase(source, destination);
    let from_line = |at: u32, phase: u32, size: u32| (at % size + size - phase) % size;
    for i in 0..destination.row_count {
        for j in 0..destination.column_count {
            let (r, c) = (
                source.first_row + from_line(i, down, source.row_count),
                source.first_column + from_line(j, right, source.column_count),
            );
            let (row, column) = (destination.first_row + i, destination.first_column + j);
            let at = CellAddress {
                table: destination.table,
                row,
                column,
            };
            if (source.table, r, c) == (at.table, row, column) {
                continue;
            }
            // Excel fills nothing when the destination holds merged cells.
            if !target.is_anchor(row, column)
                || target.cell(row, column).is_some_and(Cell::is_merged)
            {
                return Err(ModelError::InvalidCell(at));
            }
            tx.model().check_edit_target(EditTarget::Cell(at))?;
            let Some(cell) = from.cell(r, c) else {
                if contents_only {
                    result
                        .set_value(row, column, CellValue::Blank)
                        .map_err(error)?;
                } else {
                    result.remove(row, column);
                    result
                        .set_number_format(row, column, from.number_format(r, c).map(str::to_owned))
                        .map_err(error)?;
                }
                continue;
            };
            let format = if contents_only {
                target.number_format(row, column)
            } else {
                from.number_format(r, c)
            };
            let style = if contents_only {
                target.cell(row, column).and_then(|cell| cell.style)
            } else {
                cell.style
            };
            let mut value = from.value(r, c);
            let mut text = cell.text.clone();
            if let CellValue::Formula(expr) = &mut value {
                *expr = formula::shift(
                    expr,
                    i64::from(row) - i64::from(r),
                    i64::from(column) - i64::from(c),
                )
                .map_err(|_| ModelError::InvalidFormula)?;
                text.clear();
            }
            result
                .set_typed(
                    row,
                    column,
                    Cell {
                        text,
                        style,
                        row_span: 1,
                        column_span: 1,
                    },
                    value,
                )
                .map_err(error)?;
            result
                .set_number_format(row, column, format.map(str::to_owned))
                .map_err(error)?;
            if !contents_only {
                result
                    .set_rich_text(row, column, from.rich_text(r, c).to_vec())
                    .map_err(error)?;
            }
        }
    }
    let links = !guarded || tx.model().sheet_permissions(destination.table).insert_links;
    spread.links(from, &mut result, links && !contents_only)?;
    if !contents_only {
        spread.looks(from, &mut result, !guarded)?;
        for area in merges {
            result
                .merge(
                    area.first_row,
                    area.first_column,
                    area.row_count,
                    area.column_count,
                )
                .map_err(error)?;
        }
        let how = Carry {
            from: source,
            to: destination,
            way: Way::Fill,
            // Excel leaves the validations of a protected worksheet as they are.
            validations: !guarded,
            skip: false,
            local: true,
        };
        let rules = &from.annotations().rules;
        let sheets = [source.table, destination.table];
        let read = |text: &str| crate::remap::localised(tx.model(), text, sheets).map(Some);
        follow(&mut result, rules, how, read)?;
    }
    if !groups.is_empty() {
        result.set_formula_regions(groups).map_err(error)?;
        crate::remap::validate_tables(tx.model(), destination.table, &result)?;
    }
    settle(
        tx.model(),
        continued(source, destination),
        Written::Filled,
        &mut result,
    )?;
    tx.replace(destination.table, Object::Table(result))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Axis {
    Rows,
    Columns,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Resize {
    Insert,
    Delete,
}

pub fn resize(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    axis: Axis,
    at: u32,
    count: u32,
    op: Resize,
) -> Result<(), ModelError> {
    let sheet = table(tx.model(), id)?;
    let rows = axis == Axis::Rows;
    let length = if rows { sheet.rows() } else { sheet.columns() };
    if count == 0 || at >= length || count > length - at {
        return Err(ModelError::InvalidLocation);
    }
    tx.model().check_edit_target(EditTarget::Object(id))?;
    let mut next = sheet.clone();
    next.set_annotations(Default::default()).map_err(error)?;
    next.set_pivots(Vec::new()).map_err(error)?;
    next.set_structured_tables(Vec::new()).map_err(error)?;
    next.set_filters(Vec::new()).map_err(error)?;
    next.set_drawings(Vec::new()).map_err(error)?;
    if op == Resize::Insert {
        for ((row, column), cell) in sheet.cells() {
            let (index, span) = if rows {
                (row, cell.row_span)
            } else {
                (column, cell.column_span)
            };
            if index + span > length - count {
                return Err(ModelError::InvalidCell(CellAddress {
                    table: id,
                    row,
                    column,
                }));
            }
        }
    }
    let (insert, remove) = match axis {
        Axis::Rows => (Table::insert_rows as Edit, Table::delete_rows as Edit),
        Axis::Columns => (Table::insert_columns as Edit, Table::delete_columns as Edit),
    };
    match op {
        Resize::Insert => {
            insert(&mut next, at, count).map_err(error)?;
            remove(&mut next, length, count).map_err(error)?;
            if at == 0 && next.grid().is_some() {
                let grid = next.grid_mut();
                grid.cross_first(rows, count, length).map_err(error)?;
            }
        }
        Resize::Delete => {
            insert(&mut next, length, count).map_err(error)?;
            remove(&mut next, at, count).map_err(error)?;
            // The value of a merged area goes with the track that held it. The rest of the area stays merged.
            for ((row, column), cell) in sheet.merged_cells() {
                let (index, span) = if rows {
                    (row, cell.row_span)
                } else {
                    (column, cell.column_span)
                };
                if (at..at + count).contains(&index) && index + span > at + count {
                    let (row, column) = if rows { (at, column) } else { (row, at) };
                    let empty = Cell {
                        text: String::new(),
                        ..next
                            .cell(row, column)
                            .cloned()
                            .ok_or(ModelError::InvalidLocation)?
                    };
                    next.set_typed(row, column, empty, CellValue::Blank)
                        .map_err(error)?;
                }
            }
        }
    }
    if rows && let (Some(old), Some(new)) = (sheet.grid(), next.grid()) {
        // A fitted height counts the lines beside the row, which another neighbor may not have.
        let (old, new) = (old.line_room(), new.line_room());
        let room = |spans: &[(std::ops::Range<u32>, u32)], row: u32| {
            let index = spans.partition_point(|(span, _)| span.end <= row);
            let span = spans.get(index).filter(|(span, _)| span.contains(&row));
            span.map_or(0, |(_, count)| *count)
        };
        let behind = match op {
            Resize::Insert => (at, at + count),
            Resize::Delete => (at + count, at),
        };
        let pairs = at.checked_sub(1).map(|row| (row, row)).into_iter();
        let changed: Vec<_> = pairs
            .chain([behind])
            .filter(|&(was, is)| room(&old, was) != room(&new, is))
            .map(|(_, is)| is)
            .collect();
        for row in changed {
            let grid = next.grid_mut();
            grid.rows.refit(row..row + 1).map_err(error)?;
        }
    }
    crate::remap::resize(tx, id, axis, at, count, op, next)
}

type Edit = fn(&mut Table, u32, u32) -> Result<(), TableError>;
