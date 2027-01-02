//! Which pivot tables a slicer or timeline controls. bench/office/excel_connections.ps1 asked Excel
//! 16.0.20625 for all rules.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{
    CellAddress, Document, Model, ModelError, Object, ObjectId, PivotField, PivotItem, PivotLayout,
    PivotSource, PivotTable, SheetDrawing, SheetGraphic, Slicer, SlicerSource, Snapshot, Table,
    Transaction,
};

use super::pivots::{Own, Recheck, check_gaps, failed, freed, own, pivot_order, reports, rest};
use super::{Result, drop_object};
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
    // Excel connects an object that has lost its pivot tables to no other one.
    if source.rest.is_some() {
        return Ok(Vec::new());
    }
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

/// The chosen values of a field, or labels of a group. All reports on the same records share the groups.
fn included<'a>(layout: &'a PivotLayout, own: &Own) -> Option<&'a Vec<PivotItem>> {
    let mut fields = layout.placed().filter(|field| own.is(field));
    fields.find_map(|field| field.include.as_ref())
}

fn include(layout: &mut PivotLayout, own: &Own, items: Option<&Vec<PivotItem>>) -> Result<()> {
    own.take_part(layout)?;
    for field in own.places(layout) {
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
    let own = own(first, fields)?;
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
            layouts.push(freed(pivot, &own, timed));
        }
    }
    let chosen = included(&first.layout, &own);
    let mut days = first.layout.dates.iter();
    let days = days.find(|dates| dates.field == own.field);
    let mut joined = Vec::new();
    for anchor in wanted.difference(&known) {
        let pivot = at(model, *anchor)?;
        let place = PivotSource {
            pivots: vec![(anchor.table, pivot.layout.name.clone())],
            field: fields.field.clone(),
            rest: None,
            order: None,
        };
        if !Arc::ptr_eq(&pivot.cache, &first.cache) || controls(model, &place, timed).is_some() {
            return Err(ModelError::InvalidLocation);
        }
        let mut layout = pivot.layout.clone();
        if timed {
            // A timeline needs its field among the filters, as a slicer does.
            own.take_part(&mut layout)?;
            layout.dates.retain(|dates| dates.field != own.field);
            layout.dates.extend(days.cloned());
        } else {
            include(&mut layout, &own, chosen)?;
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
            check_gaps(tx, &joined, Recheck::All)?;
            check_gaps(tx, &[], Recheck::Only(&cache))?;
        }
        check_gaps(tx, &released, Recheck::All)?;
        Ok(())
    });
    pivot::update_with(doc, source, layouts, Some(also)).map_err(failed)
}

/// The first slicer of a cache.
pub(super) fn slicer_on<'m>(model: &'m Model, cache: &str) -> Option<&'m Slicer> {
    let drawings = sheets(model).flat_map(|(_, sheet)| sheet.drawings());
    let mut slicers = drawings.filter_map(|drawing| match &drawing.graphic {
        SheetGraphic::Slicer(slicer) => Some(&**slicer),
        _ => None,
    });
    slicers.find(|slicer| slicer.cache == cache)
}

/// Releases the pivot tables of a worksheet that is about to be deleted. Objects elsewhere that have no
/// other one keep their choice and go on without.
pub(crate) fn leave(tx: &mut Transaction<'_>, gone: ObjectId) -> Result<()> {
    let model = tx.model();
    let mut next = BTreeMap::new();
    let name = &model.sheet(gone).ok_or(ModelError::InvalidLocation)?.name;
    for (cache, source, _) in objects(model) {
        let mut left = source.clone();
        left.pivots.retain(|(sheet, _)| *sheet != gone);
        if left.pivots.is_empty() && !source.pivots.is_empty() {
            left.rest = Some(Arc::new(rest(model, source, slicer_on(model, cache))?));
        } else if left.pivots.len() < source.pivots.len()
            && let Some(slicer) = slicer_on(model, cache)
        {
            // The names can come from another report now, but the places stay until a refresh.
            let order = pivot_order(model, slicer)?.into_iter();
            left.order = Some(Arc::new(order.map(|(item, _)| item).collect()));
        }
        // The records stay, as in a report whose source goes.
        if let Some(rest) = &mut left.rest
            && let Some(report) = &rest.report
            && report.layout.lost.is_none()
            && report.layout.source.table == gone
        {
            let mut report = PivotTable::clone(report);
            pivot::part(&mut report.layout, table(model, gone)?, name);
            Arc::make_mut(rest).report = Some(Arc::new(report));
        }
        if left != *source {
            next.insert(cache.to_owned(), left);
        }
    }
    for (cache, source) in next {
        relink(tx, &cache, &source)?;
    }
    Ok(())
}

