//! Excel tables. A column definition is independent of changes to one of its data cells.
mod references;
mod resize;

use crate::{formula, workbook::table};
use eoc_model::{
    CellAddress, CellKind, CellRange, CellValue, EditTarget, FormulaKind, FormulaRegion, Model,
    ModelError, Object, ObjectId, StructuredColumn, StructuredTable, Table, TableError, TableTotal,
    TotalFunction, Transaction,
};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::atomic::{AtomicU32, Ordering};

pub(crate) use references::{map_templates, rewrite_templates};
pub use references::{remove, rename, rename_column};
pub(crate) use resize::{project_name, resize};

type Result<T> = std::result::Result<T, ModelError>;
type Tables = BTreeMap<ObjectId, Table>;
const LIMIT: usize = 256 * 1024 * 1024;
static NEXT: AtomicU32 = AtomicU32::new(1);

fn error(e: TableError) -> ModelError {
    match e {
        TableError::ResourceLimit => ModelError::ResourceLimit,
        _ => ModelError::InvalidLocation,
    }
}

fn writable(model: &Model, sheet: ObjectId) -> Result<&Table> {
    model.check_complete()?;
    model.check_edit_target(EditTarget::Object(sheet))?;
    table(model, sheet)
}

fn check_name(model: &Model, name: &str, current: Option<u32>) -> Result<()> {
    if !formula::valid_name(name) {
        return Err(ModelError::InvalidSheetName);
    }
    let key = name.to_uppercase();
    if model.defined_names().any(|n| n.name.to_uppercase() == key)
        || model
            .structured_table(name)
            .is_some_and(|(_, t)| Some(t.id) != current)
    {
        return Err(ModelError::NameConflict);
    }
    Ok(())
}

