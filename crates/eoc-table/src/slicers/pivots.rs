//! Slicers and timelines over pivot tables. The layouts of the pivot tables hold every selection.
use std::collections::{HashMap, HashSet};

use eoc_model::format::{DateSystem, Locale, NumberFormat};
use eoc_model::{
    CalculatedValue, CellAddress, Document, Model, ModelError, ObjectId, PivotField, PivotItem,
    PivotLayout, PivotSource, PivotTable, Slicer, SlicerMarks, SlicerSource, Snapshot, Transaction,
};

use super::{BLANK, Result, SlicerItem, drop_object, narrowed, order};
use crate::pivot;
use crate::timelines::timeline;
use crate::workbook::table;

/// A value of the field, whether it is chosen, and whether a record with it passes the other filters.
pub type PivotChoice = (PivotItem, bool, bool);

/// The pivot tables of a source that EOC can read.
pub(crate) fn reports<'a>(model: &'a Model, source: &PivotSource) -> Vec<&'a PivotTable> {
    source
        .pivots
        .iter()
        .filter_map(|(sheet, name)| {
            let pivots = table(model, *sheet).ok()?.pivots();
            pivots.iter().find(|pivot| pivot.layout.name == *name)
        })
        .filter(|pivot| pivot.cache.available())
        .collect()
}

pub(super) fn field(pivot: &PivotTable, source: &PivotSource) -> Result<u32> {
    let place = pivot.cache.position(&source.field);
    place.ok_or(ModelError::InvalidLocation)
}

/// Every value of the field in the order of its first record. `dated` also leaves out the records
/// that the timelines leave out.
fn choices(model: &Model, source: &PivotSource, dated: bool) -> Result<Vec<PivotChoice>> {
    let reports = reports(model, source);
    let mut found: Vec<PivotChoice> = Vec::new();
    let mut known: HashMap<&PivotItem, usize> = HashMap::new();
    for pivot in reports {
        let own = field(pivot, source)?;
        let others = pivot::Keep::new(&pivot.layout, &pivot.cache, |field| field.field == own);
        let others = others.map_err(failed)?;
        let include: Vec<HashSet<&PivotItem>> = pivot
            .layout
            .placed()
            .filter(|field| field.field == own)
            .filter_map(|field| Some(field.include.as_ref()?.iter().collect()))
            .collect();
        for row in 0..pivot.cache.len() {
            let Some(record) = pivot.cache.record(row) else {
                break;
            };
            let item = &record[own as usize];
            let place = *known.entry(item).or_insert_with(|| {
                let chosen = include.iter().all(|set| set.contains(item));
                found.push((item.clone(), chosen, false));
                found.len() - 1
            });
            let mut dates = pivot
                .layout
                .dates
                .iter()
                .filter(|dates| dated && dates.field != own);
            found[place].2 |= others.passes(record)
                && dates.all(|dates| dates.contains(&record[dates.field as usize]));
        }
    }
    Ok(found)
}

/// Every value of the field in the order of its first record.
pub fn pivot_choices(model: &Model, source: &PivotSource) -> Result<Vec<PivotChoice>> {
    choices(model, source, false)
}

