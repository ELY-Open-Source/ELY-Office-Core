use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellKind, CellRange, CellValue, Model, ModelError,
    PivotCache, PivotItem, PivotLayout, Snapshot, Table, tasks,
};

use super::{Error, Result, cancelled, get};
use crate::formula::{ExpressionKind, parse};
use crate::workbook::table;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Current,
    SourceChanged(CellAddress),
    Unconfirmed(CellAddress),
    CacheUnavailable,
}

/// The range of a table with its headings but without its totals, or the range a defined name stands for.
/// None when the name is unknown or its formula is not a plain range.
pub fn named_source(model: &Model, name: &str) -> Option<CellRange> {
    if let Some((sheet, found)) = model.structured_table(name) {
        return found.header.then(|| found.filter_range(sheet));
    }
    let entry = model.defined_name(None, name)?;
    let formula = parse(&entry.formula).ok()?;
    let ExpressionKind::Reference(index) = formula.nodes()[formula.root()].kind else {
        return None;
    };
    let reference = &formula.references()[index];
    if reference.workbook.is_some() || reference.end_sheet.is_some() {
        return None;
    }
    reference.range(model.sheet_by_name(reference.sheet.as_deref()?)?)
}

/// Where the values of a report are now.
pub(super) fn current(model: &Model, layout: &PivotLayout) -> Result<CellRange> {
    let missing = Error::MissingSource(layout.anchor);
    match (&layout.source_name, &layout.lost) {
        (Some(name), _) => named_source(model, name).ok_or(missing),
        (None, None) => Ok(layout.source),
        // A worksheet that has the old name again is the source again.
        (None, Some(lost)) => {
            let named = lost.sheet.as_deref().filter(|_| !lost.linked);
            let sheet = named.and_then(|name| model.sheet_by_name(name));
            Ok(CellRange {
                table: sheet.ok_or(missing)?,
                ..layout.source
            })
        }
    }
}

/// Excel reads the rows in use and one empty row below them, however far the source reaches.
fn records(snapshot: &Snapshot, sheet: &Table, source: CellRange) -> u32 {
    let columns = source.first_column..source.first_column + source.column_count;
    let end = source.first_row + source.row_count;
    let filled = sheet
        .cells()
        .filter(|((row, column), _)| {
            columns.contains(column) && sheet.cell_kind(*row, *column) != CellKind::Blank
        })
        .map(|((row, _), _)| row);
    let results = snapshot
        .results_in(source.table, source.first_row..end, columns.clone())
        .map(|(at, _)| at.row);
    let last = filled.chain(results).filter(|row| *row < end).max();
    let used = last.map_or(0, |row| (row + 1).saturating_sub(source.first_row));
    (used.max(1) + 1).min(source.row_count) - 1
}

fn address(source: CellRange, row: u32, column: u32) -> CellAddress {
    CellAddress {
        table: source.table,
        row: source.first_row + row,
        column: source.first_column + column,
    }
}

fn source_table(snapshot: &Snapshot, source: CellRange) -> Result<&Table> {
    snapshot.model().check_complete()?;
    let sheet = table(snapshot.model(), source.table)?;
    if !source.fits(sheet) || source.row_count < 2 {
        return Err(ModelError::InvalidRange(source).into());
    }
    if let Some(at) = super::output::merged(sheet, source) {
        return Err(Error::Conflict(at));
    }
    Ok(sheet)
}

fn read_value(snapshot: &Snapshot, sheet: &Table, at: CellAddress) -> Result<Value> {
    if let Some(value) = snapshot.checked_result(at)? {
        return Ok(value.clone());
    }
    Ok(match sheet.value(at.row, at.column) {
        CellValue::Text(s) => Value::Text(s),
        CellValue::Number(n) => Value::Number(n),
        CellValue::Boolean(b) => Value::Boolean(b),
        CellValue::Error(code) => Value::Error(code),
        CellValue::Blank => Value::Blank,
        CellValue::Formula(_) => return Err(ModelError::UnconfirmedCell(at).into()),
    })
}

fn label(value: Value, at: CellAddress) -> Result<String> {
    match value {
        Value::Text(s) if !s.trim().is_empty() && !s.contains('\0') => Ok(s),
        Value::Number(n) if n.is_finite() => Ok(n.to_string()),
        Value::Boolean(b) => Ok(if b { "TRUE" } else { "FALSE" }.into()),
        _ => Err(Error::InvalidHeader(at)),
    }
}

/// A new report needs a name for each of its fields. One that is refreshed can have got empty columns.
fn headers(
    snapshot: &Snapshot,
    sheet: &Table,
    source: CellRange,
    refreshed: bool,
) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    (0..source.column_count)
        .map(|column| {
            let at = address(source, 0, column);
            let name = match read_value(snapshot, sheet, at)? {
                Value::Blank if refreshed => unnamed(column),
                value => label(value, at)?,
            };
            if !seen.insert(name.to_lowercase()) {
                return Err(Error::InvalidHeader(at));
            }
            Ok(name)
        })
        .collect()
}

