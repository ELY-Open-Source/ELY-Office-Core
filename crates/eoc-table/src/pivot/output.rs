use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CellAddress, CellHorizontal, CellKind, CellRange, CellValue,
    Document, Model, ModelError, Object, ObjectId, PivotCache, PivotField, PivotForm, PivotLayout,
    PivotTable, Snapshot, Table,
};

use super::charts::{self, Change};
use super::{Also, Error, Frame, Report, Result, cancelled, summarize_until, unstacked};
use crate::slicers::{self, Recheck};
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

/// `cells` are those of a report with this range, and `free` those that old reports leave.
fn check(
    snapshot: &Snapshot,
    sheet: &Table,
    range: CellRange,
    (old, cells, free): (&[CellRange], &[CellRange], &[CellRange]),
) -> Result<()> {
    if !range.fits(sheet) {
        return Err(ModelError::InvalidRange(range).into());
    }
    if let Some(at) = cells.iter().find_map(|&area| merged(sheet, area)) {
        return Err(Error::Conflict(at));
    }
    for region in sheet
        .pivots()
        .iter()
        .filter(|pivot| !old.contains(&pivot.output))
        .flat_map(PivotTable::areas)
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
        if cells.iter().any(|&area| overlaps(area, region)) {
            return Err(Error::Conflict(origin(region)));
        }
    }
    for (row, column) in cells.iter().flat_map(|&area| occupied(sheet, area)) {
        if !free.iter().any(|&a| contains(a, row, column))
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

/// The cells of the report with this range.
fn parts(sheet: &Table, output: CellRange) -> Vec<CellRange> {
    let pivots = sheet.pivots().iter();
    let own = pivots.filter(|pivot| pivot.output == output);
    own.flat_map(PivotTable::areas).collect()
}

pub(super) fn clear(sheet: &mut Table, row: u32, column: u32) -> Result<()> {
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

pub(super) fn write(sheet: &mut Table, row: u32, column: u32, value: &Value) -> Result<()> {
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
    // A name must be unique in the workbook. A new report joins an equal cache of its source, as in
    // Excel, unless it groups the fields in another way.
    fn bind(&mut self, model: &Model, replaced: &[CellRange]) -> Result<()> {
        let name = self.layout.name.to_lowercase();
        let mut shared = None;
        for &id in model.order() {
            let Object::Table(t) = model.object(id)? else {
                continue;
            };
            for pivot in t.pivots() {
                if !replaced.contains(&pivot.output) && pivot.layout.name.to_lowercase() == name {
                    return Err(ModelError::NameConflict.into());
                }
                if self.old.is_none()
                    && shared.is_none()
                    && pivot.layout.same_source(&self.layout)
                    && pivot.cache == self.cache
                    && super::joint::join(&mut self.layout, &pivot.layout)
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
    also: Option<Also<'_>>,
    stop: &AtomicBool,
) -> Result<Snapshot> {
    let model = snapshot.model();
    model.check_complete()?;
    let replaced: Vec<_> = drafts.iter().filter_map(|draft| draft.old).collect();
    let anchors: Vec<_> = drafts.iter().map(|draft| draft.layout.anchor).collect();
    let renamed = drafts.iter().filter_map(|draft| {
        let id = draft.layout.anchor.table;
        let reports = table(model, id).ok()?.pivots();
        let old = reports
            .iter()
            .find(|report| Some(report.output) == draft.old)?;
        let (old, new) = (&old.layout.name, &draft.layout.name);
        (old != new).then(|| (id, old.clone(), new.clone()))
    });
    let renamed: Vec<_> = renamed.collect();
    let mut names = HashSet::new();
    let mut reports = BTreeMap::<ObjectId, Vec<(Draft, Report)>>::new();
    for mut draft in drafts {
        // Files list these by field, so the order carries no meaning.
        let place = |field: &PivotField| (field.field, field.name().map(str::to_lowercase));
        draft.layout.filters.sort_by_key(place);
        draft.layout.dates.sort_by_key(|dates| dates.field);
        (draft.layout.tight, draft.layout.close) = (false, false);
        draft.bind(model, &replaced)?;
        if !names.insert(draft.layout.name.to_lowercase()) {
            return Err(ModelError::NameConflict.into());
        }
        super::grouping::settle(&mut draft.layout, &draft.cache)?;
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
    // A refresh can change what the slicers dim although the reports stay as they are.
    let same = || {
        slicers::gaps(model, &anchors, Recheck::All).is_empty()
            && slicers::unsorted(model, &anchors, Recheck::All, &[]).is_empty()
    };
    if changed.is_empty() && also.is_none() && same() {
        return Ok(doc.checked_snapshot(snapshot.version())?);
    }
    Ok(doc.edit(snapshot.version(), |tx| {
        for (id, next) in changed {
            tx.replace(id, Object::Table(next))?;
        }
        slicers::drop_fieldless(tx)?;
        charts::follow(tx, &plotted)?;
        slicers::rename_reports(tx, &renamed)?;
        match also {
            Some(also) => also(tx)?,
            None => slicers::check_gaps(tx, &anchors, Recheck::All)?,
        }
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(ModelError::Cancelled);
        }
        Ok(())
    })?)
}

/// One worksheet with its new reports.
pub(super) fn place(
    snapshot: &Snapshot,
    sheet: &Table,
    reports: Vec<(Draft, Report)>,
    stop: &AtomicBool,
) -> Result<Table> {
    let old: Vec<_> = reports.iter().filter_map(|(draft, _)| draft.old).collect();
    let free: Vec<_> = old.iter().flat_map(|&old| parts(sheet, old)).collect();
    let cells = |report: &Report, draft: &Draft| {
        let table = PivotTable {
            layout: draft.layout.clone(),
            output: report.range,
            body_columns: report.body_columns,
            cache: Arc::clone(&draft.cache),
        };
        table.areas()
    };
    let mut filled = Vec::new();
    for (draft, report) in &reports {
        let layout = &draft.layout;
        let own = cells(report, draft);
        check(snapshot, sheet, report.range, (&old, &own, &free))?;
        let before = draft.old.map_or_else(Vec::new, |old| parts(sheet, old));
        if layout.lost.is_none()
            && own
                .iter()
                .chain(&before)
                .any(|&area| overlaps(layout.source, area))
        {
            return Err(Error::Conflict(layout.anchor));
        }
        let mut others = filled.iter();
        if let Some(&other) = others.find(|&&a| own.iter().any(|&area| overlaps(a, area))) {
            return Err(Error::Conflict(origin(other)));
        }
        filled.extend(own);
    }
    let mut pivots = sheet.pivots().to_vec();
    let mut written = Vec::with_capacity(reports.len());
    let mut looks = Vec::new();
    let mut styled = Vec::with_capacity(reports.len());
    for (draft, report) in reports {
        styled.push((draft.old, draft.layout.clone()));
        let before = sheet.pivots().iter().find(|p| Some(p.output) == draft.old);
        if let Some(before) = before.filter(|p| p.cache.available())
            && !draft.layout.painted.is_empty()
        {
            let old = summarize_until(&before.layout, &before.cache, stop)?;
            looks.push((&before.layout, old, draft.layout.clone(), written.len()));
        }
        let pivot = PivotTable {
            layout: draft.layout,
            output: report.range,
            body_columns: report.body_columns,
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
    super::look::restyle(
        &mut next,
        styled
            .iter()
            .zip(&written)
            .map(|((old, layout), report)| (*old, layout, report)),
    )?;
    for &previous in &old {
        let own = parts(sheet, previous);
        check(snapshot, sheet, previous, (&old, &own, &free))?;
        // Formats that the old report gave its cells go with it. Others were set by hand.
        let given = given(sheet, previous);
        if !given.is_empty() {
            for (row, column) in own.iter().flat_map(|&area| area_cells(area)) {
                cancelled(stop)?;
                if sheet
                    .number_format(row, column)
                    .is_some_and(|code| given.contains(code))
                    && format_at(&written, row, column).is_none()
                {
                    next.set_number_format(row, column, None)?;
                }
            }
        }
        for area in own {
            clear_old(sheet, &mut next, area, &filled, stop)?;
        }
    }
    let mut painted = HashSet::new();
    for (layout, old, new, index) in &looks {
        let (old, new) = ((*layout, old), (new, &written[*index]));
        painted.extend(super::painted::repaint(sheet, &mut next, old, new, stop)?);
    }
    align(sheet, &mut next, &old, &written, stop)?;
    for report in written {
        let area = report.range;
        for (row, column) in area_cells(area) {
            cancelled(stop)?;
            let code = report.format(row - area.first_row, column - area.first_column);
            if code.is_some()
                && next.number_format(row, column) != code
                && !painted.contains(&(row, column))
            {
                next.set_number_format(row, column, code.map(str::to_owned))?;
            }
        }
        for row in 0..area.row_count {
            cancelled(stop)?;
            for column in (0..area.column_count).filter(|&column| report.covers(row, column)) {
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

/// One step of an indent, as Excel stores it.
const STEP: u32 = 85_725;

/// The label cells of the reports with these outputs whose fields share a column.
fn label_cells(sheet: &Table, old: &[CellRange]) -> Vec<(u32, u32)> {
    let mut cells = Vec::new();
    for pivot in sheet.pivots().iter().filter(|p| old.contains(&p.output)) {
        let Some(texts) = &pivot.layout.report else {
            continue;
        };
        let frame = Frame::new(&pivot.layout, texts);
        let opened = unstacked(&pivot.layout);
        let layout = opened.as_ref().unwrap_or(&pivot.layout);
        let fields = layout.rows.iter().zip(&frame.label_columns);
        let columns: BTreeSet<_> = fields
            .filter(|(field, _)| field.form == PivotForm::Compact)
            .map(|(_, column)| column)
            .collect();
        for row in frame.first_data_row()..pivot.output.row_count {
            let row = pivot.output.first_row + row;
            cells.extend(
                columns
                    .iter()
                    .map(|c| (row, pivot.output.first_column + **c)),
            );
        }
    }
    cells
}

/// Moves the indents of the row labels with them. A report that never had any gets none.
fn align(
    sheet: &Table,
    next: &mut Table,
    old: &[CellRange],
    written: &[Report],
    stop: &AtomicBool,
) -> Result<()> {
    let alignment = |sheet: &Table, (row, column): (u32, u32)| {
        let look = sheet.grid().and_then(|grid| grid.look(row, column));
        look.map(|look| look.alignment).unwrap_or_default()
    };
    let before = label_cells(sheet, old);
    let left = |at: &(u32, u32)| alignment(sheet, *at).horizontal == CellHorizontal::Left;
    if !old.is_empty() && !before.iter().any(left) {
        return Ok(());
    }
    let mut steps: BTreeMap<_, _> = before
        .into_iter()
        .filter(left)
        .map(|at| (at, None))
        .collect();
    for report in written {
        let (row, column) = (report.range.first_row, report.range.first_column);
        let cells = report.indents.iter();
        steps.extend(cells.map(|(at, step)| ((row + at.0, column + at.1), Some(*step))));
    }
    for (at, step) in steps {
        cancelled(stop)?;
        let (horizontal, indent_emu) = match step {
            Some(step) => (CellHorizontal::Left, step * STEP),
            None => (CellHorizontal::General, 0),
        };
        let own = alignment(next, at);
        if (own.horizontal, own.indent_emu) != (horizontal, indent_emu) {
            let (rows, columns) = (at.0..at.0 + 1, at.1..at.1 + 1);
            next.grid_mut().update_look(rows, columns, |look| {
                look.alignment.horizontal = horizontal;
                look.alignment.indent_emu = indent_emu;
            })?;
        }
    }
    Ok(())
}

/// The number formats a report gives its cells.
fn given(sheet: &Table, output: CellRange) -> HashSet<&str> {
    let mut codes = HashSet::new();
    for pivot in sheet.pivots().iter().filter(|p| p.output == output) {
        let values = pivot
            .layout
            .values
            .iter()
            .filter_map(|v| v.format.as_deref());
        let fields = pivot.layout.placed().filter_map(|f| f.format.as_deref());
        codes.extend(values.chain(fields));
    }
    codes
}

fn area_cells(area: CellRange) -> impl Iterator<Item = (u32, u32)> {
    let columns = area.first_column..area.first_column + area.column_count;
    (area.first_row..area.first_row + area.row_count)
        .flat_map(move |row| columns.clone().map(move |column| (row, column)))
}

fn format_at(reports: &[Report], row: u32, column: u32) -> Option<&str> {
    let report = reports
        .iter()
        .find(|report| contains(report.range, row, column))?;
    report.format(
        row - report.range.first_row,
        column - report.range.first_column,
    )
}

pub(super) fn delete(doc: &Document, snapshot: &Snapshot, old: CellRange) -> Result<Snapshot> {
    let sheet = table(snapshot.model(), old.table)?;
    let own = parts(sheet, old);
    check(snapshot, sheet, old, (&[old], &own, &own))?;
    let mut next = sheet.clone();
    let mut pivots = sheet.pivots().to_vec();
    pivots.retain(|p| p.output != old);
    next.set_pivots(pivots)?;
    let mut looks = next.pivot_looks().to_vec();
    looks.retain(|look| !super::look::covers(look, old));
    next.set_pivot_looks(looks)?;
    for area in own {
        clear_old(sheet, &mut next, area, &[], &AtomicBool::new(false))?;
    }
    Ok(doc.edit(snapshot.version(), |tx| {
        tx.replace(old.table, Object::Table(next))
    })?)
}
