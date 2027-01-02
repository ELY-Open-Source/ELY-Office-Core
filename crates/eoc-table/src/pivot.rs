//! A PivotTable reads a versioned source and publishes its layout, cache and cells in one edit.
mod aggregate;
mod axis;
mod calculated;
mod captions;
mod charts;
mod form;
mod grouping;
mod joint;
mod keep;
mod kept;
mod limit;
mod look;
mod lost;
mod output;
mod painted;
mod report;
mod resize;
pub(crate) use resize::{rename_source, resize};
mod show;
mod source;
mod stacked;
#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::{
    CellAddress, CellRange, Document, Model, ModelError, Object, PivotCache, PivotField,
    PivotLayout, PivotTable, Snapshot, TableError, Transaction, tasks,
};

use crate::workbook::table;
pub use axis::{arrange_keys, grouped_items};
pub use form::{Frame, function_word, label_text, repeated};
pub use grouping::{Grouping, date_pattern, word_count};
pub use keep::{Keep, Keys};
pub use kept::{Outdated, outdated};
pub(crate) use kept::{projected, renamed};
pub use lost::lose_source;
pub(crate) use lost::part;
pub(crate) use report::side_by_side;
pub use report::{AxisItem, ItemKind, Report, summarize, summarize_until};
pub use source::{Status, fields, named_source, status};
pub use stacked::unstacked;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Model(ModelError),
    Table(TableError),
    Missing(CellAddress),
    /// The report at this cell stays as it is in the file, because its layout is not supported.
    Kept {
        anchor: CellAddress,
        /// It has conditional formats of its own, which a refresh would have to place anew.
        rules: bool,
    },
    /// The worksheet, table or name that the report at this cell reads from does not exist.
    MissingSource(CellAddress),
    Conflict(CellAddress),
    InvalidHeader(CellAddress),
    HeaderChanged(CellAddress),
    Grouping(u32),
    /// The formula of this calculated field cannot be read.
    Formula(u32),
    CacheUnavailable,
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

