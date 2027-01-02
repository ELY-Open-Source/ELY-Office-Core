//! Slicers and timelines over pivot tables. The layouts of the pivot tables hold every selection.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use eoc_model::format::{DateSystem, Locale, NumberFormat};
use eoc_model::{
    CalculatedValue, CellAddress, Document, Model, ModelError, Object, ObjectId, PivotCache,
    PivotField, PivotGroup, PivotItem, PivotLayout, PivotRest, PivotSource, PivotTable,
    SheetGraphic, Slicer, SlicerMarks, SlicerSource, Snapshot, Transaction,
};

use super::links::relink;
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

/// What an object controls in a report: a field of the source, or a group that is a field beside it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Own {
    pub field: u32,
    pub name: Option<String>,
}

impl Own {
    fn of(pivot: &PivotTable, name: &str) -> Result<Self> {
        if let Some(field) = pivot.cache.position(name) {
            return Ok(Self { field, name: None });
        }
        let wanted = name.to_lowercase();
        let groups = pivot
            .layout
            .placed()
            .filter_map(|field| Some((field.field, field.name()?)));
        let mut found = groups.filter(|(_, name)| name.to_lowercase() == wanted);
        let (field, name) = found.next().ok_or(ModelError::InvalidLocation)?;
        let name = Some(name.to_owned());
        Ok(Self { field, name })
    }

    pub fn is(&self, field: &PivotField) -> bool {
        // A group made by hand is never the source field itself, also without a name.
        let apart = field.name().is_none() && matches!(field.group, Some(PivotGroup::Items(_)));
        self.field == field.field && self.name.as_deref() == field.name() && !apart
    }

    /// Lets the field take part in the filters, as soon as an object controls it.
    pub fn take_part(&self, layout: &mut PivotLayout) -> Result<()> {
        if layout.placed().any(|field| self.is(field)) {
            return Ok(());
        }
        // Every report on the same records has the groups already.
        if self.name.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        // Excel takes the headings from the form of all fields, also of those on no axis.
        layout.filters.push(PivotField {
            form: layout
                .rows
                .first()
                .map_or_else(Default::default, |row| row.form),
            ..PivotField::new(self.field)
        });
        Ok(())
    }

    /// The places of the field in a layout.
    pub fn places<'a>(
        &'a self,
        layout: &'a mut PivotLayout,
    ) -> impl Iterator<Item = &'a mut PivotField> {
        let axes = [
            &mut layout.rows,
            &mut layout.columns,
            &mut layout.pages,
            &mut layout.filters,
        ];
        axes.into_iter().flatten().filter(|field| self.is(field))
    }
}

pub(super) fn own(pivot: &PivotTable, source: &PivotSource) -> Result<Own> {
    Own::of(pivot, &source.field)
}

/// The selection of a field that shows exactly these of its keys. A group made by hand names the
/// values behind them.
fn selection(field: &PivotField, cache: &PivotCache, keys: &[PivotItem]) -> Result<Vec<PivotItem>> {
    if !matches!(field.group, Some(PivotGroup::Items(_))) {
        return Ok(keys.to_vec());
    }
    let wanted: HashSet<_> = keys.iter().collect();
    let own = pivot::Keys::new(field, cache).map_err(failed)?;
    let (mut seen, mut values) = (HashSet::new(), Vec::new());
    for value in cache.column(field.field) {
        if seen.insert(value) && wanted.contains(&own.key(value).map_err(failed)?) {
            values.push(value.clone());
        }
    }
    Ok(values)
}

