//! Slicers of tables and pivot tables. Every rule here was read from Excel 16.0.20625: what an item is,
//! the order of the items, and what a click leaves of the filter.
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use eoc_model::{
    AutoFilter, CalculatedValue, CellAddress, CellPoint, CellValue, DateSpan, DefinedName,
    Document, DrawingAnchor, DrawingFollow, FilterColumn, FilterCondition, Model, ModelError,
    Object, ObjectId, PivotItem, PivotSource, PivotTable, SheetDrawing, SheetGraphic, Slicer,
    SlicerMarks, SlicerSource, Snapshot, StructuredTable, Table, Transaction, collation,
};

use crate::grid::shown_value;
use crate::organize::{Matcher, excluded_rows, moment, publish_filters};
use crate::workbook::table;

mod links;
mod look;
mod pivots;
pub use links::{Connection, connect, connections};
pub(crate) use links::{
    controls, controls_others, leave, outlives, rename_reports, spread, ungrouped,
};
pub use look::{SlicerButton, draws_style};
pub(crate) use look::{button_at, item_at, look};
pub use pivots::{PivotChoice, drop_sorted_orders, pivot_choices, pivot_days, pivot_order};
pub(crate) use pivots::{
    Recheck, check_gaps, controlled, dated, filter, gaps, join, release, settle, span, unsorted,
};

type Result<T> = std::result::Result<T, ModelError>;

/// The text that Excel for en-US shows for empty cells.
pub const BLANK: &str = "(blank)";

/// Days and months, which Excel sorts like a calendar.
const CALENDAR: [&str; 4] = [
    "SUN MON TUE WED THU FRI SAT",
    "SUNDAY MONDAY TUESDAY WEDNESDAY THURSDAY FRIDAY SATURDAY",
    "JAN FEB MAR APR MAY JUN JUL AUG SEP OCT NOV DEC",
    "JANUARY FEBRUARY MARCH APRIL MAY JUNE JULY AUGUST SEPTEMBER OCTOBER NOVEMBER DECEMBER",
];

#[derive(Clone, Debug, PartialEq)]
pub struct SlicerItem {
    /// The displayed text of its cells. Cells that show the same text share one item.
    pub text: String,
    pub blank: bool,
    pub chosen: bool,
    /// Some row with it passes the filters of the other columns.
    pub has_data: bool,
    rank: u8,
    number: f64,
    /// The moment that a cell with a date format holds.
    date: Option<[u16; 6]>,
    /// The values of a pivot field that show this text.
    values: Vec<PivotItem>,
}

/// What a click changes. Places count in the items that `items` returns for the same snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pick {
    /// A plain click chooses this item and no other one.
    Only(usize),
    /// With Ctrl held or in the mode for several items.
    Toggle(usize),
    /// From one item to another one, as with Shift held.
    Through(usize, usize),
    /// Removes the filter of the column.
    Clear,
}

pub(crate) fn slicer(model: &Model, sheet: ObjectId, index: usize) -> Result<&Slicer> {
    let drawing = table(model, sheet)?.drawings().get(index);
    match drawing.map(|drawing| &drawing.graphic) {
        Some(SheetGraphic::Slicer(slicer)) => Ok(slicer),
        _ => Err(ModelError::InvalidLocation),
    }
}

/// The table of a slicer with its worksheet, and the place of the column in it.
pub(crate) fn column<'a>(
    model: &'a Model,
    source: &SlicerSource,
) -> Option<(ObjectId, &'a StructuredTable, u32)> {
    let SlicerSource::Table { table, column } = *source else {
        return None;
    };
    model.order().iter().find_map(|&id| {
        model.sheet(id)?;
        let Ok(Object::Table(sheet)) = model.object(id) else {
            return None;
        };
        let found = sheet.structured_tables().iter().find(|t| t.id == table)?;
        let place = found.columns.iter().position(|c| c.id == column)?;
        Some((id, found, place as u32))
    })
}

type Plans = BTreeMap<ObjectId, Table>;

fn planned<'a>(model: &'a Model, plans: &'a Plans, id: ObjectId) -> Option<&'a Table> {
    model.sheet(id)?;
    plans.get(&id).or_else(|| table(model, id).ok())
}