/// Which slicers look again for items without data. Measured in Excel 16.0.20625.
#[derive(Clone, Copy)]
pub(crate) enum Recheck<'a> {
    /// After a refresh and every change of a pivot table but the next two.
    All,
    /// A clicked slicer keeps what it has.
    Others(&'a str),
    /// A timeline changes no slicer.
    Nobody,
    Only(&'a str),
}

/// The items without data, by cache, where a new look at the changed pivot tables finds others.
pub(crate) fn gaps(
    model: &Model,
    changed: &[CellAddress],
    recheck: Recheck<'_>,
) -> Vec<(String, Vec<PivotItem>)> {
    let concerned = |source: &PivotSource| {
        let all = reports(model, source);
        all.iter()
            .any(|pivot| changed.contains(&pivot.layout.anchor))
    };
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for (_, cache, source) in super::objects(model) {
        let Some(SlicerSource::Pivots(source)) = source else {
            continue;
        };
        let wanted = match recheck {
            Recheck::All => concerned(source),
            Recheck::Others(own) => own != cache && concerned(source),
            Recheck::Nobody => false,
            Recheck::Only(own) => own == cache,
        };
        if !wanted || !seen.insert(cache) {
            continue;
        }
        // A slicer keeps what it has when its field is gone.
        let Ok(items) = choices(model, source, true) else {
            continue;
        };
        let empty = items.into_iter().filter(|(.., has_data)| !has_data);
        let empty: Vec<_> = empty.map(|(item, ..)| item).collect();
        if model.slicer_gaps(cache) != Some(&empty[..]) {
            found.push((cache.to_owned(), empty));
        }
    }
    found
}

pub(crate) fn check_gaps(tx: &mut Transaction<'_>, changed: &[CellAddress], recheck: Recheck<'_>) {
    for (cache, empty) in gaps(tx.model(), changed, recheck) {
        tx.set_slicer_gaps(&cache, empty);
    }
}

/// The number format of the source column, in which a slicer shows dates and numbers.
fn code<'a>(model: &'a Model, pivot: &'a PivotTable, own: u32) -> Option<&'a str> {
    if let Some(lost) = &pivot.layout.lost {
        return lost.formats.get(own as usize)?.as_deref();
    }
    let source = pivot.layout.source;
    let sheet = table(model, source.table).ok()?;
    sheet.number_format(source.first_row + 1, source.first_column + own)
}

fn text(item: &PivotItem, format: &NumberFormat, system: DateSystem) -> Result<String> {
    let value = item.value();
    Ok(match value {
        CalculatedValue::Text(text) => text,
        CalculatedValue::Blank => String::new(),
        _ => {
            let shown = format.render(&value, Locale::default(), system);
            shown.map_err(|_| ModelError::InvalidLocation)?.text
        }
    })
}

pub(super) fn items(
    model: &Model,
    source: &PivotSource,
    slicer: &Slicer,
) -> Result<Vec<SlicerItem>> {
    let first = *reports(model, source)
        .first()
        .ok_or(ModelError::InvalidLocation)?;
    let code = code(model, first, field(first, source)?).unwrap_or("General");
    let format = NumberFormat::parse(code).map_err(|_| ModelError::InvalidLocation)?;
    let system = model.calculation_settings().date_system;
    let mut items: Vec<SlicerItem> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    let gaps = model.slicer_gaps(&slicer.cache);
    let gaps = gaps.map(|items| items.iter().collect::<HashSet<_>>());
    for (value, chosen, found) in pivot_choices(model, source)? {
        let has_data = gaps.as_ref().map_or(found, |gaps| !gaps.contains(&value));
        let text = text(&value, &format, system)?;
        let key = text.to_uppercase();
        if let Some(&index) = known.get(&key) {
            let item = &mut items[index];
            item.chosen |= chosen;
            item.has_data |= has_data;
            item.values.push(value);
            continue;
        }
        let (rank, number) = match value.value() {
            CalculatedValue::Number(number) => (0, number),
            CalculatedValue::Text(_) => (1, 0.),
            CalculatedValue::Boolean(value) => (2, f64::from(u8::from(value))),
            CalculatedValue::Error(_) => (3, 0.),
            CalculatedValue::Blank => (4, 0.),
        };
        known.insert(key, items.len());
        items.push(SlicerItem {
            blank: value.is_blank(),
            text: if value.is_blank() { BLANK.into() } else { text },
            chosen,
            has_data,
            rank,
            number,
            date: None,
            values: vec![value],
        });
    }
    // Unlike in a table, the empty item moves to the front when the order is reversed.
    items.sort_by(|a, b| {
        let found = order(a, b, slicer.calendar);
        if slicer.descending {
            found.reverse()
        } else {
            found
        }
    });
    if slicer.marks == SlicerMarks::Last {
        items.sort_by_key(|item| !item.has_data);
    }
    Ok(items)
}

/// Every value of the field in the order in which a slicer shows it, and whether it has data there.
pub fn pivot_order(model: &Model, slicer: &Slicer) -> Result<Vec<(PivotItem, bool)>> {
    let SlicerSource::Pivots(source) = &slicer.source else {
        return Err(ModelError::InvalidLocation);
    };
    let items = items(model, source, slicer)?.into_iter();
    let values = items.flat_map(|item| {
        let all = item.values.into_iter();
        all.map(move |value| (value, item.has_data))
    });
    Ok(values.collect())
}

pub(super) fn failed(error: pivot::Error) -> ModelError {
    match error {
        pivot::Error::Model(error) => error,
        pivot::Error::Conflict(at) => ModelError::InvalidCell(at),
        _ => ModelError::InvalidLocation,
    }
}

/// Changes every pivot table of a source in one step, or none of them.
pub(crate) fn filter(
    doc: &Document,
    source: &Snapshot,
    (fields, recheck): (&PivotSource, Recheck<'_>),
    change: impl Fn(&mut PivotLayout, u32),
) -> Result<Snapshot> {
    let reports = reports(source.model(), fields);
    if reports.len() != fields.pivots.len() {
        return Err(ModelError::InvalidLocation);
    }
    let mut layouts = Vec::with_capacity(reports.len());
    let mut same = true;
    for pivot in reports {
        let own = field(pivot, fields)?;
        let mut layout = pivot.layout.clone();
        // A field on no axis takes part in the filters as soon as an object controls it.
        if layout.placed().all(|field| field.field != own) {
            layout.filters.push(PivotField::new(own));
        }
        change(&mut layout, own);
        same &= layout == pivot.layout;
        layouts.push(layout);
    }
    let changed: Vec<_> = layouts.iter().map(|layout| layout.anchor).collect();
    if same {
        return doc.checked_snapshot(source.version());
    }
    let also = Box::new(move |tx: &mut Transaction<'_>| {
        check_gaps(tx, &changed, recheck);
        Ok(())
    });
    pivot::update_with(doc, source, layouts, Some(also)).map_err(failed)
}

/// The source that an object for this field of a pivot table names, and the layout in which the field
/// takes part in the filters. Groups have labels of their own, which no new object shows yet.
pub(crate) fn controlled(
    model: &Model,
    at: CellAddress,
    field: &str,
) -> Result<(PivotSource, PivotLayout)> {
    let pivots = table(model, at.table)?.pivots();
    let found = pivots.iter().find(|pivot| pivot.layout.anchor == at);
    let pivot = found.filter(|pivot| pivot.cache.available());
    let pivot = pivot.ok_or(ModelError::InvalidCell(at))?;
    let own = pivot.cache.position(field);
    let own = own.ok_or(ModelError::InvalidLocation)?;
    let mut layout = pivot.layout.clone();
    let grouped = |other: &PivotField| other.group.is_some() || other.texts.is_some();
    if layout
        .placed()
        .any(|other| other.field == own && grouped(other))
    {
        return Err(ModelError::InvalidLocation);
    }
    if layout.placed().all(|other| other.field != own) {
        layout.filters.push(PivotField::new(own));
    }
    let source = PivotSource {
        pivots: vec![(at.table, layout.name.clone())],
        field: pivot.cache.fields()[own as usize].clone(),
    };
    Ok((source, layout))
}

/// Whether the column behind a field shows dates, which a timeline needs.
pub(crate) fn dated(model: &Model, source: &PivotSource) -> Result<bool> {
    let reports = reports(model, source);
    let first = *reports.first().ok_or(ModelError::InvalidLocation)?;
    let own = field(first, source)?;
    let letters = crate::edit::format_letters(code(model, first, own).unwrap_or("General"));
    let time = letters.contains(['h', 's']);
    let shown = letters.contains(['y', 'd']) || letters.contains('m') && !time;
    let mut items = (0..first.cache.len()).filter_map(|row| first.cache.record(row));
    Ok(shown
        && items.all(|record| {
            let item = &record[own as usize];
            item.is_blank() || item.as_number().is_some()
        }))
}

/// Changes a pivot table and adds an object that controls it, in one step.
pub(crate) fn join<'a>(
    doc: &Document,
    source: &Snapshot,
    layout: PivotLayout,
    add: impl FnOnce(&mut Transaction<'_>) -> Result<()> + 'a,
) -> Result<Snapshot> {
    pivot::update_with(doc, source, vec![layout], Some(Box::new(add))).map_err(failed)
}

/// The layout of a pivot table without the choice of an object that controlled it.
pub(super) fn freed(pivot: &PivotTable, own: u32, timed: bool) -> PivotLayout {
    let mut layout = pivot.layout.clone();
    if timed {
        layout.dates.retain(|dates| dates.field != own);
    }
    // A selection of a slicer on the same field stays.
    let chosen = |field: &PivotField| timed && field.include.is_some();
    layout
        .filters
        .retain(|field| field.field != own || chosen(field));
    layout
}

/// Removes a slicer or timeline over pivot tables together with the choice that only it controlled.
pub(crate) fn release(
    doc: &Document,
    source: &Snapshot,
    fields: &PivotSource,
    (sheet, index): (ObjectId, usize),
) -> Result<Snapshot> {
    let reports = reports(source.model(), fields);
    if reports.len() != fields.pivots.len() {
        return Err(ModelError::InvalidLocation);
    }
    source.model().check_drawings(sheet)?;
    let timed = timeline(source.model(), sheet, index).is_ok();
    let mut layouts = Vec::new();
    for pivot in reports {
        layouts.push(freed(pivot, field(pivot, fields)?, timed));
    }
    let changed: Vec<_> = layouts.iter().map(|layout| layout.anchor).collect();
    let drop = Box::new(move |tx: &mut Transaction<'_>| {
        drop_object(tx, sheet, index)?;
        let recheck = if timed { Recheck::Nobody } else { Recheck::All };
        check_gaps(tx, &changed, recheck);
        Ok(())
    });
    pivot::update_with(doc, source, layouts, Some(drop)).map_err(failed)
}