/// What Excel 16.0.20625 calls a field whose heading is empty when it refreshes a report.
fn unnamed(column: u32) -> String {
    format!("Field{}", column + 1)
}

pub fn fields(snapshot: &Snapshot, source: CellRange) -> Result<Vec<String>> {
    headers(snapshot, source_table(snapshot, source)?, source, false)
}

pub(super) fn read(
    snapshot: &Snapshot,
    source: CellRange,
    refreshed: bool,
    stop: &AtomicBool,
) -> Result<PivotCache> {
    let sheet = source_table(snapshot, source)?;
    let names = headers(snapshot, sheet, source, refreshed)?;
    let rows = records(snapshot, sheet, source) as usize;
    PivotCache::from_fn(names, rows, |row, column| {
        if column == 0 && row.is_multiple_of(1024) {
            cancelled(stop)?;
        }
        read_value(snapshot, sheet, address(source, row as u32 + 1, column))
    })
}

/// The heading of a field is no longer the one of the records.
pub(super) fn changed(snapshot: &Snapshot, source: CellRange, column: u32) -> Error {
    let at = address(source, 0, column.min(source.column_count - 1));
    let sheet = table(snapshot.model(), source.table);
    let value = sheet.map(|sheet| sheet.value(at.row, at.column));
    if value == Ok(CellValue::Blank) {
        Error::InvalidHeader(at)
    } else {
        Error::HeaderChanged(at)
    }
}

/// A selection shows its items as the records spell them.
pub(super) fn respell(layout: &mut PivotLayout, cache: &PivotCache) {
    let axes = layout.rows.iter_mut().chain(&mut layout.columns);
    for field in axes.chain(&mut layout.pages).chain(&mut layout.filters) {
        let Some(include) = &mut field.include else {
            continue;
        };
        let known: HashSet<_> = cache.column(field.field).collect();
        for item in include {
            if let Some(own) = known.get(item) {
                item.clone_from(own);
            }
        }
    }
}

/// Compare the actual source values, including confirmed formula and spill results.
pub fn status(snapshot: &Snapshot, anchor: CellAddress) -> Result<Status> {
    let pivot = get(snapshot, anchor)?;
    if !pivot.cache.available() {
        return Ok(Status::CacheUnavailable);
    }
    let source = current(snapshot.model(), &pivot.layout)?;
    compare(snapshot, source, &pivot.cache)
}

/// Whether the cells of a source still hold the records of a cache.
pub(super) fn compare(
    snapshot: &Snapshot,
    source: CellRange,
    cache: &PivotCache,
) -> Result<Status> {
    if source.column_count as usize != cache.fields().len() {
        return Ok(Status::SourceChanged(address(source, 0, 0)));
    }
    let sheet = source_table(snapshot, source)?;
    let rows = records(snapshot, sheet, source);
    let mut pending = None;
    for row in 0..=rows {
        if row.is_multiple_of(1024) {
            tasks::checkpoint()?;
        }
        if row as usize > cache.len() {
            return Ok(Status::SourceChanged(address(source, row, 0)));
        }
        for column in 0..source.column_count {
            let at = address(source, row, column);
            let current = match read_value(snapshot, sheet, at) {
                Ok(value) => value,
                Err(Error::Model(ModelError::UnconfirmedCell(_))) => {
                    pending.get_or_insert(at);
                    continue;
                }
                Err(error) => return Err(error),
            };
            let same = if row == 0 && current == Value::Blank {
                unnamed(column) == cache.fields()[column as usize]
            } else if row == 0 {
                label(current, at).is_ok_and(|name| name == cache.fields()[column as usize])
            } else {
                let record = cache.record(row as usize - 1);
                let old = record.and_then(|record| record.get(column as usize));
                // Another spelling is the same item.
                old.is_some_and(|old| PivotItem::try_from(current).is_ok_and(|new| *old == new))
            };
            if !same {
                return Ok(Status::SourceChanged(at));
            }
        }
    }
    // Excel counts empty rows up to the last one in use anywhere on the sheet.
    let spare = rows as usize..cache.len();
    let empty = |row: usize| {
        let mut record = cache.record(row).into_iter().flatten();
        record.all(PivotItem::is_blank)
    };
    if cache.len() < rows as usize
        || cache.len() >= source.row_count as usize
        || !spare.into_iter().all(empty)
    {
        return Ok(Status::SourceChanged(address(source, 0, 0)));
    }
    Ok(pending.map_or(Status::Current, Status::Unconfirmed))
}