fn slicers(sheet: &Table) -> impl Iterator<Item = &Slicer> {
    sheet
        .drawings()
        .iter()
        .filter_map(|drawing| match &drawing.graphic {
            SheetGraphic::Slicer(slicer) => Some(&**slicer),
            _ => None,
        })
}

/// The names of the caches that no drawing uses any more, of those that `gone` used.
fn unused<'a>(
    model: &Model,
    gone: BTreeSet<String>,
    sheets: impl Iterator<Item = &'a Table>,
) -> Vec<String> {
    let used: BTreeSet<&str> = sheets
        .flat_map(Table::drawings)
        .filter_map(|drawing| Some(drawing.graphic.cached()?.1))
        .collect();
    let reserved = |cache: &String| {
        let name = model.defined_name(None, cache);
        !used.contains(cache.as_str()) && name.is_some_and(|name| name.formula == "=#N/A")
    };
    gone.into_iter().filter(reserved).collect()
}

/// Excel removes a slicer together with its column or table. Returns the defined names that go with them.
pub(crate) fn drop_orphans(model: &Model, plans: &mut Plans) -> Result<Vec<String>> {
    let order = || model.order().iter().copied();
    let kept: BTreeSet<(u32, u32)> = order()
        .filter_map(|id| planned(model, plans, id))
        .flat_map(Table::structured_tables)
        .flat_map(|t| t.columns.iter().map(|column| (t.id, column.id)))
        .collect();
    let mut gone = BTreeSet::new();
    for id in order() {
        let Some(sheet) = planned(model, plans, id) else {
            continue;
        };
        let orphan = |drawing: &SheetDrawing| match &drawing.graphic {
            SheetGraphic::Slicer(slicer) => match slicer.source {
                SlicerSource::Table { table, column } => {
                    !kept.contains(&(table, column))
                        && self::column(model, &slicer.source).is_some()
                }
                SlicerSource::Pivots(_) => false,
            },
            _ => false,
        };
        if !sheet.drawings().iter().any(orphan) {
            continue;
        }
        let mut sheet = sheet.clone();
        let (lost, left): (Vec<_>, Vec<_>) = sheet
            .drawings()
            .iter()
            .cloned()
            .partition(|drawing| orphan(drawing));
        gone.extend(
            lost.iter()
                .filter_map(|d| Some(d.graphic.cached()?.1.to_owned())),
        );
        sheet
            .set_drawings(left)
            .map_err(|_| ModelError::InvalidLocation)?;
        plans.insert(id, sheet);
    }
    let sheets = order().filter_map(|id| planned(model, plans, id));
    Ok(unused(model, gone, sheets))
}

/// The pivot tables and the field that a slicer or timeline controls.
fn pivot_source(drawing: &SheetDrawing) -> Option<&PivotSource> {
    match &drawing.graphic {
        SheetGraphic::Slicer(slicer) => match &slicer.source {
            SlicerSource::Pivots(source) => Some(source),
            SlicerSource::Table { .. } => None,
        },
        SheetGraphic::Timeline(timeline) => Some(&timeline.source),
        _ => None,
    }
}

/// Whether a slicer or timeline controls this field of a report.
pub(crate) fn control(model: &Model, report: &PivotTable, field: &str) -> bool {
    let sheets = model.order().iter().filter_map(|&id| table(model, id).ok());
    let mut sources = sheets
        .flat_map(|sheet| sheet.drawings())
        .filter_map(pivot_source);
    let anchor = report.layout.anchor;
    sources.any(|source| {
        source.field.to_lowercase() == field.to_lowercase()
            && pivots::reports(model, source)
                .iter()
                .any(|own| own.layout.anchor == anchor)
    })
}