pub(super) fn pick(
    doc: &Document,
    source: &Snapshot,
    (fields, cache): (&PivotSource, &str),
    items: &[SlicerItem],
) -> Result<Snapshot> {
    let include = narrowed(items).then(|| {
        let chosen = items.iter().filter(|item| item.chosen);
        chosen
            .flat_map(|item| item.values.iter().cloned())
            .collect::<Vec<_>>()
    });
    filter(
        doc,
        source,
        (fields, Recheck::Others(cache)),
        |layout, own| {
            let axes = [
                &mut layout.rows,
                &mut layout.columns,
                &mut layout.pages,
                &mut layout.filters,
            ];
            for field in axes
                .into_iter()
                .flatten()
                .filter(|field| field.field == own)
            {
                field.include.clone_from(&include);
            }
        },
    )
}

/// The chosen days of a date field, and the first and last day of its records.
pub(crate) fn span(model: &Model, source: &PivotSource) -> Result<(Option<[i32; 2]>, [i32; 2])> {
    let reports = reports(model, source);
    let first = *reports.first().ok_or(ModelError::InvalidLocation)?;
    let own = field(first, source)?;
    let chosen = first.layout.dates.iter().find(|dates| dates.field == own);
    let days = (0..first.cache.len())
        .filter_map(|row| first.cache.record(row)?[own as usize].as_number())
        .map(|number| number.floor() as i32);
    let (low, high) = days.fold((i32::MAX, i32::MIN), |(low, high), day| {
        (low.min(day), high.max(day))
    });
    if low > high {
        return Err(ModelError::InvalidLocation);
    }
    Ok((chosen.map(|dates| [dates.first, dates.last]), [low, high]))
}

/// The chosen days of a date field. None is all time.
pub fn pivot_days(model: &Model, source: &PivotSource) -> Result<Option<[i32; 2]>> {
    Ok(span(model, source)?.0)
}
