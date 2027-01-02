//! Which pivot tables a slicer or timeline controls. bench/office/excel_connections.ps1 asked Excel
//! 16.0.20625 for all rules.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    CellAddress, Document, Model, ModelError, Object, ObjectId, PivotField, PivotItem, PivotLayout,
    PivotSource, PivotTable, SheetGraphic, SlicerSource, Snapshot, Table, Transaction,
};

use super::Result;
use super::pivots::{Recheck, check_gaps, failed, field, freed, reports};
use crate::pivot;
use crate::workbook::table;

/// A pivot table on the same records as an object, and whether the object controls it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Connection {
    /// The anchor of the pivot table.
    pub pivot: CellAddress,
    pub name: String,
    pub connected: bool,
}

fn sheets(model: &Model) -> impl Iterator<Item = (ObjectId, &Table)> {
    let all = model.order().iter();
    all.filter(|id| model.sheet(**id).is_some())
        .filter_map(|id| Some((*id, table(model, *id).ok()?)))
}

/// The cache of a slicer or timeline over pivot tables, its source, and whether it is a timeline.
fn object(graphic: &SheetGraphic) -> Option<(&str, &PivotSource, bool)> {
    match graphic {
        SheetGraphic::Slicer(slicer) => match &slicer.source {
            SlicerSource::Pivots(source) => Some((&slicer.cache, source, false)),
            SlicerSource::Table { .. } => None,
        },
        SheetGraphic::Timeline(timeline) => Some((&timeline.cache, &timeline.source, true)),
        _ => None,
    }
}

fn found(model: &Model, sheet: ObjectId, index: usize) -> Result<(&str, &PivotSource, bool)> {
    let drawing = table(model, sheet)?.drawings().get(index);
    let found = drawing.and_then(|drawing| object(&drawing.graphic));
    found.ok_or(ModelError::InvalidLocation)
}

fn objects(model: &Model) -> impl Iterator<Item = (&str, &PivotSource, bool)> {
    let drawings = sheets(model).flat_map(|(_, sheet)| sheet.drawings());
    drawings.filter_map(|drawing| object(&drawing.graphic))
}

/// The object of the same kind that controls this field of a pivot table already.
pub(crate) fn controls<'m>(
    model: &'m Model,
    wanted: &PivotSource,
    timed: bool,
) -> Option<(&'m str, &'m PivotSource)> {
    objects(model)
        .filter(|(_, source, kind)| *kind == timed && source.field == wanted.field)
        .find(|(_, source, _)| {
            wanted
                .pivots
                .iter()
                .any(|pivot| source.pivots.contains(pivot))
        })
        .map(|(cache, source, _)| (cache, source))
}

/// The pivot tables that a slicer or timeline can control: all on the records of those it has.
pub fn connections(model: &Model, sheet: ObjectId, index: usize) -> Result<Vec<Connection>> {
    let (_, source, _) = found(model, sheet, index)?;
    let first = *reports(model, source)
        .first()
        .ok_or(ModelError::InvalidLocation)?;
    let all = sheets(model).flat_map(|(id, sheet)| sheet.pivots().iter().map(move |p| (id, p)));
    let all = all.filter(|(_, pivot)| Arc::ptr_eq(&pivot.cache, &first.cache));
    let all = all.map(|(id, pivot)| Connection {
        pivot: pivot.layout.anchor,
        name: pivot.layout.name.clone(),
        connected: source.pivots.contains(&(id, pivot.layout.name.clone())),
    });
    Ok(all.collect())
}

fn at(model: &Model, anchor: CellAddress) -> Result<&PivotTable> {
    let pivots = table(model, anchor.table)?.pivots();
    let found = pivots.iter().find(|pivot| pivot.layout.anchor == anchor);
    found.ok_or(ModelError::InvalidCell(anchor))
}

/// The chosen values of a field. A group on the same field names its labels and not the values.
fn included(layout: &PivotLayout, own: u32) -> Option<&Vec<PivotItem>> {
    let mut fields = layout
        .placed()
        .filter(|field| field.field == own && !grouped(field));
    fields.find_map(|field| field.include.as_ref())
}