/// Removes the slicers and timelines whose field has left all of their reports, as Excel does when it
/// refreshes one.
pub(crate) fn drop_fieldless(tx: &mut Transaction<'_>) -> Result<()> {
    let model = tx.model();
    let orphan = |drawing: &SheetDrawing| {
        let Some(source) = pivot_source(drawing) else {
            return false;
        };
        let reports = pivots::reports(model, source);
        // The field can be a group too, which is no column of the source.
        let lost = |report: &&PivotTable| pivots::own(report, source).is_err();
        !reports.is_empty() && reports.iter().all(lost)
    };
    let (mut plans, mut gone) = (Plans::new(), BTreeSet::new());
    for &id in model.order() {
        if model.sheet(id).is_none() || !table(model, id)?.drawings().iter().any(orphan) {
            continue;
        }
        let mut next = table(model, id)?.clone();
        let drawings = next.drawings().iter().cloned();
        let (lost, left): (Vec<_>, Vec<_>) = drawings.partition(|drawing| orphan(drawing));
        let caches = lost.iter().filter_map(|drawing| drawing.graphic.cached());
        gone.extend(caches.map(|(_, cache)| cache.to_owned()));
        next.set_drawings(left)
            .map_err(|_| ModelError::InvalidLocation)?;
        plans.insert(id, next);
    }
    if plans.is_empty() {
        return Ok(());
    }
    let sheets = model.order().iter();
    let names = unused(
        model,
        gone,
        sheets.filter_map(|id| planned(model, &plans, *id)),
    );
    for (id, sheet) in plans {
        tx.replace(id, Object::Table(sheet))?;
    }
    for name in names {
        tx.remove_defined_name(None, &name)?;
    }
    Ok(())
}

/// Whether a slicer or timeline filters a pivot table of this worksheet.
pub(crate) fn shows_pivot_of(drawing: &SheetDrawing, other: ObjectId) -> bool {
    pivot_source(drawing)
        .is_some_and(|source| source.pivots.iter().any(|(sheet, _)| *sheet == other))
}

/// Whether a slicer filters a table of this worksheet.
pub(crate) fn belongs_to(model: &Model, drawing: &SheetDrawing, sheet: ObjectId) -> bool {
    let SheetGraphic::Slicer(slicer) = &drawing.graphic else {
        return false;
    };
    column(model, &slicer.source).is_some_and(|(found, ..)| found == sheet)
}

/// Removes the slicers whose table lies on a worksheet that is about to be deleted, and the names of
/// the caches that only they or the slicers of that worksheet used.
pub(crate) fn forget(tx: &mut Transaction<'_>, gone: ObjectId) -> Result<()> {
    let model = tx.model();
    let caches = |drawings: &[SheetDrawing]| -> Vec<String> {
        let all = drawings.iter().filter_map(|d| d.graphic.cached());
        all.map(|(_, cache)| cache.to_owned()).collect()
    };
    let mut lost: BTreeSet<String> = caches(table(model, gone)?.drawings()).into_iter().collect();
    let mut plans = Plans::new();
    for &id in model.order() {
        if id == gone || model.sheet(id).is_none() {
            continue;
        }
        let source = table(model, id)?;
        let (orphans, left): (Vec<_>, Vec<_>) = source
            .drawings()
            .iter()
            .cloned()
            .partition(|drawing| belongs_to(model, drawing, gone));
        if orphans.is_empty() {
            continue;
        }
        lost.extend(caches(&orphans));
        let mut next = source.clone();
        next.set_drawings(left)
            .map_err(|_| ModelError::InvalidLocation)?;
        plans.insert(id, next);
    }
    let others = model.order().iter().filter(|id| **id != gone);
    let names = unused(
        model,
        lost,
        others.filter_map(|id| planned(model, &plans, *id)),
    );
    for (id, sheet) in plans {
        tx.replace(id, Object::Table(sheet))?;
    }
    for name in names {
        tx.remove_defined_name(None, &name)?;
    }
    Ok(())
}

/// The names of all slicers and timelines with the cache and the source of each.
fn objects(model: &Model) -> impl Iterator<Item = (&str, &str, Option<&SlicerSource>)> {
    let sheets = model
        .order()
        .iter()
        .filter(|id| model.sheet(**id).is_some());
    sheets
        .filter_map(|id| table(model, *id).ok())
        .flat_map(Table::drawings)
        .filter_map(|drawing| {
            let (name, cache) = drawing.graphic.cached()?;
            let source = match &drawing.graphic {
                SheetGraphic::Slicer(slicer) => Some(&slicer.source),
                _ => None,
            };
            Some((name, cache, source))
        })
}