impl From<TableError> for Error {
    fn from(error: TableError) -> Self {
        Self::Table(error)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

fn charge(budget: &mut usize, amount: usize) -> Result<()> {
    *budget = budget
        .checked_sub(amount)
        .ok_or(TableError::ResourceLimit)?;
    Ok(())
}

fn cancelled(stop: &AtomicBool) -> Result<()> {
    if stop.load(Ordering::Relaxed) {
        return Err(Error::Model(ModelError::Cancelled));
    }
    tasks::checkpoint()?;
    Ok(())
}

pub fn get(snapshot: &Snapshot, anchor: CellAddress) -> Result<&PivotTable> {
    table(snapshot.model(), anchor.table)?
        .pivots()
        .iter()
        .find(|p| p.layout.anchor == anchor)
        .ok_or_else(|| kept::refusal(snapshot.model(), anchor))
}

/// The report that shows this cell, its filters included.
pub fn at(model: &Model, cell: CellAddress) -> Result<&PivotTable> {
    let inside = |area: &CellRange| {
        let (row, column) = (
            cell.row.checked_sub(area.first_row),
            cell.column.checked_sub(area.first_column),
        );
        row.is_some_and(|row| row < area.row_count)
            && column.is_some_and(|column| column < area.column_count)
    };
    let mut reports = table(model, cell.table)?.pivots().iter();
    reports
        .find(|report| report.areas().iter().any(inside))
        .ok_or_else(|| {
            let mut kept = model.kept_pivots().iter().map(|kept| kept.output);
            let here = kept.find(|area| area.table == cell.table && inside(area));
            let anchor = here.map_or(cell, |area| CellAddress {
                table: area.table,
                row: area.first_row,
                column: area.first_column,
            });
            kept::refusal(model, anchor)
        })
}

pub fn create(doc: &Document, base: &Snapshot, layout: PivotLayout) -> Result<Snapshot> {
    create_until(doc, base, layout, &AtomicBool::new(false))
}

pub fn create_until(
    doc: &Document,
    base: &Snapshot,
    mut layout: PivotLayout,
    stop: &AtomicBool,
) -> Result<Snapshot> {
    cancelled(stop)?;
    let latest = doc.checked_snapshot(base.version())?;
    layout.width = layout.source.column_count;
    layout.validate()?;
    let sheet = table(latest.model(), layout.anchor.table)?;
    if sheet
        .pivots()
        .iter()
        .any(|p| p.layout.anchor == layout.anchor)
    {
        return Err(Error::Conflict(layout.anchor));
    }
    let cache = Arc::new(source::read(&latest, layout.source, false, stop)?);
    joint::complete(&mut layout, &cache)?;
    source::respell(&mut layout, &cache);
    let draft = output::Draft {
        layout,
        cache,
        old: None,
    };
    output::publish(doc, &latest, vec![draft], None, stop)
}

/// Changes to field order, grouping or filtering use the current cache. Changing source reads it anew.
/// New groups and calculated fields reach the other reports on the same records. A group that the
/// layout leaves out stays with them; `group` takes it away.
pub fn update(doc: &Document, base: &Snapshot, layout: PivotLayout) -> Result<Snapshot> {
    update_all(doc, base, vec![layout])
}

/// Changes several reports in one edit, as one slicer does. When one is refused, none changes.
pub fn update_all(doc: &Document, base: &Snapshot, layouts: Vec<PivotLayout>) -> Result<Snapshot> {
    let layouts = crate::slicers::spread(base.model(), layouts)?;
    update_with(doc, base, layouts, None)
}

/// A further change that belongs to the same edit. It sees the new reports.
pub(crate) type Also<'a> =
    Box<dyn FnOnce(&mut Transaction<'_>) -> std::result::Result<(), ModelError> + 'a>;

/// Like `update_all`. The further change runs even when no report changes, and its failure changes nothing.
pub(crate) fn update_with(
    doc: &Document,
    base: &Snapshot,
    layouts: Vec<PivotLayout>,
    also: Option<Also<'_>>,
) -> Result<Snapshot> {
    change(doc, base, layouts, also, None)
}

/// Gives a source field these groups and no others, from the outer to the inner one. None at all
/// ungroups it. As in Excel, every report on the same records changes with it, and a slicer on a group
/// that is gone goes too.
pub fn group(
    doc: &Document,
    base: &Snapshot,
    anchor: CellAddress,
    field: u32,
    groups: Vec<PivotField>,
) -> Result<Snapshot> {
    let old = get(base, anchor)?;
    let layout = joint::regroup(&old.layout, field, groups)?;
    let names = |layout: &PivotLayout| -> Vec<String> {
        let groups = layout.placed().filter(|own| own.field == field);
        let names = groups.filter_map(|own| own.name().map(str::to_lowercase));
        names.collect()
    };
    let (mut gone, left) = (names(&old.layout), names(&layout));
    gone.retain(|name| !left.contains(name));
    let (mut reports, mut anchors) = (Vec::new(), Vec::new());
    for &id in base.model().order() {
        if let Object::Table(sheet) = base.model().object(id)? {
            let all = sheet.pivots().iter();
            for report in all.filter(|report| Arc::ptr_eq(&report.cache, &old.cache)) {
                reports.push((id, report.layout.name.clone()));
                anchors.push(report.layout.anchor);
            }
        }
    }
    let also = Box::new(move |tx: &mut Transaction<'_>| {
        crate::slicers::ungrouped(tx, &reports, &gone)?;
        crate::slicers::check_gaps(tx, &anchors, crate::slicers::Recheck::All)?;
        Ok(())
    });
    change(doc, base, vec![layout], Some(also), Some(field))
}

fn change(
    doc: &Document,
    base: &Snapshot,
    layouts: Vec<PivotLayout>,
    also: Option<Also<'_>>,
    regrouped: Option<u32>,
) -> Result<Snapshot> {
    let latest = doc.checked_snapshot(base.version())?;
    let stop = AtomicBool::new(false);
    let mut drafts = Vec::<output::Draft>::with_capacity(layouts.len());
    for mut layout in layouts {
        let previous = get(&latest, layout.anchor)?;
        if layout.source != previous.layout.source {
            layout.lost = None;
            layout.width = layout.source.column_count;
        }
        layout.validate()?;
        if drafts.iter().any(|d| d.old == Some(previous.output)) {
            return Err(Error::Conflict(layout.anchor));
        }
        let cache = if layout.source == previous.layout.source {
            Arc::clone(&previous.cache)
        } else if crate::slicers::controls_others(latest.model(), previous) {
            // Excel refuses another source until the other connections are released.
            return Err(ModelError::InvalidCell(layout.anchor).into());
        } else {
            Arc::new(source::read(&latest, layout.source, false, &stop)?)
        };
        captions::check(&previous.layout, &layout, &cache)?;
        joint::complete(&mut layout, &cache)?;
        source::respell(&mut layout, &cache);
        drafts.push(output::Draft {
            layout,
            cache,
            old: Some(previous.output),
        });
    }
    joint::spread(latest.model(), &mut drafts, regrouped)?;
    output::publish(doc, &latest, drafts, also, &stop)
}

pub fn refresh(doc: &Document, base: &Snapshot, anchor: CellAddress) -> Result<Snapshot> {
    refresh_until(doc, base, anchor, &AtomicBool::new(false))
}

pub fn refresh_until(
    doc: &Document,
    base: &Snapshot,
    anchor: CellAddress,
    stop: &AtomicBool,
) -> Result<Snapshot> {
    cancelled(stop)?;
    let latest = doc.checked_snapshot(base.version())?;
    let asked = get(&latest, anchor)?;
    let source = source::current(latest.model(), &asked.layout)?;
    let cache = Arc::new(source::read(&latest, source, true, stop)?);
    let mut drafts = Vec::new();
    // As in Excel, all reports on the same cache are refreshed together.
    for &id in latest.model().order() {
        let Object::Table(sheet) = latest.model().object(id)? else {
            continue;
        };
        for report in sheet.pivots() {
            if Arc::ptr_eq(&report.cache, &asked.cache) {
                drafts.push(output::Draft {
                    layout: rebound(report, source, &cache)?,
                    cache: Arc::clone(&cache),
                    old: Some(report.output),
                });
            }
        }
    }
    output::publish(doc, &latest, drafts, None, stop)
}

/// A field that a refresh took out of a report, because no column of the source has its name any more.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LostField {
    pub report: CellAddress,
    pub name: String,
}

/// The fields that reports used and that left them between two states, with their slicers and timelines.
/// Nobody asks before a refresh takes them out, so a host tells its user afterwards.
pub fn lost_fields(before: &Model, after: &Model) -> Result<Vec<LostField>> {
    let mut lost = Vec::new();
    for &id in before.order() {
        let Object::Table(sheet) = before.object(id)? else {
            continue;
        };
        for report in sheet.pivots() {
            let Some(next) = after.object(id).ok().and_then(|object| match object {
                Object::Table(sheet) => sheet
                    .pivots()
                    .iter()
                    .find(|next| next.layout.name == report.layout.name),
                _ => None,
            }) else {
                continue;
            };
            for (field, name) in (0..).zip(report.cache.fields()) {
                if next.cache.position(name).is_none()
                    && (joint::uses(&report.layout, field, name)
                        || crate::slicers::control(before, report, name))
                {
                    lost.push(LostField {
                        report: next.layout.anchor,
                        name: name.clone(),
                    });
                }
            }
        }
    }
    Ok(lost)
}

/// Each name once. Reports on the same records lose the same fields.
pub fn lost_names(lost: &[LostField]) -> Vec<&str> {
    let mut names = Vec::new();
    for LostField { name, .. } in lost {
        if !names.contains(&name.as_str()) {
            names.push(name.as_str());
        }
    }
    names
}

/// The layout on new records. Fields are found by their names. As in Excel, those whose columns were
/// deleted or got another heading leave the report. `lost_fields` names them.
fn rebound(previous: &PivotTable, source: CellRange, cache: &PivotCache) -> Result<PivotLayout> {
    let mut layout = previous.layout.clone();
    layout.source = source;
    layout.width = cache.fields().len() as u32;
    layout.lost = None;
    if previous.cache.fields() != cache.fields() {
        let names = previous.cache.fields();
        let gone = (0..)
            .zip(names)
            .filter(|(_, name)| cache.position(name).is_none());
        let (gone, lost): (BTreeSet<u32>, Vec<_>) =
            gone.map(|(field, name)| (field, name.as_str())).unzip();
        joint::leave(&mut layout, &gone)?;
        for own in &mut layout.calculated {
            own.formula = calculated::without(&own.formula, &lost);
        }
        if let Some(&first) = gone.first().filter(|_| !layout.filled()) {
            return Err(source::changed(source, first));
        }
        let rebind = |field: &mut u32| -> Result<()> {
            let name = &names[*field as usize];
            *field = cache
                .position(name)
                .ok_or_else(|| source::changed(source, *field))?;
            Ok(())
        };
        for field in layout
            .rows
            .iter_mut()
            .chain(&mut layout.columns)
            .chain(&mut layout.pages)
            .chain(&mut layout.filters)
        {
            rebind(&mut field.field)?;
        }
        for dates in &mut layout.dates {
            rebind(&mut dates.field)?;
        }
        for key in joint::keys(&mut layout) {
            rebind(&mut key.field)?;
        }
        for measure in &mut layout.values {
            // Calculated fields follow those of the source.
            let old = previous.cache.fields().len() as u32;
            match measure.field.checked_sub(old) {
                Some(own) => measure.field = cache.fields().len() as u32 + own,
                None => rebind(&mut measure.field)?,
            }
        }
    }
    source::respell(&mut layout, cache);
    Ok(layout)
}

pub fn delete(doc: &Document, base: &Snapshot, anchor: CellAddress) -> Result<Snapshot> {
    let latest = doc.checked_snapshot(base.version())?;
    let old = get(&latest, anchor)?;
    output::delete(doc, &latest, old.output)
}
