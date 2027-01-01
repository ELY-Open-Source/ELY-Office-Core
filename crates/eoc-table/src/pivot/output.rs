use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellKind, CellRange, CellValue, Document, Model,
    ModelError, Object, ObjectId, PivotCache, PivotLayout, PivotTable, Snapshot, Table,
};

use super::charts::{self, Change};
use super::{Error, Report, Result, cancelled, summarize_until};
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

fn check(snapshot: &Snapshot, sheet: &Table, range: CellRange, old: &[CellRange]) -> Result<()> {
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
        .filter(|a| !old.contains(a))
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
        if !old.iter().any(|&a| contains(a, row, column))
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
    keep: &[CellRange],
    stop: &AtomicBool,
) -> Result<()> {
    for (row, column) in occupied(before, old) {
        cancelled(stop)?;
        if !keep.iter().any(|&a| contains(a, row, column)) {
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
    // A value that is already there keeps the digits it was stored with.
    if sheet.value(row, column) == data {
        return Ok(());
    }
    sheet.set_value(row, column, data)?;
    Ok(())
}

/// A report to put in place of the one that has the old output.
pub(super) struct Draft {
    pub layout: PivotLayout,
    pub cache: Arc<PivotCache>,
    pub old: Option<CellRange>,
}

impl Draft {
    // A name must be unique in the workbook. Equal caches of one source are kept once.
    fn bind(&mut self, model: &Model, replaced: &[CellRange]) -> Result<()> {
        let name = self.layout.name.to_lowercase();
        // The cache read by a refresh stays apart from the old one, which marks the cells as written by it.
        let before = table(model, self.layout.anchor.table)?
            .pivots()
            .iter()
            .find(|pivot| Some(pivot.output) == self.old)
            .map(|pivot| &pivot.cache)
            .filter(|cache| !Arc::ptr_eq(cache, &self.cache));
        let mut shared = None;
        for &id in model.order() {
            let Object::Table(t) = model.object(id)? else {
                continue;
            };
            for pivot in t.pivots() {
                if !replaced.contains(&pivot.output) && pivot.layout.name.to_lowercase() == name {
                    return Err(ModelError::NameConflict.into());
                }
                if shared.is_none()
                    && pivot.layout.source == self.layout.source
                    && pivot.cache == self.cache
                    && before.is_none_or(|cache| !Arc::ptr_eq(cache, &pivot.cache))
                {
                    shared = Some(Arc::clone(&pivot.cache));
                }
            }
        }
        if let Some(cache) = shared {
            self.cache = cache;
        }
        Ok(())
    }
}

/// Publishes all drafts in one edit, or none of them.
pub(super) fn publish(
    doc: &Document,
    snapshot: &Snapshot,
    drafts: Vec<Draft>,
    stop: &AtomicBool,
) -> Result<Snapshot> {
    let model = snapshot.model();
    model.check_complete()?;
    let replaced: Vec<_> = drafts.iter().filter_map(|draft| draft.old).collect();
    let mut names = HashSet::new();
    let mut reports = BTreeMap::<ObjectId, Vec<(Draft, Report)>>::new();
    for mut draft in drafts {
        // Files list these by field, so the order carries no meaning.
        draft.layout.filters.sort_by_key(|field| field.field);
        draft.layout.dates.sort_by_key(|dates| dates.field);
        draft.bind(model, &replaced)?;
        if !names.insert(draft.layout.name.to_lowercase()) {
            return Err(ModelError::NameConflict.into());
        }
        let report = summarize_until(&draft.layout, &draft.cache, stop)?;
        let id = draft.layout.anchor.table;
        reports.entry(id).or_default().push((draft, report));
    }
    let drawn = |id: &ObjectId| {
        let sheet = table(model, *id);
        sheet.is_ok_and(|sheet| !sheet.drawings().is_empty())
    };
    let mut plotted = Vec::new();
    if model.order().iter().any(drawn) {
        for (draft, report) in reports.values().flatten() {
            plotted.extend(draft.old.map(|old| Change {
                old,
                report: report.clone(),
            }));
        }
    }
    let mut changed = Vec::new();
    for (id, reports) in reports {
        let sheet = table(model, id)?;
        let next = place(snapshot, sheet, reports, stop)?;
        if &next != sheet {
            changed.push((id, next));
        }
    }
    cancelled(stop)?;
    if changed.is_empty() {
        return Ok(doc.checked_snapshot(snapshot.version())?);
    }
    Ok(doc.edit(snapshot.version(), |tx| {
        for (id, next) in changed {
            tx.replace(id, Object::Table(next))?;
        }
        charts::follow(tx, &plotted)?;
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ModelError::Cancelled);
        }
        Ok(())
    })?)
}

/// One worksheet with its new reports.
fn place(
    snapshot: &Snapshot,
    sheet: &Table,
    reports: Vec<(Draft, Report)>,
    stop: &AtomicBool,
) -> Result<Table> {
    let old: Vec<_> = reports.iter().filter_map(|(draft, _)| draft.old).collect();
    let areas: Vec<_> = reports.iter().map(|(_, report)| report.range).collect();
    for (index, (draft, report)) in reports.iter().enumerate() {
        let layout = &draft.layout;
        check(snapshot, sheet, report.range, &old)?;
        if overlaps(layout.source, report.range)
            || draft.old.is_some_and(|a| overlaps(layout.source, a))
        {
            return Err(Error::Conflict(layout.anchor));
        }
        if let Some(&other) = areas[..index].iter().find(|&&a| overlaps(a, report.range)) {
            return Err(Error::Conflict(origin(other)));
        }
    }
    let mut pivots = sheet.pivots().to_vec();
    let mut written = Vec::with_capacity(reports.len());
    for (draft, report) in reports {
        let pivot = PivotTable {
            layout: draft.layout,
            output: report.range,
            cache: draft.cache,
        };
        // A new output may equal the old one of another report, so the sheet decides the place.
        let index = sheet
            .pivots()
            .iter()
            .position(|p| Some(p.output) == draft.old);
        match index {
            Some(index) => pivots[index] = pivot,
            None => pivots.push(pivot),
        }
        written.push(report);
    }
    let mut next = sheet.clone();
    next.set_pivots(pivots)?;
    for &previous in &old {
        check(snapshot, sheet, previous, &old)?;
        clear_old(sheet, &mut next, previous, &areas, stop)?;
    }
    for report in written {
        let area = report.range;
        for row in 0..area.row_count {
            cancelled(stop)?;
            for column in 0..area.column_count {
                let value = report
                    .cell(row, column)
                    .ok_or(ModelError::InvalidRange(area))?;
                let (row, column) = (area.first_row + row, area.first_column + column);
                write(&mut next, row, column, value)?;
            }
        }
    }
    Ok(next)
}

pub(super) fn delete(doc: &Document, snapshot: &Snapshot, old: CellRange) -> Result<Snapshot> {
    let sheet = table(snapshot.model(), old.table)?;
    check(snapshot, sheet, old, &[old])?;
    let mut next = sheet.clone();
    let mut pivots = sheet.pivots().to_vec();
    pivots.retain(|p| p.output != old);
    next.set_pivots(pivots)?;
    clear_old(sheet, &mut next, old, &[], &AtomicBool::new(false))?;
    Ok(doc.edit(snapshot.version(), |tx| {
        tx.replace(old.table, Object::Table(next))
    })?)
}