/// A new slicer as Excel makes it.
fn fresh(name: String, cache: String, source: SlicerSource, caption: String) -> Slicer {
    Slicer {
        name,
        cache,
        source,
        caption,
        header: true,
        columns: 1,
        row_emu: Slicer::ROW,
        first: 0,
        descending: false,
        calendar: true,
        marks: SlicerMarks::default(),
        style: Slicer::STYLE.to_owned(),
    }
}

/// Puts a slicer for a column of a table above all other drawings and returns its place in them. Like
/// Excel it takes the name of the column, and shares the cache of an earlier slicer of this column.
pub fn insert(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    corners: [CellPoint; 2],
    table: u32,
    column: u32,
) -> Result<usize> {
    let model = tx.model();
    let source = SlicerSource::Table { table, column };
    let (_, found, place) = self::column(model, &source).ok_or(ModelError::InvalidLocation)?;
    if !found.filter || !found.header {
        return Err(ModelError::InvalidLocation);
    }
    let caption = found.columns[place as usize].name.clone();
    let shared = objects(model).find(|(_, _, used)| *used == Some(&source));
    let shared = shared.map(|(_, cache, _)| cache.to_owned());
    let place = (sheet, corners, DrawingFollow::Fixed);
    put(tx, place, (&caption, "Slicer_"), shared, |name, cache| {
        SheetGraphic::Slicer(Box::new(fresh(name, cache, source, caption.clone())))
    })
}

/// Puts a slicer for a field or a named group of a pivot table above all other drawings of any
/// worksheet. A field that lies on no axis takes part in the filters from then on.
pub fn insert_for_pivot(
    doc: &Document,
    source: &Snapshot,
    (sheet, corners): (ObjectId, [CellPoint; 2]),
    pivot: CellAddress,
    field: &str,
) -> Result<Snapshot> {
    let (fields, layout) = pivots::controlled(source.model(), (pivot, field), false)?;
    let caption = fields.field.clone();
    let shared = controls(source.model(), &fields, false);
    let wanted =
        SlicerSource::Pivots(shared.map_or_else(|| fields.clone(), |(_, all)| all.clone()));
    let shared = shared.map(|(cache, _)| cache.to_owned());
    pivots::join(doc, source, layout, move |tx| {
        let place = (sheet, corners, DrawingFollow::Move);
        let index = put(tx, place, (&caption, "Slicer_"), shared, |name, cache| {
            SheetGraphic::Slicer(Box::new(fresh(name, cache, wanted, caption.clone())))
        })?;
        let cache = slicer(tx.model(), sheet, index)?.cache.clone();
        if tx.model().slicer_gaps(&cache).is_none() {
            check_gaps(tx, &[], Recheck::Only(&cache))?;
        }
        Ok(())
    })
}

