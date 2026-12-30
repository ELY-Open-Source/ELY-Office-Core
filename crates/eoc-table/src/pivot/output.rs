use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellKind, CellRange, CellValue, Document, ModelError,
    Object, PivotCache, PivotLayout, PivotTable, Snapshot, Table,
};

use super::{Error, Result, cancelled, summarize_until};
use crate::workbook::table;

fn origin(range: CellRange) -> CellAddress {
    CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    }
}

fn contains(range: CellRange, row: u32, column: u32) -> bool {
    row.wrapping_sub(range.first_row) < range.row_count
        && column.wrapping_sub(range.first_column) < range.column_count
}

fn overlaps(a: CellRange, b: CellRange) -> bool {
    a.table == b.table
        && a.first_row < b.first_row + b.row_count
        && b.first_row < a.first_row + a.row_count
        && a.first_column < b.first_column + b.column_count
        && b.first_column < a.first_column + a.column_count
}

pub(super) fn merged(sheet: &Table, range: CellRange) -> Option<CellAddress> {
    sheet.merged_cells().find_map(|((row, column), cell)| {
        let span = CellRange {
            table: range.table,
            first_row: row,
            first_column: column,
            row_count: cell.row_span,
            column_count: cell.column_span,
        };
        overlaps(range, span).then_some(origin(span))
    })
}

fn occupied(sheet: &Table, area: CellRange) -> impl Iterator<Item = (u32, u32)> {
    sheet.occupied(
        area.first_row..area.first_row + area.row_count,
        area.first_column..area.first_column + area.column_count,
    )
}

fn check(
    snapshot: &Snapshot,
    sheet: &Table,
    range: CellRange,
    old: Option<CellRange>,
) -> Result<()> {
    if !range.fits(sheet) {
        return Err(ModelError::InvalidRange(range).into());
    }
    if let Some(at) = merged(sheet, range) {
        return Err(Error::Conflict(at));
    }
    for region in sheet
        .pivots()
        .iter()
        .map(|p| p.output)
        .filter(|&a| Some(a) != old)
        .chain(
            sheet
                .structured_tables()
                .iter()
                .map(|t| t.range(range.table)),
        )
        .chain(sheet.filters().iter().map(|f| CellRange {
            table: range.table,
            first_row: f.rows.start,
            first_column: f.columns.start,
            row_count: f.rows.end - f.rows.start,
            column_count: f.columns.end - f.columns.start,
        }))
        .chain(snapshot.spills().map(|(_, region)| region))
    {
        if overlaps(range, region) {
            return Err(Error::Conflict(origin(region)));
        }
    }
    for (row, column) in occupied(sheet, range) {
        if !old.is_some_and(|a| contains(a, row, column))
            || sheet.cell_kind(row, column) == CellKind::Formula
        {
            return Err(Error::Conflict(CellAddress {
                table: range.table,
                row,
                column,
            }));
        }
    }
    Ok(())
}

fn clear(sheet: &mut Table, row: u32, column: u32) -> Result<()> {
    if sheet.cell_kind(row, column) == CellKind::Blank {
        return Ok(());
    }
    if sheet
        .cell(row, column)
        .is_some_and(|cell| cell.style.is_some())
        || sheet.number_format(row, column).is_some()
    {
        sheet.set_value(row, column, CellValue::Blank)?;
    } else {
        sheet.remove(row, column);
    }
    Ok(())
}

fn clear_old(
    before: &Table,
    next: &mut Table,
    old: CellRange,
    keep: Option<CellRange>,
    stop: &AtomicBool,
) -> Result<()> {
    for (row, column) in occupied(before, old) {
        cancelled(stop)?;
        if !keep.is_some_and(|a| contains(a, row, column)) {
            clear(next, row, column)?;
        }
    }
    Ok(())
}

fn write(sheet: &mut Table, row: u32, column: u32, value: &Value) -> Result<()> {
    let data = match value {
        Value::Text(s) => CellValue::Text(s.clone()),
        Value::Number(n) => CellValue::Number(*n),
        Value::Boolean(b) => CellValue::Boolean(*b),
        Value::Error(code) => CellValue::Error(code.clone()),
        Value::Blank => return clear(sheet, row, column),
    };
    sheet.set_value(row, column, data)?;
    Ok(())
}

pub(super) fn publish(
    doc: &Document,
    snapshot: &Snapshot,
    layout: PivotLayout,
    cache: Arc<PivotCache>,
    old: Option<CellRange>,
    stop: &AtomicBool,
) -> Result<Snapshot> {
    let model = snapshot.model();
    model.check_complete()?;
    let name = layout.name.to_lowercase();
    let mut shared = None;
    for &id in model.order() {
        let Object::Table(t) = model.object(id)? else {
            continue;
        };
        for pivot in t.pivots() {
            if Some(pivot.output) != old && pivot.layout.name.to_lowercase() == name {
                return Err(ModelError::NameConflict.into());
            }
            if shared.is_none() && pivot.layout.source == layout.source && pivot.cache == cache {
                shared = Some(Arc::clone(&pivot.cache));
            }
        }
    }
    let cache = shared.unwrap_or(cache);
    let sheet = table(model, layout.anchor.table)?;
    let report = summarize_until(&layout, &cache, stop)?;
    let area = report.range;
    check(snapshot, sheet, area, old)?;
    if overlaps(layout.source, area) || old.is_some_and(|a| overlaps(layout.source, a)) {
        return Err(Error::Conflict(layout.anchor));
    }
    let mut pivots = sheet.pivots().to_vec();
    let pivot = PivotTable {
        layout,
        output: area,
        cache,
    };
    if let Some(index) = pivots.iter().position(|p| Some(p.output) == old) {
        pivots[index] = pivot;
    } else {
        pivots.push(pivot);
    }
    let mut next = sheet.clone();
    next.set_pivots(pivots)?;
    if let Some(previous) = old {
        check(snapshot, sheet, previous, old)?;
        clear_old(sheet, &mut next, previous, Some(area), stop)?;
    }
    for row in 0..area.row_count {
        cancelled(stop)?;
        for column in 0..area.column_count {
            let value = report
                .cell(row, column)
                .ok_or(ModelError::InvalidRange(area))?;
            write(
                &mut next,
                area.first_row + row,
                area.first_column + column,
                value,
            )?;
        }
    }
    cancelled(stop)?;
    if &next == sheet {
        return Ok(doc.checked_snapshot(snapshot.version())?);
    }
    Ok(doc.edit(snapshot.version(), |tx| {
        tx.replace(area.table, Object::Table(next))?;
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ModelError::Cancelled);
        }
        Ok(())
    })?)
}

pub(super) fn delete(doc: &Document, snapshot: &Snapshot, old: CellRange) -> Result<Snapshot> {
    let sheet = table(snapshot.model(), old.table)?;
    check(snapshot, sheet, old, Some(old))?;
    let mut next = sheet.clone();
    let mut pivots = sheet.pivots().to_vec();
    pivots.retain(|p| p.output != old);
    next.set_pivots(pivots)?;
    clear_old(sheet, &mut next, old, None, &AtomicBool::new(false))?;
    Ok(doc.edit(snapshot.version(), |tx| {
        tx.replace(old.table, Object::Table(next))
    })?)
}