fn grouped(field: &PivotField) -> bool {
    field.group.is_some() || field.texts.is_some()
}

fn include(layout: &mut PivotLayout, own: u32, items: Option<&Vec<PivotItem>>) -> Result<()> {
    if layout.placed().all(|field| field.field != own) {
        layout.filters.push(PivotField::new(own));
    }
    let axes = [
        &mut layout.rows,
        &mut layout.columns,
        &mut layout.pages,
        &mut layout.filters,
    ];
    let fields = axes.into_iter().flatten();
    for field in fields.filter(|field| field.field == own) {
        if grouped(field) {
            return Err(ModelError::InvalidLocation);
        }
        field.include = items.cloned();
    }
    Ok(())
}

/// Lets a slicer or timeline control exactly these pivot tables, as the list of its report connections
/// does. New ones take its choice over, even in place of their own, and released ones lose it. All
/// have to use the same records. Everything is one step, which fails as a whole.
pub fn connect(
    doc: &Document,
    source: &Snapshot,
    (sheet, index): (ObjectId, usize),
    pivots: &[CellAddress],
) -> Result<Snapshot> {
    let model = source.model();
    let (cache, fields, timed) = found(model, sheet, index)?;
    let old = reports(model, fields);
    if old.len() != fields.pivots.len() || pivots.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    let first = *old.first().ok_or(ModelError::InvalidLocation)?;
    let own = field(first, fields)?;
    let wanted: BTreeSet<_> = pivots.iter().copied().collect();
    let known: BTreeSet<_> = old.iter().map(|pivot| pivot.layout.anchor).collect();
    let mut next = fields.clone();
    let mut layouts = Vec::new();
    let mut released = Vec::new();
    next.pivots = Vec::new();
    for pivot in &old {
        if wanted.contains(&pivot.layout.anchor) {
            let name = pivot.layout.name.clone();
            next.pivots.push((pivot.layout.anchor.table, name));
        } else {
            released.push(pivot.layout.anchor);
            layouts.push(freed(pivot, own, timed));
        }
    }
    let chosen = included(&first.layout, own);
    let days = first.layout.dates.iter().find(|dates| dates.field == own);
    let mut joined = Vec::new();
    for anchor in wanted.difference(&known) {
        let pivot = at(model, *anchor)?;
        let place = PivotSource {
            pivots: vec![(anchor.table, pivot.layout.name.clone())],
            field: fields.field.clone(),
        };
        if !Arc::ptr_eq(&pivot.cache, &first.cache) || controls(model, &place, timed).is_some() {
            return Err(ModelError::InvalidLocation);
        }
        let mut layout = pivot.layout.clone();
        if timed {
            // A timeline needs its field among the filters, as a slicer does.
            if layout.placed().all(|field| field.field != own) {
                layout.filters.push(PivotField::new(own));
            }
            layout.dates.retain(|dates| dates.field != own);
            layout.dates.extend(days.cloned());
        } else {
            include(&mut layout, own, chosen)?;
        }
        next.pivots.extend(place.pivots);
        joined.push(*anchor);
        layouts.push(layout);
    }
    if layouts.is_empty() {
        return doc.checked_snapshot(source.version());
    }
    let cache = cache.to_owned();
    let also = Box::new(move |tx: &mut Transaction<'_>| {
        relink(tx, &cache, &next)?;
        // A new connection of a timeline leaves the slicers as they are.
        if !timed {
            check_gaps(tx, &joined, Recheck::All);
            check_gaps(tx, &[], Recheck::Only(&cache));
        }
        check_gaps(tx, &released, Recheck::All);
        Ok(())
    });
    pivot::update_with(doc, source, layouts, Some(also)).map_err(failed)
}

/// Slicers and timelines find their pivot tables by name, so they follow a new one.
pub(crate) fn rename_reports(
    tx: &mut Transaction<'_>,
    names: &[(ObjectId, String, String)],
) -> Result<()> {
    let model = tx.model();
    let mut next = BTreeMap::new();
    for (cache, source, _) in objects(model) {
        let mut renamed = source.clone();
        for (sheet, name) in &mut renamed.pivots {
            let found = names.iter().find(|(id, old, _)| id == sheet && old == name);
            if let Some((.., new)) = found {
                name.clone_from(new);
            }
        }
        if renamed != *source {
            next.insert(cache.to_owned(), renamed);
        }
    }
    for (cache, source) in next {
        relink(tx, &cache, &source)?;
    }
    Ok(())
}