/// Puts a new slicer or timeline above all other drawings. Without a shared cache it reserves the name
/// of a new one.
pub(crate) fn put(
    tx: &mut Transaction<'_>,
    (sheet, corners, follow): (ObjectId, [CellPoint; 2], DrawingFollow),
    (caption, prefix): (&str, &str),
    shared: Option<String>,
    graphic: impl FnOnce(String, String) -> SheetGraphic,
) -> Result<usize> {
    let model = tx.model();
    model.check_drawings(sheet)?;
    let free = |base: &str, gap: &str, used: &dyn Fn(&str) -> bool| {
        let numbered = (1..=u32::MAX).map(|number| format!("{base}{gap}{number}"));
        let mut names = std::iter::once(base.to_owned()).chain(numbered);
        names
            .find(|name| !used(name))
            .ok_or(ModelError::ResourceLimit)
    };
    let name = free(caption, " ", &|name| {
        objects(model).any(|(used, ..)| used.to_uppercase() == name.to_uppercase())
    })?;
    let reserve = shared.is_none();
    let cache = match shared {
        Some(cache) => cache,
        None => {
            // Excel drops the characters at the end that no name may have.
            let fits = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
            let base = caption.trim_end_matches(|c| !fits(c)).chars();
            let base: String = base.map(|c| if fits(c) { c } else { '_' }).collect();
            free(&format!("{prefix}{base}"), "", &|name| {
                model.defined_name(None, name).is_some()
            })?
        }
    };
    // The workbook keeps its theme only beside the drawings that use it.
    let sheets = model
        .order()
        .iter()
        .filter(|id| model.sheet(**id).is_some());
    let theme = sheets
        .filter_map(|id| self::table(model, *id).ok())
        .flat_map(Table::drawings)
        .find_map(|drawing| drawing.theme.clone());
    let mut next = self::table(model, sheet)?.clone();
    let mut drawings = next.drawings().to_vec();
    drawings.push(SheetDrawing {
        name: name.clone(),
        alt_text: String::new(),
        anchor: DrawingAnchor::Cells(corners),
        follow,
        graphic: graphic(name, cache.clone()),
        theme,
        references: Vec::new(),
        untracked: false,
        partial: false,
        visible: true,
        printed: true,
    });
    let index = drawings.len() - 1;
    next.set_drawings(drawings)
        .map_err(|_| ModelError::InvalidLocation)?;
    tx.replace(sheet, Object::Table(next))?;
    if reserve {
        tx.set_defined_name(DefinedName {
            sheet: None,
            name: cache,
            formula: "=#N/A".to_owned(),
        })?;
    }
    Ok(index)
}

/// Changes the caption, the grid of items, their order or the style, which has to be a built-in one. Slicers that share a cache share the order.
pub fn change(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    index: usize,
    edit: impl FnOnce(&mut Slicer),
) -> Result<()> {
    let old = slicer(tx.model(), sheet, index)?;
    let mut new = old.clone();
    edit(&mut new);
    let fixed = |s: &Slicer| (s.name.clone(), s.cache.clone(), s.source.clone());
    let drawn = draws_style(&new.style) || tx.model().slicer_look(&new.style).is_some();
    let known = old.style == new.style || drawn;
    if fixed(old) != fixed(&new) || !known {
        return Err(ModelError::InvalidLocation);
    }
    let arranged = |s: &Slicer| (s.descending, s.calendar, s.marks);
    let sorted = arranged(old) != arranged(&new);
    let sheets = tx.model().order().to_vec();
    for id in sheets {
        if tx.model().sheet(id).is_none() {
            continue;
        }
        let source = table(tx.model(), id)?;
        let mut drawings = source.drawings().to_vec();
        for (at, drawing) in drawings.iter_mut().enumerate() {
            match &mut drawing.graphic {
                SheetGraphic::Slicer(slicer) if (id, at) == (sheet, index) => {
                    drawing.partial = !drawn;
                    **slicer = new.clone();
                }
                SheetGraphic::Slicer(slicer) if slicer.cache == new.cache => {
                    (slicer.descending, slicer.calendar, slicer.marks) =
                        (new.descending, new.calendar, new.marks);
                }
                _ => {}
            }
        }
        if drawings == source.drawings() {
            continue;
        }
        tx.model().check_drawings(id)?;
        let mut next = source.clone();
        next.set_drawings(drawings)
            .map_err(|_| ModelError::InvalidLocation)?;
        tx.replace(id, Object::Table(next))?;
    }
    if sorted {
        if let Some(source) = pivots::resorted(tx.model(), &new)? {
            links::relink(tx, &new.cache, &source)?;
        }
        check_gaps(tx, &[], Recheck::Only(&new.cache))?;
    }
    Ok(())
}

/// Removes a slicer. As in Excel the filter of a table stays as it is. A pivot table shows all items of
/// the field again, unless the field lies on one of its axes or another slicer still shows the choice.
pub fn remove(
    doc: &Document,
    source: &Snapshot,
    sheet: ObjectId,
    index: usize,
) -> Result<Snapshot> {
    let slicer = slicer(source.model(), sheet, index)?;
    match &slicer.source {
        SlicerSource::Pivots(fields) if !shared(source.model(), &slicer.cache) => {
            pivots::release(doc, source, fields, (sheet, index))
        }
        _ => doc.edit(source.version(), |tx| drop_object(tx, sheet, index)),
    }
}