fn header(name: &str) -> Result<()> {
    if name.is_empty()
        || name.trim() != name
        || name.contains('\0')
        || name.encode_utf16().take(256).count() > 255
    {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

fn new_id(model: &Model) -> Result<u32> {
    let mut used = BTreeSet::new();
    for &id in model.order() {
        if let Object::Table(sheet) = model.object(id)? {
            used.extend(sheet.structured_tables().iter().map(|t| t.id));
        }
    }
    loop {
        let id = NEXT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
            .map_err(|_| ModelError::IdExhausted)?;
        if !used.contains(&id) {
            return Ok(id);
        }
    }
}

fn column(id: u32, name: String) -> StructuredColumn {
    StructuredColumn {
        id,
        name,
        calculated: None,
        array: false,
        total: TableTotal::None,
        total_array: false,
    }
}

fn index(t: &StructuredTable, id: u32) -> Result<usize> {
    t.columns
        .iter()
        .position(|c| c.id == id)
        .ok_or(ModelError::InvalidLocation)
}

fn metadata(sheet: &mut Table, tables: Vec<StructuredTable>) -> Result<()> {
    let mut filters = sheet.filters().to_vec();
    filters.retain_mut(|f| {
        let Some(id) = f.table_id else { return true };
        let Some(t) = tables.iter().find(|t| t.id == id && t.filter) else {
            return false;
        };
        f.rows = t.rows.start..t.data_rows().end;
        f.columns = t.column_range();
        true
    });
    sheet.set_structured_tables(tables).map_err(error)?;
    if filters != sheet.filters() {
        sheet.set_filters(filters).map_err(error)?;
    }
    Ok(())
}

/// Create from an existing header row and at least one data row.
pub fn create(tx: &mut Transaction<'_>, range: CellRange, name: &str) -> Result<u32> {
    let sheet = range.table;
    let mut grid = writable(tx.model(), sheet)?.clone();
    if !range.fits(&grid) || range.row_count < 2 {
        return Err(ModelError::InvalidRange(range));
    }
    check_name(tx.model(), name, None)?;
    let mut columns = Vec::new();
    let mut names = BTreeSet::new();
    for i in 0..range.column_count {
        let c = range.first_column + i;
        let CellValue::Text(title) = grid.value(range.first_row, c) else {
            return Err(ModelError::InvalidCell(CellAddress {
                table: sheet,
                row: range.first_row,
                column: c,
            }));
        };
        header(&title)?;
        if !names.insert(title.to_uppercase()) {
            return Err(ModelError::NameConflict);
        }
        columns.push(column(i + 1, title));
    }
    let id = new_id(tx.model())?;
    let mut tables = grid.structured_tables().to_vec();
    tables.push(StructuredTable {
        id,
        name: name.into(),
        rows: range.first_row..range.first_row + range.row_count,
        first_column: range.first_column,
        columns,
        header: true,
        totals: false,
        filter: true,
        appearance: None,
    });
    metadata(&mut grid, tables)?;
    tx.replace(sheet, Object::Table(grid))?;
    Ok(id)
}

fn change(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    id: u32,
    apply: impl FnOnce(&mut Table, &mut StructuredTable) -> Result<()>,
) -> Result<()> {
    let mut grid = writable(tx.model(), sheet)?.clone();
    let mut tables = grid.structured_tables().to_vec();
    let t = tables
        .iter_mut()
        .find(|t| t.id == id)
        .ok_or(ModelError::InvalidLocation)?;
    apply(&mut grid, t)?;
    metadata(&mut grid, tables)?;
    tx.replace(sheet, Object::Table(grid))
}

fn parse(source: &str) -> Result<formula::Formula> {
    if !source.starts_with('=') {
        return Err(ModelError::InvalidFormula);
    }
    formula::parse(source).map_err(|_| ModelError::InvalidFormula)
}

fn fill(
    grid: &mut Table,
    t: &StructuredTable,
    i: usize,
    rows: Range<u32>,
    remaining: &mut usize,
    overwrite: bool,
) -> Result<()> {
    let Some(source) = &t.columns[i].calculated else {
        return Ok(());
    };
    let parsed = parse(source)?;
    let column = t.first_column + i as u32;
    let first = t.data_rows().start;
    let start = i64::from(first);
    // A new row follows the others: arrays of their own from a file, or cells that the column calculates.
    let own = t.columns[i].array && grid.formula_region(first, column).is_some();
    let mut arrays = Vec::new();
    for row in rows {
        if !overwrite && grid.cell_kind(row, column) != CellKind::Blank {
            continue;
        }
        let value = parsed
            .shifted(i64::from(row) - start, 0)
            .map_err(|_| ModelError::InvalidFormula)?;
        *remaining = remaining
            .checked_sub(value.len() + size_of::<eoc_model::Cell>())
            .ok_or(ModelError::ResourceLimit)?;
        grid.set_value(row, column, CellValue::Formula(value))
            .map_err(error)?;
        if own && grid.formula_region(row, column).is_none() {
            arrays.push(FormulaRegion {
                rows: row..row + 1,
                columns: column..column + 1,
                kind: FormulaKind::Dynamic,
            });
        }
    }
    if arrays.is_empty() {
        return Ok(());
    }
    arrays.extend_from_slice(grid.formula_regions());
    grid.set_formula_regions(arrays).map_err(error)
}

pub fn set_calculated(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    id: u32,
    column_id: u32,
    formula: Option<String>,
) -> Result<()> {
    let array = match &formula {
        Some(source) => {
            let tables = table(tx.model(), sheet)?.structured_tables();
            let owner = tables.iter().find(|table| table.id == id);
            let owner = owner.ok_or(ModelError::InvalidLocation)?;
            let first = CellAddress {
                table: sheet,
                row: owner.data_rows().start,
                column: owner.first_column + index(owner, column_id)? as u32,
            };
            parse(source)?.stores_array(tx.model(), first)
        }
        None => false,
    };
    change(tx, sheet, id, |grid, t| {
        let i = index(t, column_id)?;
        if let Some(source) = formula {
            t.columns[i].calculated = Some(source);
            // The mark is for the file. Here the column calculates its cells, which are no arrays of their own.
            t.columns[i].array = false;
            let mut remaining = LIMIT;
            fill(grid, t, i, t.data_rows(), &mut remaining, true)?;
            t.columns[i].array = array;
        } else if let Some(previous) = t.columns[i].calculated.take() {
            let parsed = parse(&previous)?;
            let column = t.first_column + i as u32;
            for row in t.data_rows() {
                if let Some(actual) = grid.formula(row, column) {
                    let source = parsed
                        .shifted(i64::from(row - t.data_rows().start), 0)
                        .map_err(|_| ModelError::InvalidFormula)?;
                    if source == actual {
                        grid.set_value(row, column, CellValue::Blank)
                            .map_err(error)?;
                    }
                }
            }
        }
        Ok(())
    })
}

fn total_value(column: &StructuredColumn) -> Result<CellValue> {
    use TotalFunction::*;
    Ok(match &column.total {
        TableTotal::None => CellValue::Blank,
        TableTotal::Label(text) => CellValue::Text(text.clone()),
        TableTotal::Formula(source) => {
            parse(source)?;
            CellValue::Formula(source.clone())
        }
        TableTotal::Function(function) => {
            let code = match function {
                Average => 101,
                CountNums => 102,
                Count => 103,
                Max => 104,
                Min => 105,
                StdDev => 107,
                Sum => 109,
                Var => 110,
            };
            let name = references::escaped(&column.name);
            let source = format!("=SUBTOTAL({code},[{name}])");
            parse(&source)?;
            CellValue::Formula(source)
        }
    })
}

fn totals(grid: &mut Table, t: &mut StructuredTable, show: bool) -> Result<()> {
    if t.totals == show {
        return Ok(());
    }
    let row = if show { t.rows.end } else { t.rows.end - 1 };
    if row >= grid.rows() {
        return Err(ModelError::InvalidLocation);
    }
    for (i, column) in t.column_range().enumerate() {
        let value = if show {
            if grid.cell_kind(row, column) != CellKind::Blank {
                return Err(ModelError::InvalidLocation);
            }
            total_value(&t.columns[i])?
        } else {
            CellValue::Blank
        };
        if value != CellValue::Blank || grid.cell_kind(row, column) != CellKind::Blank {
            grid.set_value(row, column, value).map_err(error)?;
        }
    }
    t.rows.end = row + u32::from(show);
    t.totals = show;
    Ok(())
}

pub fn set_totals(tx: &mut Transaction<'_>, sheet: ObjectId, id: u32, show: bool) -> Result<()> {
    change(tx, sheet, id, |grid, t| totals(grid, t, show))
}

pub fn set_total(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    id: u32,
    column_id: u32,
    total: TableTotal,
) -> Result<()> {
    change(tx, sheet, id, |grid, t| {
        let i = index(t, column_id)?;
        t.columns[i].total = total;
        if !t.totals {
            return totals(grid, t, true);
        }
        let value = total_value(&t.columns[i])?;
        grid.set_value(t.rows.end - 1, t.first_column + i as u32, value)
            .map_err(error)
    })
}

pub(crate) fn on_set(model: &Model, at: CellAddress, grid: &mut Table) -> Result<()> {
    let CellAddress {
        table: sheet,
        row,
        column: col,
    } = at;
    if grid.structured_tables().is_empty() {
        return Ok(());
    }
    let old = table(model, sheet)?;
    let changed = grid.value(row, col);
    // Earlier cells of a batch may already have extended the table or set another column's total.
    let was_blank = old.cell_kind(row, col) == CellKind::Blank;
    let extend = changed != CellValue::Blank && was_blank && grid.structured_at(row, col).is_none();
    let mut targets = grid
        .structured_tables()
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            t.contains(row, col)
                || (extend
                    && ((!t.totals && row == t.rows.end && t.column_range().contains(&col))
                        || t.header
                            && row == t.rows.start
                            && t.column_range().end == col
                            && matches!(changed, CellValue::Text(_))))
        });
    let Some((pos, t)) = targets.next() else {
        return Ok(());
    };
    if targets.next().is_some() {
        return Err(ModelError::InvalidCell(at));
    }
    if t.data_rows().contains(&row)
        && t.column_range().contains(&col)
        && (!was_blank
            || !matches!(changed, CellValue::Formula(_))
            || t.columns[(col - t.first_column) as usize]
                .calculated
                .is_some()
            || grid
                .occupied(t.data_rows(), col..col + 1)
                .any(|(r, _)| r != row))
    {
        return Ok(());
    }
    let mut definitions = grid.structured_tables().to_vec();
    let updated = &mut definitions[pos];
    let mut remaining = LIMIT;
    if row == updated.rows.end {
        writable(model, sheet)?;
        updated.rows.end += 1;
        for i in 0..updated.columns.len() {
            fill(grid, updated, i, row..row + 1, &mut remaining, false)?;
        }
    } else if col == updated.column_range().end {
        writable(model, sheet)?;
        let CellValue::Text(title) = changed else {
            return Err(ModelError::InvalidCell(at));
        };
        header(&title)?;
        if updated.column(&title).is_some() {
            return Err(ModelError::NameConflict);
        }
        let id = updated
            .columns
            .iter()
            .map(|c| c.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or(ModelError::IdExhausted)?;
        updated.columns.push(column(id, title));
    } else {
        let i = (col - updated.first_column) as usize;
        if row == updated.rows.start && updated.header {
            return if changed == CellValue::Text(updated.columns[i].name.clone()) {
                Ok(())
            } else {
                Err(ModelError::InvalidCell(at))
            };
        }
        if updated.totals && row == updated.rows.end - 1 {
            updated.columns[i].total_array = match &changed {
                CellValue::Formula(source) => parse(source)?.stores_array(model, at),
                _ => false,
            };
            updated.columns[i].total = match changed {
                CellValue::Formula(code) => TableTotal::Formula(code),
                CellValue::Text(text) => TableTotal::Label(text),
                CellValue::Blank => TableTotal::None,
                _ => return Err(ModelError::InvalidCell(at)),
            };
        } else if let CellValue::Formula(source) = changed {
            writable(model, sheet)?;
            let parsed = parse(&source)?;
            let template = parsed
                .shifted(i64::from(updated.data_rows().start) - i64::from(row), 0)
                .map_err(|_| ModelError::InvalidFormula)?;
            updated.columns[i].calculated = Some(template);
            updated.columns[i].array = false;
            fill(grid, updated, i, updated.data_rows(), &mut remaining, false)?;
            updated.columns[i].array = parsed.stores_array(model, at);
        } else {
            return Ok(());
        }
    }
    metadata(grid, definitions)
}