/// Gives every object of a cache another source.
fn relink(tx: &mut Transaction<'_>, cache: &str, source: &PivotSource) -> Result<()> {
    let ids: Vec<_> = sheets(tx.model()).map(|(id, _)| id).collect();
    for id in ids {
        let old = table(tx.model(), id)?;
        let mut drawings = old.drawings().to_vec();
        for drawing in &mut drawings {
            match &mut drawing.graphic {
                SheetGraphic::Slicer(slicer) if slicer.cache == cache => {
                    slicer.source = SlicerSource::Pivots(source.clone());
                }
                SheetGraphic::Timeline(timeline) if timeline.cache == cache => {
                    timeline.source = source.clone();
                }
                _ => {}
            }
        }
        if drawings == old.drawings() {
            continue;
        }
        let mut next = old.clone();
        next.set_drawings(drawings)
            .map_err(|_| ModelError::InvalidLocation)?;
        tx.replace(id, Object::Table(next))?;
    }
    Ok(())
}

/// Whether an object that controls this pivot table also controls another one.
pub(crate) fn controls_others(model: &Model, pivot: &PivotTable) -> bool {
    let name = (pivot.layout.anchor.table, pivot.layout.name.clone());
    objects(model).any(|(_, source, _)| source.pivots.len() > 1 && source.pivots.contains(&name))
}

/// Adds the pivot tables that are connected to changed ones. A choice in one of them counts for all.
pub(crate) fn spread(model: &Model, mut layouts: Vec<PivotLayout>) -> Result<Vec<PivotLayout>> {
    let mut changes = Vec::new();
    for layout in &layouts {
        let Ok(before) = at(model, layout.anchor) else {
            continue;
        };
        let name = (layout.anchor.table, before.layout.name.clone());
        for (_, source, timed) in objects(model) {
            if source.pivots.len() < 2 || !source.pivots.contains(&name) {
                continue;
            }
            // Excel refuses another source until the other connections are released.
            if layout.source != before.layout.source {
                return Err(ModelError::InvalidCell(layout.anchor));
            }
            let Some(own) = before.cache.position(&source.field) else {
                continue;
            };
            let dates = |layout: &PivotLayout| {
                let mut all = layout.dates.iter();
                all.find(|dates| dates.field == own).cloned()
            };
            let (items, days) = (included(layout, own).cloned(), dates(layout));
            let same = if timed {
                days == dates(&before.layout)
            } else {
                items.as_ref() == included(&before.layout, own)
            };
            // A field that leaves the axes takes its choice along.
            let values = |field: &PivotField| field.field == own && !grouped(field);
            let gone = !timed && !layout.placed().any(values);
            if !same && !gone {
                changes.push((source, timed, own, items, days, &before.cache));
            }
        }
    }
    let given: BTreeSet<_> = layouts.iter().map(|layout| layout.anchor).collect();
    let labelled = |pivot: &PivotTable, own: u32| {
        let mut fields = pivot.layout.placed().filter(|field| field.field == own);
        !fields.all(|field| !grouped(field))
    };
    for (source, timed, own, items, days, cache) in changes {
        for pivot in reports(model, source) {
            // The items of a group are its labels, and a given layout stays as it was given.
            let shares = Arc::ptr_eq(&pivot.cache, cache);
            if given.contains(&pivot.layout.anchor) || !shares || !timed && labelled(pivot, own) {
                continue;
            }
            let place = layouts
                .iter()
                .position(|layout| layout.anchor == pivot.layout.anchor);
            let place = place.unwrap_or_else(|| {
                layouts.push(pivot.layout.clone());
                layouts.len() - 1
            });
            let layout = &mut layouts[place];
            if timed {
                layout.dates.retain(|dates| dates.field != own);
                layout.dates.extend(days);
            } else {
                include(layout, own, items.as_ref())?;
            }
        }
    }
    Ok(layouts)
}