/// Whether several objects use this cache.
pub(crate) fn shared(model: &Model, cache: &str) -> bool {
    objects(model).filter(|(_, own, _)| *own == cache).count() > 1
}

pub(crate) fn drop_object(tx: &mut Transaction<'_>, sheet: ObjectId, index: usize) -> Result<()> {
    tx.model().check_drawings(sheet)?;
    let mut next = table(tx.model(), sheet)?.clone();
    let mut drawings = next.drawings().to_vec();
    let removed = drawings.remove(index);
    next.set_drawings(drawings)
        .map_err(|_| ModelError::InvalidLocation)?;
    tx.replace(sheet, Object::Table(next))?;
    let model = tx.model();
    let gone = removed.graphic.cached().map(|(_, cache)| cache.to_owned());
    let sheets = model
        .order()
        .iter()
        .filter(|id| model.sheet(**id).is_some());
    let sheets = sheets.filter_map(|id| table(model, *id).ok());
    for name in unused(model, gone.into_iter().collect(), sheets) {
        tx.remove_defined_name(None, &name)?;
    }
    Ok(())
}

/// The caption of a slicer follows the name of its column while both are the same.
pub(crate) fn rename(
    model: &Model,
    plans: &mut Plans,
    source: &SlicerSource,
    old: &str,
    new: &str,
) -> Result<()> {
    for &id in model.order() {
        let Some(sheet) = planned(model, plans, id) else {
            continue;
        };
        let follows = |slicer: &Slicer| slicer.source == *source && slicer.caption == old;
        if !slicers(sheet).any(follows) {
            continue;
        }
        let mut sheet = sheet.clone();
        let mut drawings = sheet.drawings().to_vec();
        for drawing in &mut drawings {
            if let SheetGraphic::Slicer(slicer) = &mut drawing.graphic
                && follows(slicer)
            {
                slicer.caption = new.to_owned();
            }
        }
        sheet
            .set_drawings(drawings)
            .map_err(|_| ModelError::InvalidLocation)?;
        plans.insert(id, sheet);
    }
    Ok(())
}

struct Source<'a> {
    sheet: ObjectId,
    table: &'a StructuredTable,
    place: u32,
    /// The filter of the table without the column of the slicer.
    others: AutoFilter,
    own: Option<&'a FilterCondition>,
}

fn source<'a>(model: &'a Model, slicer: &Slicer) -> Result<Source<'a>> {
    let (sheet, found, place) = column(model, &slicer.source).ok_or(ModelError::InvalidLocation)?;
    if !found.header {
        return Err(ModelError::InvalidLocation);
    }
    let filter = table(model, sheet)?
        .filters()
        .iter()
        .find(|filter| filter.table_id == Some(found.id));
    let criteria = filter.map_or(&[][..], |filter| &filter.criteria);
    let own = criteria.iter().find(|rule| rule.column == place);
    let others = AutoFilter {
        table_id: Some(found.id),
        rows: found.rows.start..found.data_rows().end,
        columns: found.column_range(),
        criteria: criteria
            .iter()
            .filter(|rule| rule.column != place)
            .cloned()
            .collect(),
        excluded: Vec::new(),
    };
    Ok(Source {
        sheet,
        table: found,
        place,
        others,
        own: own.map(|rule| &rule.condition),
    })
}

/// The place of a day or month in its list.
fn calendar(key: &str) -> Option<(usize, usize)> {
    CALENDAR.iter().enumerate().find_map(|(list, names)| {
        let place = names.split(' ').position(|name| name == key)?;
        Some((list, place))
    })
}

fn order(a: &SlicerItem, b: &SlicerItem, lists: bool) -> Ordering {
    a.rank.cmp(&b.rank).then_with(|| match a.rank {
        0 => a.number.total_cmp(&b.number),
        1 => {
            let place = |item: &SlicerItem| {
                let found = lists.then(|| calendar(&item.text.to_uppercase())).flatten();
                found.unwrap_or((CALENDAR.len(), 0))
            };
            let text = |item: &SlicerItem| collation::key(&item.text);
            place(a).cmp(&place(b)).then_with(|| text(a).cmp(&text(b)))
        }
        _ => a.text.cmp(&b.text),
    })
}