/// Every item of the field in the order of its first record: the values, or the keys of a group.
/// Every label of grouped numbers and dates comes, also without a record. `dated` also leaves out the
/// records that the timelines leave out.
fn choices(model: &Model, source: &PivotSource, dated: bool) -> Result<Vec<PivotChoice>> {
    if let Some(rest) = &source.rest {
        let items = rest.items.iter();
        return Ok(items.map(|(item, on)| (item.clone(), *on, true)).collect());
    }
    let reports = reports(model, source);
    let mut found: Vec<PivotChoice> = Vec::new();
    let mut known: HashMap<PivotItem, usize> = HashMap::new();
    for pivot in reports {
        let own = own(pivot, source)?;
        let others = pivot::Keep::new(&pivot.layout, &pivot.cache, |field| own.is(field));
        let others = others.map_err(failed)?;
        let fields: Vec<_> = pivot.layout.placed().filter(|f| own.is(f)).collect();
        let include: Vec<HashSet<&PivotItem>> = fields
            .iter()
            .filter_map(|field| Some(field.include.as_ref()?.iter().collect()))
            .collect();
        let chosen = |item: &PivotItem| include.iter().all(|set| set.contains(item));
        let group = fields.iter().find(|field| field.group.is_some());
        let keys = group.map(|field| pivot::Keys::new(field, &pivot.cache));
        let keys = keys.transpose().map_err(failed)?;
        let labelled = group.is_some_and(|field| field.labelled());
        if let Some(field) = group.filter(|_| labelled) {
            let all = pivot::Grouping::new(field, pivot.cache.column(own.field));
            for label in all.map_err(failed)?.labels {
                known.entry(label).or_insert_with_key(|label| {
                    found.push((label.clone(), chosen(label), false));
                    found.len() - 1
                });
            }
        }
        let own = own.field;
        let mut places: HashMap<&PivotItem, usize> = HashMap::new();
        for row in 0..pivot.cache.len() {
            let Some(record) = pivot.cache.record(row) else {
                break;
            };
            let item = &record[own as usize];
            let place = match places.get(item) {
                Some(place) => *place,
                None => {
                    let key = match &keys {
                        Some(keys) => keys.key(item).map_err(failed)?,
                        None => item.clone(),
                    };
                    let chosen = chosen(if labelled { &key } else { item });
                    let place = *known.entry(key).or_insert_with_key(|key| {
                        found.push((key.clone(), chosen, false));
                        found.len() - 1
                    });
                    // One chosen value is enough to show its group.
                    found[place].1 |= chosen && keys.is_some();
                    places.insert(item, place);
                    place
                }
            };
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

/// Every item of the field in the order of its first record: the values, or the keys of a group.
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
        // Without a pivot table the last state stays.
        if source.rest.is_some() {
            continue;
        }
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

pub(crate) fn check_gaps(
    tx: &mut Transaction<'_>,
    changed: &[CellAddress],
    recheck: Recheck<'_>,
) -> Result<()> {
    let found = gaps(tx.model(), changed, recheck);
    for (cache, empty) in &found {
        tx.set_slicer_gaps(cache, empty.clone());
    }
    for (cache, source) in unsorted(tx.model(), changed, recheck, &found) {
        relink(tx, &cache, &source)?;
    }
    Ok(())
}

/// Takes the remembered order away from the slicers of a loaded workbook that show their items sorted.
pub fn drop_sorted_orders(model: &mut Model) -> Result<()> {
    for id in model.order().to_vec() {
        let Ok(sheet) = table(model, id) else {
            continue;
        };
        let mut drawings = sheet.drawings().to_vec();
        let mut changed = false;
        for drawing in &mut drawings {
            let SheetGraphic::Slicer(slicer) = &mut drawing.graphic else {
                continue;
            };
            let SlicerSource::Pivots(source) = &slicer.source else {
                continue;
            };
            if source.order.is_some() && resorting(model, slicer, source).is_none() {
                let sorted = PivotSource {
                    order: None,
                    ..source.clone()
                };
                slicer.source = SlicerSource::Pivots(sorted);
                changed = true;
            }
        }
        if changed {
            let mut next = sheet.clone();
            next.set_drawings(drawings)
                .map_err(|_| ModelError::InvalidLocation)?;
            model.replace(id, Object::Table(next))?;
        }
    }
    Ok(())
}

/// The source without its remembered order, when that shows the items in other places.
fn resorting(model: &Model, slicer: &Slicer, source: &PivotSource) -> Option<PivotSource> {
    let sorted = PivotSource {
        order: None,
        ..source.clone()
    };
    let texts = |source: &PivotSource| -> Result<Vec<String>> {
        let items = items(model, source, slicer)?;
        Ok(items.into_iter().map(|item| item.text).collect())
    };
    // A slicer whose field is gone keeps what it has.
    let (old, new) = (texts(source).ok()?, texts(&sorted).ok()?);
    (old != new).then_some(sorted)
}

/// The slicers that still show an older order where the changed pivot tables make Excel sort anew.
/// `found` has those whose items without data have changed.
pub(crate) fn unsorted(
    model: &Model,
    changed: &[CellAddress],
    recheck: Recheck<'_>,
    found: &[(String, Vec<PivotItem>)],
) -> Vec<(String, PivotSource)> {
    let mut stale: Vec<(String, PivotSource)> = Vec::new();
    for (_, cache, source) in super::objects(model) {
        let Some(SlicerSource::Pivots(source)) = source else {
            continue;
        };
        let concerned = match recheck {
            Recheck::All => {
                let all = reports(model, source);
                let mut anchors = all.iter().map(|pivot| pivot.layout.anchor);
                anchors.any(|anchor| changed.contains(&anchor))
            }
            Recheck::Only(own) => own == cache,
            Recheck::Others(_) => found.iter().any(|(name, _)| name == cache),
            Recheck::Nobody => false,
        };
        if !concerned || source.order.is_none() || stale.iter().any(|(name, _)| name == cache) {
            continue;
        }
        let Some(slicer) = super::links::slicer_on(model, cache) else {
            continue;
        };
        if let Some(sorted) = resorting(model, slicer, source) {
            stale.push((cache.to_owned(), sorted));
        }
    }
    stale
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
    let reports = reports(model, source);
    let first = match &source.rest {
        Some(_) => None,
        None => {
            let first = *reports.first().ok_or(ModelError::InvalidLocation)?;
            Some((first, own(first, source)?))
        }
    };
    // A renamed item has its caption here too, from the first report that gives it one. Without a
    // report it is called as in the source again, see bench/office/excel_alone_captions.ps1.
    let mut renaming = Vec::new();
    for pivot in reports.iter().filter(|_| source.rest.is_none()) {
        let own = own(pivot, source)?;
        renaming.extend(pivot.layout.placed().filter(|field| own.is(field)));
    }
    let caption = |value: &PivotItem| {
        let mut all = renaming.iter();
        all.find_map(|field| field.caption(value))
            .map(str::to_owned)
    };
    let code = match (&source.rest, &first) {
        (Some(rest), _) => rest.format.as_str(),
        (None, Some((pivot, own))) => code(model, pivot, own.field).unwrap_or("General"),
        (None, None) => return Err(ModelError::InvalidLocation),
    };
    let format = NumberFormat::parse(code).map_err(|_| ModelError::InvalidLocation)?;
    let system = model.calculation_settings().date_system;
    let mut items: Vec<SlicerItem> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    let gaps = model.slicer_gaps(&slicer.cache);
    let gaps = gaps.map(|items| items.iter().collect::<HashSet<_>>());
    for (value, chosen, found) in pivot_choices(model, source)? {
        let has_data = gaps.as_ref().map_or(found, |gaps| !gaps.contains(&value));
        let caption = caption(&value);
        let renamed = caption.is_some();
        let text = match caption {
            Some(caption) => caption,
            None => text(&value, &format, system)?,
        };
        let key = eoc_model::folded(&text);
        if let Some(&index) = known.get(&key) {
            let item = &mut items[index];
            item.chosen |= chosen;
            item.has_data |= has_data;
            item.values.push(value);
            continue;
        }
        let (rank, number) = match value.value() {
            _ if renamed => (1, 0.),
            CalculatedValue::Number(number) => (0, number),
            CalculatedValue::Text(_) => (1, 0.),
            CalculatedValue::Boolean(value) => (2, f64::from(u8::from(value))),
            CalculatedValue::Error(_) => (3, 0.),
            CalculatedValue::Blank => (4, 0.),
        };
        known.insert(key, items.len());
        items.push(SlicerItem {
            blank: value.is_blank(),
            text: if value.is_blank() && !renamed {
                BLANK.into()
            } else {
                text
            },
            chosen,
            has_data,
            rank,
            number,
            date: None,
            values: vec![value],
        });
    }
    // Without a report the items keep the order that they had last.
    if source.rest.is_none() {
        arrange(&mut items, slicer);
        if let Some(order) = &source.order {
            let places: HashMap<_, usize> = order.iter().zip(0..).collect();
            let place = |item: &SlicerItem| {
                let all = item.values.iter().filter_map(|value| places.get(value));
                all.min().copied().unwrap_or(usize::MAX)
            };
            items.sort_by_key(place);
        }
    }
    Ok(items)
}

fn arrange(items: &mut [SlicerItem], slicer: &Slicer) {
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
}

/// The source of a slicer without a report whose order has changed. None for other slicers.
pub(super) fn resorted(model: &Model, slicer: &Slicer) -> Result<Option<PivotSource>> {
    let SlicerSource::Pivots(source) = &slicer.source else {
        return Ok(None);
    };
    let Some(rest) = &source.rest else {
        return Ok(None);
    };
    let mut items = items(model, source, slicer)?;
    arrange(&mut items, slicer);
    let chosen: HashMap<_, _> = rest.items.iter().map(|(item, on)| (item, *on)).collect();
    let values = items.iter().flat_map(|item| &item.values);
    let values = values.filter_map(|item| Some((item.clone(), *chosen.get(item)?)));
    let next = PivotRest {
        items: values.collect(),
        ..PivotRest::clone(rest)
    };
    Ok(Some(PivotSource {
        rest: Some(Arc::new(next)),
        ..source.clone()
    }))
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
    change: impl Fn(&mut PivotLayout, &Own, &PivotCache) -> Result<()>,
) -> Result<Snapshot> {
    let reports = reports(source.model(), fields);
    if reports.len() != fields.pivots.len() {
        return Err(ModelError::InvalidLocation);
    }
    let mut layouts = Vec::with_capacity(reports.len());
    let mut same = true;
    for pivot in reports {
        let own = own(pivot, fields)?;
        let mut layout = pivot.layout.clone();
        own.take_part(&mut layout)?;
        change(&mut layout, &own, &pivot.cache)?;
        same &= layout == pivot.layout;
        layouts.push(layout);
    }
    let changed: Vec<_> = layouts.iter().map(|layout| layout.anchor).collect();
    if same {
        return doc.checked_snapshot(source.version());
    }
    let also = Box::new(move |tx: &mut Transaction<'_>| check_gaps(tx, &changed, recheck));
    pivot::update_with(doc, source, layouts, Some(also)).map_err(failed)
}

/// The source that an object for this field or group of a pivot table names, and the layout in which
/// it takes part in the filters. A timeline needs the dates themselves.
pub(crate) fn controlled(
    model: &Model,
    (at, name): (CellAddress, &str),
    timed: bool,
) -> Result<(PivotSource, PivotLayout)> {
    let pivots = table(model, at.table)?.pivots();
    let found = pivots.iter().find(|pivot| pivot.layout.anchor == at);
    let pivot = found.filter(|pivot| pivot.cache.available());
    let pivot = pivot.ok_or(ModelError::InvalidCell(at))?;
    let own = Own::of(pivot, name)?;
    let mut layout = pivot.layout.clone();
    let grouped = |field: &PivotField| own.is(field) && field.group.is_some();
    if timed && layout.placed().any(grouped) {
        return Err(ModelError::InvalidLocation);
    }
    own.take_part(&mut layout)?;
    let field = pivot.cache.fields()[own.field as usize].clone();
    let source = PivotSource {
        pivots: vec![(at.table, layout.name.clone())],
        field: own.name.unwrap_or(field),
        rest: None,
        order: None,
    };
    Ok((source, layout))
}

/// Whether the column behind a field shows dates, which a timeline needs.
pub(crate) fn dated(model: &Model, source: &PivotSource) -> Result<bool> {
    let reports = reports(model, source);
    let first = *reports.first().ok_or(ModelError::InvalidLocation)?;
    let own = own(first, source)?.field;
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
pub(super) fn freed(pivot: &PivotTable, own: &Own, timed: bool) -> PivotLayout {
    let mut layout = pivot.layout.clone();
    if timed {
        layout.dates.retain(|dates| dates.field != own.field);
    }
    // A selection of a slicer on the same field stays, and the report goes on knowing its groups.
    let chosen = |field: &PivotField| timed && field.include.is_some();
    layout
        .filters
        .retain(|field| !own.is(field) || field.group.is_some() || chosen(field));
    for field in layout.filters.iter_mut().filter(|field| own.is(field)) {
        if !chosen(field) {
            field.include = None;
        }
    }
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
        layouts.push(freed(pivot, &own(pivot, fields)?, timed));
    }
    let changed: Vec<_> = layouts.iter().map(|layout| layout.anchor).collect();
    let drop = Box::new(move |tx: &mut Transaction<'_>| {
        drop_object(tx, sheet, index)?;
        let recheck = if timed { Recheck::Nobody } else { Recheck::All };
        check_gaps(tx, &changed, recheck)
    });
    pivot::update_with(doc, source, layouts, Some(drop)).map_err(failed)
}

pub(super) fn pick(
    doc: &Document,
    source: &Snapshot,
    (fields, cache): (&PivotSource, &str),
    items: &[SlicerItem],
) -> Result<Snapshot> {
    if let Some(rest) = &fields.rest {
        let chosen: HashSet<_> = items
            .iter()
            .filter(|item| item.chosen)
            .flat_map(|item| &item.values)
            .collect();
        let mut next = PivotRest::clone(rest);
        for (item, on) in &mut next.items {
            *on = chosen.contains(item);
        }
        return settle(doc, source, (fields, cache), next);
    }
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
        |layout, own, records| {
            for field in own.places(layout) {
                let keys = include.as_ref();
                let chosen = keys.map(|keys| selection(field, records, keys));
                field.include = chosen.transpose()?;
            }
            Ok(())
        },
    )
}

/// Gives an object without a pivot table another choice.
pub(crate) fn settle(
    doc: &Document,
    source: &Snapshot,
    (fields, cache): (&PivotSource, &str),
    rest: PivotRest,
) -> Result<Snapshot> {
    if fields.rest.as_deref() == Some(&rest) {
        return doc.checked_snapshot(source.version());
    }
    let next = PivotSource {
        rest: Some(Arc::new(rest)),
        ..fields.clone()
    };
    doc.edit(source.version(), |tx| relink(tx, cache, &next))
}

/// What an object keeps when its last pivot table goes. A slicer also keeps the order of its items.
pub(super) fn rest(
    model: &Model,
    source: &PivotSource,
    slicer: Option<&Slicer>,
) -> Result<PivotRest> {
    let reports = reports(model, source);
    let first = *reports.first().ok_or(ModelError::InvalidLocation)?;
    let own = own(first, source)?;
    let mut items = pivot_choices(model, source)?;
    if let Some(slicer) = slicer {
        let order = pivot_order(model, slicer)?.into_iter().zip(0..);
        let places: HashMap<_, usize> = order.map(|((item, _), place)| (item, place)).collect();
        items.sort_by_key(|(item, ..)| places.get(item).copied());
    }
    let items = items.into_iter();
    let span = span(model, source).ok();
    Ok(PivotRest {
        items: items.map(|(item, chosen, _)| (item, chosen)).collect(),
        days: span.and_then(|(days, _)| days),
        bounds: span.map(|(_, bounds)| bounds),
        format: code(model, first, own.field)
            .unwrap_or("General")
            .to_owned(),
        report: Some(Arc::new(first.clone())),
    })
}

/// The chosen days of a date field, and the first and last day of its records.
pub(crate) fn span(model: &Model, source: &PivotSource) -> Result<(Option<[i32; 2]>, [i32; 2])> {
    if let Some(rest) = &source.rest {
        let bounds = rest.bounds.ok_or(ModelError::InvalidLocation)?;
        return Ok((rest.days, bounds));
    }
    let reports = reports(model, source);
    let first = *reports.first().ok_or(ModelError::InvalidLocation)?;
    let own = own(first, source)?.field;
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