/// Whether the choice of this object can outlive the pivot tables of a worksheet.
pub(crate) fn outlives(model: &Model, drawing: &SheetDrawing, gone: ObjectId) -> bool {
    object(&drawing.graphic).is_some_and(|(_, source, _)| {
        source.pivots.iter().any(|(sheet, _)| *sheet != gone) || rest(model, source, None).is_ok()
    })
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
pub(super) fn relink(tx: &mut Transaction<'_>, cache: &str, source: &PivotSource) -> Result<()> {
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

/// Removes the slicers on groups of these pivot tables that are dissolved, as Excel does.
pub(crate) fn ungrouped(
    tx: &mut Transaction<'_>,
    pivots: &[(ObjectId, String)],
    groups: &[String],
) -> Result<()> {
    let lost = |drawing: &SheetDrawing| {
        let found = object(&drawing.graphic);
        found.is_some_and(|(_, source, timed)| {
            !timed
                && groups.contains(&source.field.to_lowercase())
                && source.pivots.iter().any(|pivot| pivots.contains(pivot))
        })
    };
    let next = |model: &Model| {
        let mut all = sheets(model);
        all.find_map(|(id, sheet)| Some((id, sheet.drawings().iter().position(lost)?)))
    };
    while let Some((sheet, index)) = next(tx.model()) {
        drop_object(tx, sheet, index)?;
    }
    Ok(())
}

/// A field that leaves the axes goes on taking part in the filters while an object controls it.
fn stay(model: &Model, layout: &mut PivotLayout) {
    let Ok(before) = at(model, layout.anchor) else {
        return;
    };
    let name = (layout.anchor.table, before.layout.name.clone());
    for (_, source, _) in objects(model).filter(|(_, source, _)| source.pivots.contains(&name)) {
        let Ok(own) = own(before, source) else {
            continue;
        };
        let old = &before.layout;
        let axes = old.rows.iter().chain(&old.columns).chain(&old.pages);
        let left = axes.into_iter().find(|field| own.is(field));
        let Some(left) = left.filter(|_| !layout.placed().any(|field| own.is(field))) else {
            continue;
        };
        layout.filters.push(PivotField {
            group: left.group.clone(),
            texts: left.texts.clone(),
            include: left.include.clone(),
            captions: left.captions.clone(),
            ..PivotField::new(left.field)
        });
    }
}

/// Whether an object that controls this pivot table also controls another one.
pub(crate) fn controls_others(model: &Model, pivot: &PivotTable) -> bool {
    let name = (pivot.layout.anchor.table, pivot.layout.name.clone());
    objects(model).any(|(_, source, _)| source.pivots.len() > 1 && source.pivots.contains(&name))
}

/// Adds the pivot tables that are connected to changed ones. A choice in one of them counts for all.
pub(crate) fn spread(model: &Model, mut layouts: Vec<PivotLayout>) -> Result<Vec<PivotLayout>> {
    for layout in &mut layouts {
        stay(model, layout);
    }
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
            let Ok(own) = own(before, source) else {
                continue;
            };
            let dates = |layout: &PivotLayout| {
                let mut all = layout.dates.iter();
                all.find(|dates| dates.field == own.field).cloned()
            };
            let (items, days) = (included(layout, &own).cloned(), dates(layout));
            let same = if timed {
                days == dates(&before.layout)
            } else {
                items.as_ref() == included(&before.layout, &own)
            };
            // Without its field a report has no choice that counts for the others.
            let gone = !timed && !layout.placed().any(|field| own.is(field));
            if !same && !gone {
                changes.push((source, timed, own, items, days, &before.cache));
            }
        }
    }
    let given: BTreeSet<_> = layouts.iter().map(|layout| layout.anchor).collect();
    for (source, timed, own, items, days, cache) in changes {
        for pivot in reports(model, source) {
            // A given layout stays as it was given.
            let shares = Arc::ptr_eq(&pivot.cache, cache);
            if given.contains(&pivot.layout.anchor) || !shares {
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
                layout.dates.retain(|dates| dates.field != own.field);
                layout.dates.extend(days);
            } else {
                include(layout, &own, items.as_ref())?;
            }
        }
    }
    Ok(layouts)
}