/// The items of a slicer in the order in which it shows them.
pub fn items(snapshot: &Snapshot, slicer: &Slicer) -> Result<Vec<SlicerItem>> {
    let model = snapshot.model();
    if let SlicerSource::Pivots(source) = &slicer.source {
        return pivots::items(model, source, slicer);
    }
    let Source {
        sheet,
        table: found,
        place,
        others,
        own,
    } = source(model, slicer)?;
    let grid = table(model, sheet)?;
    let system = model.calculation_settings().date_system;
    // Other rules that EOC cannot evaluate leave only the rows that they hide in the file.
    let unknown = others
        .criteria
        .iter()
        .any(|rule| rule.condition == FilterCondition::Preserved);
    let stored = grid.filters().iter().find(|f| f.table_id == Some(found.id));
    let lost = stored
        .filter(|_| unknown)
        .map_or(&[][..], |filter| &filter.excluded);
    let mut rules: Vec<_> = others
        .criteria
        .iter()
        .filter(|_| !unknown)
        .map(|rule| {
            let column = others.columns.start + rule.column;
            (column, Matcher::new(&rule.condition, system))
        })
        .collect();
    // A slicer shows stored results too, so that it has a picture before the first calculation.
    let read = |row: u32, column: u32| {
        let cell = CellAddress {
            table: sheet,
            row,
            column,
        };
        let result = snapshot
            .result(cell)
            .or_else(|| model.formula_cache(cell))
            .cloned();
        result.unwrap_or_else(|| match grid.value(row, column) {
            CellValue::Number(number) => CalculatedValue::Number(number),
            CellValue::Text(text) => CalculatedValue::Text(text),
            CellValue::Boolean(value) => CalculatedValue::Boolean(value),
            CellValue::Error(code) => CalculatedValue::Error(code),
            CellValue::Blank | CellValue::Formula(_) => CalculatedValue::Blank,
        })
    };
    let mut lost = lost.iter().peekable();
    let mut matcher = own.map(|condition| Matcher::new(condition, system));
    let at = found.first_column + place;
    // A formula that returns an empty text belongs to the empty cells, but Excel finds no data in it.
    let empty = |value: &CalculatedValue| matches!(value, CalculatedValue::Blank);
    let mut items: Vec<SlicerItem> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    for row in found.data_rows() {
        while lost.peek().is_some_and(|rows| rows.end <= row) {
            lost.next();
        }
        let shown = lost.peek().is_none_or(|rows| row < rows.start)
            && rules.iter_mut().all(|(column, matcher)| {
                matcher.accepts(&read(row, *column), grid.number_format(row, *column))
            });
        let cell = CellAddress {
            table: sheet,
            row,
            column: at,
        };
        let value = read(row, at);
        let text = match &value {
            CalculatedValue::Text(text) if text.bytes().all(|byte| byte == b' ') => String::new(),
            CalculatedValue::Text(text) => text.clone(),
            CalculatedValue::Blank => String::new(),
            _ => {
                shown_value(snapshot, grid, cell, Default::default(), system)
                    .map_err(|_| ModelError::InvalidLocation)?
                    .text
            }
        };
        let code = grid.number_format(row, at);
        let has_data = shown && (!text.is_empty() || empty(&value));
        let chosen = match &mut matcher {
            None => true,
            Some(matcher) => matcher.accepts(&value, code),
        };
        let key = text.to_uppercase();
        if let Some(&index) = known.get(&key) {
            let item: &mut SlicerItem = &mut items[index];
            item.chosen |= chosen;
            item.has_data |= has_data;
            continue;
        }
        let (rank, number) = match &value {
            _ if text.is_empty() => (4, 0.),
            CalculatedValue::Number(number) => (0, *number),
            CalculatedValue::Boolean(value) => (2, f64::from(u8::from(*value))),
            CalculatedValue::Error(_) => (3, 0.),
            CalculatedValue::Text(_) | CalculatedValue::Blank => (1, 0.),
        };
        known.insert(key, items.len());
        items.push(SlicerItem {
            blank: text.is_empty(),
            text: if text.is_empty() { BLANK.into() } else { text },
            chosen,
            has_data,
            rank,
            number,
            date: (rank == 0).then(|| moment(number, code, system)).flatten(),
            values: Vec::new(),
        });
    }
    items.sort_by(|a, b| {
        let found = order(a, b, slicer.calendar);
        // Empty cells stay at the end in both directions.
        if slicer.descending && !a.blank && !b.blank {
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

fn condition(items: &[SlicerItem]) -> FilterCondition {
    let mut spans = Vec::new();
    let mut texts = Vec::new();
    for item in items.iter().filter(|item| item.chosen && !item.blank) {
        let Some(fields) = item.date else {
            texts.push(item.text.clone());
            continue;
        };
        // A whole day also covers later hours, so it stands only for a day with a single item.
        let alone = fields[3..] == [0; 3]
            && !items.iter().any(|other| {
                other
                    .date
                    .is_some_and(|date| date != fields && date[..3] == fields[..3])
            });
        spans.push(DateSpan {
            fields,
            depth: if alone { 3 } else { 6 },
        });
    }
    let blank = items.iter().any(|item| item.chosen && item.blank);
    if spans.is_empty() {
        return FilterCondition::Values {
            items: texts,
            blank,
        };
    }
    spans.sort_unstable();
    FilterCondition::Dates {
        spans,
        items: texts,
        blank,
    }
}

fn choose(items: &mut [SlicerItem], pick: Pick) -> Result<()> {
    let inside = |index: usize| index < items.len();
    let valid = match pick {
        Pick::Only(at) | Pick::Toggle(at) => inside(at),
        Pick::Through(from, to) => inside(from) && inside(to),
        Pick::Clear => true,
    };
    if !valid {
        return Err(ModelError::InvalidLocation);
    }
    for (place, item) in items.iter_mut().enumerate() {
        item.chosen = match pick {
            Pick::Only(at) => place == at,
            Pick::Toggle(at) => item.chosen != (place == at),
            Pick::Through(from, to) => (from.min(to)..=from.max(to)).contains(&place),
            Pick::Clear => true,
        };
    }
    Ok(())
}

/// Excel drops the rule when nothing is left and when everything is chosen.
fn narrowed(items: &[SlicerItem]) -> bool {
    let chosen = items.iter().filter(|item| item.chosen).count();
    chosen > 0 && chosen < items.len()
}

/// Filters the table or the pivot tables of a slicer in one step. All their slicers then show the new state.
pub fn pick(
    doc: &Document,
    source: &Snapshot,
    sheet: ObjectId,
    index: usize,
    pick: Pick,
) -> Result<Snapshot> {
    let slicer = slicer(source.model(), sheet, index)?;
    if let SlicerSource::Pivots(fields) = &slicer.source {
        let mut items = items(source, slicer)?;
        choose(&mut items, pick)?;
        return pivots::pick(doc, source, (fields, &slicer.cache), &items);
    }
    let Source {
        sheet: owner,
        table: found,
        place,
        mut others,
        own,
    } = self::source(source.model(), slicer)?;
    if !found.filter {
        return Err(ModelError::InvalidLocation);
    }
    let mut items = items(source, slicer)?;
    choose(&mut items, pick)?;
    let next = narrowed(&items).then(|| condition(&items));
    if next.as_ref() == own {
        return Ok(source.clone());
    }
    if let Some(condition) = next {
        others.criteria.push(FilterColumn {
            column: place,
            condition,
        });
    }
    if !others.criteria.is_empty() {
        others.excluded = excluded_rows(source, owner, &others)?;
    }
    let mut filters = table(source.model(), owner)?.filters().to_vec();
    filters.retain(|filter| filter.table_id != Some(found.id));
    if !others.criteria.is_empty() {
        filters.push(others);
    }
    publish_filters(doc, source, owner, filters)
}
