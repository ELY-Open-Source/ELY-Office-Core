//! A PivotTable reads a versioned source and publishes its layout, cache and cells in one edit.
mod aggregate;
mod axis;
mod form;
mod output;
mod report;
mod resize;
pub(crate) use resize::resize;
mod source;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eoc_model::{
    CellAddress, Document, ModelError, PivotLayout, PivotTable, Snapshot, TableError, tasks,
};

use crate::workbook::table;
pub use axis::{arrange_keys, grouped_items};
pub use form::{Frame, label_text, repeated};
pub use report::{AxisItem, ItemKind, Report, summarize, summarize_until};
pub use source::{Status, fields, status};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Model(ModelError),
    Table(TableError),
    Missing(CellAddress),
    Conflict(CellAddress),
    InvalidHeader(CellAddress),
    HeaderChanged(CellAddress),
    Grouping(u32),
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
        .ok_or(Error::Missing(anchor))
}

pub fn create(doc: &Document, base: &Snapshot, layout: PivotLayout) -> Result<Snapshot> {
    create_until(doc, base, layout, &AtomicBool::new(false))
}

pub fn create_until(
    doc: &Document,
    base: &Snapshot,
    layout: PivotLayout,
    stop: &AtomicBool,
) -> Result<Snapshot> {
    cancelled(stop)?;
    let latest = doc.checked_snapshot(base.version())?;
    layout.validate()?;
    let sheet = table(latest.model(), layout.anchor.table)?;
    if sheet
        .pivots()
        .iter()
        .any(|p| p.layout.anchor == layout.anchor)
    {
        return Err(Error::Conflict(layout.anchor));
    }
    let cache = Arc::new(source::read(&latest, layout.source, stop)?);
    output::publish(doc, &latest, layout, cache, None, stop)
}

/// Changes to field order, grouping or filtering use the current cache. Changing source reads it anew.
pub fn update(doc: &Document, base: &Snapshot, layout: PivotLayout) -> Result<Snapshot> {
    let latest = doc.checked_snapshot(base.version())?;
    let previous = get(&latest, layout.anchor)?;
    layout.validate()?;
    let stop = AtomicBool::new(false);
    let cache = if layout.source == previous.layout.source {
        Arc::clone(&previous.cache)
    } else {
        Arc::new(source::read(&latest, layout.source, &stop)?)
    };
    output::publish(doc, &latest, layout, cache, Some(previous.output), &stop)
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
    let previous = get(&latest, anchor)?;
    let source = previous.layout.source;
    let cache = source::read(&latest, source, stop)?;
    let mut layout = previous.layout.clone();
    if previous.cache.fields() != cache.fields() {
        let rebind = |field: &mut u32| -> Result<()> {
            let name = &previous.cache.fields()[*field as usize];
            *field = cache
                .position(name)
                .ok_or(Error::HeaderChanged(CellAddress {
                    table: source.table,
                    row: source.first_row,
                    column: source.first_column + *field,
                }))?;
            Ok(())
        };
        for field in layout
            .rows
            .iter_mut()
            .chain(&mut layout.columns)
            .chain(&mut layout.pages)
        {
            rebind(&mut field.field)?;
        }
        for measure in &mut layout.values {
            rebind(&mut measure.field)?;
        }
    }
    output::publish(
        doc,
        &latest,
        layout,
        Arc::new(cache),
        Some(previous.output),
        stop,
    )
}

pub fn delete(doc: &Document, base: &Snapshot, anchor: CellAddress) -> Result<Snapshot> {
    let latest = doc.checked_snapshot(base.version())?;
    let old = get(&latest, anchor)?;
    output::delete(doc, &latest, old.output)
}
