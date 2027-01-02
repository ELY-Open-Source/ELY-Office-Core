//! Slicers, timelines and their caches after [MS-XLSX]. The parts stay as they are in the package.
//! A cache names its table or pivot tables, and their filters hold the choice. For pivot tables the
//! cache repeats it, and Excel takes that copy when it refreshes them.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    DateSystem, Model, Object, ObjectId, PivotItem, PivotSource, SheetDrawing, SheetGraphic,
    Slicer, SlicerMarks, SlicerSource, Timeline, TimelineLevel,
};
use roxmltree::Node;

use super::notes::discard;
use super::{child, decode_name, encode_name, number};
use crate::opc::{Opc, picture::set_attribute};
use crate::sheet::constraints::flag;
use crate::sheet::drawings;
use crate::xml::{self, Edits, escape};
use crate::{Error, Parts, Result};

mod build;
pub(super) use build::attach;
use build::{add_caches, pivot_list};

const SLICER: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const TABLE: &str = "http://schemas.microsoft.com/office/spreadsheetml/2010/11/main";
const TIME_GRAPHIC: &str = "http://schemas.microsoft.com/office/drawing/2012/timeslicer";
const GRAPHIC: &str = "http://schemas.microsoft.com/office/drawing/2010/slicer";

/// The slicers of one worksheet by name.
pub(super) type Slicers = BTreeMap<String, Slicer>;

/// The timelines of one worksheet by name.
pub(super) type Timelines = BTreeMap<String, Timeline>;

/// What a frame shows: a slicer or a timeline with its name.
#[derive(Clone, Copy)]
pub(super) enum Shown<'a> {
    Slicer(&'a str),
    Timeline(&'a str),
}

pub(super) fn shown<'a>(frame: Node<'a, '_>) -> Option<Shown<'a>> {
    frame.descendants().find_map(|node| {
        if node.has_tag_name((GRAPHIC, "slicer")) {
            Some(Shown::Slicer(node.attribute("name")?))
        } else if node.has_tag_name((TIME_GRAPHIC, "timeslicer")) {
            Some(Shown::Timeline(node.attribute("name")?))
        } else {
            None
        }
    })
}

pub(crate) fn shows_slicer(node: Node<'_, '_>) -> bool {
    shown(node).is_some()
}

/// The worksheets by the number that caches use for them.
fn tabs(book: &Opc<'_>, sheets: &[(ObjectId, &str)]) -> Result<BTreeMap<String, ObjectId>> {
    let doc = xml::parse(book.xml(book.main)?)?;
    let ns = book.class.sheet();
    let mut tabs = BTreeMap::new();
    for node in doc.descendants().filter(|n| n.has_tag_name((ns, "sheet"))) {
        let (Some(id), Some(name)) = (node.attribute("sheetId"), node.attribute("name")) else {
            return Err(Error::InvalidXml);
        };
        let name = decode_name(name)?;
        if let Some((sheet, _)) = sheets.iter().find(|(_, known)| *known == name) {
            tabs.insert(id.to_owned(), *sheet);
        }
    }
    Ok(tabs)
}

/// The pivot tables and the field of a cache. None while one of them lies outside of the loaded sheets.
fn pivots(cache: Node<'_, '_>, tabs: &BTreeMap<String, ObjectId>) -> Result<Option<PivotSource>> {
    let ns = cache.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let Some(list) = cache
        .children()
        .find(|n| n.has_tag_name((ns, "pivotTables")))
    else {
        return Ok(None);
    };
    let mut pivots = Vec::new();
    for node in list
        .children()
        .filter(|n| n.has_tag_name((ns, "pivotTable")))
    {
        let required = |key| node.attribute(key).ok_or(Error::InvalidXml);
        let Some(&sheet) = tabs.get(required("tabId")?) else {
            return Ok(None);
        };
        pivots.push((sheet, decode_name(required("name")?)?));
    }
    let field = decode_name(cache.attribute("sourceName").ok_or(Error::InvalidXml)?)?;
    Ok((!pivots.is_empty()).then_some(PivotSource { pivots, field }))
}

fn targets(book: &Opc<'_>, from: &str, kind: &str) -> Result<Vec<String>> {
    let links = book.links.get(from).into_iter().flat_map(BTreeMap::values);
    links
        .filter(|link| link.matches(book.class, kind))
        .map(|link| link.internal(from, book.parts))
        .collect()
}

/// The element of a cache that holds the order of the items.
fn arrangement<'a, 'i>(cache: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    let find = |ns: &str, name: &str| cache.descendants().find(|n| n.has_tag_name((ns, name)));
    find(TABLE, "tableSlicerCache").or_else(|| find(SLICER, "tabular"))
}

/// The cache with the order that its slicers have now. None if it is the same.
/// The first slicer that uses a cache.
fn slicer_of<'m>(model: &'m Model, cache: &str) -> Option<&'m Slicer> {
    let tables = model
        .order()
        .iter()
        .filter_map(|id| match model.object(*id) {
            Ok(Object::Table(table)) => Some(table.drawings()),
            _ => None,
        });
    tables.flatten().find_map(|drawing| match &drawing.graphic {
        SheetGraphic::Slicer(slicer) if slicer.cache == cache => Some(&**slicer),
        _ => None,
    })
}

fn arranged(
    source: &str,
    tabs: &BTreeMap<String, ObjectId>,
    after: &Model,
) -> Result<Option<String>> {
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let name = root.attribute("name").ok_or(Error::InvalidXml)?;
    let new = slicer_of(after, name).map(|slicer| Settings {
        descending: slicer.descending,
        calendar: slicer.calendar,
        marks: slicer.marks,
    });
    let (Some(new), Some((_, old)), Some(node)) = (new, cached(root, tabs)?, arrangement(root))
    else {
        return Ok(None);
    };
    if old == new {
        return Ok(None);
    }
    let mut edits = Edits::default();
    let order = if new.descending {
        "descending"
    } else {
        "ascending"
    };
    let marks = match new.marks {
        SlicerMarks::Last => "showItemsWithDataAtTop",
        SlicerMarks::Dimmed => "showItemsWithNoData",
        SlicerMarks::None => "none",
    };
    if old.descending != new.descending {
        set_attribute(node, "sortOrder", order, &mut edits)?;
    }
    if old.calendar != new.calendar {
        let value = if new.calendar { "1" } else { "0" };
        set_attribute(node, "customListSort", value, &mut edits)?;
    }
    if old.marks != new.marks {
        set_attribute(node, "crossFilter", marks, &mut edits)?;
    }
    edits.apply(source).map(Some)
}

/// The source of a cache. None for data models and other sources outside of the workbook.
fn cached(
    node: Node<'_, '_>,
    tabs: &BTreeMap<String, ObjectId>,
) -> Result<Option<(SlicerSource, Settings)>> {
    let Some(cache) = arrangement(node) else {
        return Ok(None);
    };
    let source = if cache.has_tag_name((TABLE, "tableSlicerCache")) {
        let id = |key| number(cache.attribute(key).ok_or(Error::InvalidXml)?);
        SlicerSource::Table {
            table: id("tableId")?,
            column: id("column")?,
        }
    } else if let Some(source) = pivots(node, tabs)? {
        SlicerSource::Pivots(source)
    } else {
        return Ok(None);
    };
    Ok(Some((
        source,
        Settings {
            descending: match cache.attribute("sortOrder") {
                None | Some("ascending") => false,
                Some("descending") => true,
                _ => return Err(Error::InvalidXml),
            },
            calendar: flag(cache, "customListSort")? != Some(false),
            marks: match cache.attribute("crossFilter") {
                None | Some("showItemsWithDataAtTop") => SlicerMarks::Last,
                Some("showItemsWithNoData") => SlicerMarks::Dimmed,
                Some("none") => SlicerMarks::None,
                _ => return Err(Error::InvalidXml),
            },
        },
    )))
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Settings {
    descending: bool,
    calendar: bool,
    marks: SlicerMarks,
}

/// Reads the slicers of a worksheet.
pub(super) fn read(book: &Opc<'_>, path: &str, sheets: &[(ObjectId, &str)]) -> Result<Slicers> {
    let parts = targets(book, path, "slicer")?;
    if parts.is_empty() {
        return Ok(Slicers::new());
    }
    let tabs = tabs(book, sheets)?;
    let mut caches = BTreeMap::new();
    for part in targets(book, book.main, "slicerCache")? {
        let doc = xml::parse(book.xml(&part)?)?;
        let root = doc.root_element();
        if !root.has_tag_name((SLICER, "slicerCacheDefinition")) {
            return Err(Error::InvalidXml);
        }
        if let Some(found) = cached(root, &tabs)? {
            let name = root.attribute("name").ok_or(Error::InvalidXml)?;
            caches.insert(name.to_owned(), found);
        }
    }
    let mut all = Slicers::new();
    for part in parts {
        let doc = xml::parse(book.xml(&part)?)?;
        let root = doc.root_element();
        if !root.has_tag_name((SLICER, "slicers")) {
            return Err(Error::InvalidXml);
        }
        for node in root
            .children()
            .filter(|n| n.has_tag_name((SLICER, "slicer")))
        {
            let required = |key| node.attribute(key).ok_or(Error::InvalidXml);
            let Some((source, settings)) = caches.get(required("cache")?) else {
                continue;
            };
            let count = |key, default: u32| node.attribute(key).map_or(Ok(default), number);
            let slicer = Slicer {
                name: required("name")?.to_owned(),
                cache: required("cache")?.to_owned(),
                source: source.clone(),
                caption: node.attribute("caption").unwrap_or("").to_owned(),
                header: flag(node, "showCaption")? != Some(false),
                columns: count("columnCount", 1)?.clamp(1, Slicer::MAX_COLUMNS),
                row_emu: u64::from(count("rowHeight", 0)?).clamp(1, Slicer::MAX_ROW),
                first: count("startItem", 0)?,
                descending: settings.descending,
                calendar: settings.calendar,
                marks: settings.marks,
                style: node.attribute("style").unwrap_or(Slicer::STYLE).to_owned(),
            };
            all.insert(required("name")?.to_owned(), slicer);
        }
    }
    Ok(all)
}

/// Reads the timelines of a worksheet.
pub(super) fn timelines(
    book: &Opc<'_>,
    path: &str,
    sheets: &[(ObjectId, &str)],
) -> Result<Timelines> {
    let parts = targets(book, path, "timeline")?;
    if parts.is_empty() {
        return Ok(Timelines::new());
    }
    let tabs = tabs(book, sheets)?;
    let mut caches = BTreeMap::new();
    for part in targets(book, book.main, "timelineCache")? {
        let doc = xml::parse(book.xml(&part)?)?;
        let root = doc.root_element();
        if let Some(source) = pivots(root, &tabs)? {
            let name = root.attribute("name").ok_or(Error::InvalidXml)?;
            caches.insert(name.to_owned(), source);
        }
    }
    let system = super::settings::read(book)?.date_system;
    let mut all = Timelines::new();
    for part in parts {
        let doc = xml::parse(book.xml(&part)?)?;
        let root = doc.root_element();
        for node in root
            .children()
            .filter(|n| n.has_tag_name((TABLE, "timeline")))
        {
            let required = |key| node.attribute(key).ok_or(Error::InvalidXml);
            let Some(source) = caches.get(required("cache")?) else {
                continue;
            };
            let on = |key| -> Result<bool> { Ok(flag(node, key)? != Some(false)) };
            let first = node
                .attribute("scrollPosition")
                .and_then(|text| day(text, system));
            let timeline = Timeline {
                name: required("name")?.to_owned(),
                cache: required("cache")?.to_owned(),
                source: source.clone(),
                caption: node.attribute("caption").unwrap_or("").to_owned(),
                header: on("showHeader")?,
                label: on("showSelectionLabel")?,
                scale: on("showTimeLevel")?,
                scrollbar: on("showHorizontalScrollbar")?,
                level: match number(required("level")?)? {
                    0 => TimelineLevel::Years,
                    1 => TimelineLevel::Quarters,
                    2 => TimelineLevel::Months,
                    3 => TimelineLevel::Days,
                    _ => return Err(Error::InvalidXml),
                },
                first,
                style: node
                    .attribute("style")
                    .unwrap_or(Timeline::STYLE)
                    .to_owned(),
            };
            all.insert(required("name")?.to_owned(), timeline);
        }
    }
    Ok(all)
}

/// The day of a stored moment as a serial of the workbook.
fn day(text: &str, system: DateSystem) -> Option<i32> {
    let mut parts = text.split('T').next()?.split('-');
    let year = parts.next()?.parse().ok()?;
    let month = parts.next()?.parse().ok()?;
    let day = parts.next()?.parse().ok()?;
    i32::try_from(system.serial(year, month, day).ok()?).ok()
}

fn moment(day: i32, system: DateSystem) -> Result<String> {
    let date = system
        .date(day.into())
        .map_err(|_| Error::Unrepresentable)?;
    let (year, month, day) = date;
    Ok(format!("{year:04}-{month:02}-{day:02}T00:00:00"))
}

/// What the slicer and timeline parts of a worksheet say about one object. The caches hold the rest.
type Fields = Vec<(&'static str, Option<String>)>;

fn fields(graphic: &SheetGraphic, system: DateSystem) -> Result<Fields> {
    let on = |value: bool| Some(u8::from(value).to_string());
    Ok(match graphic {
        SheetGraphic::Slicer(slicer) => vec![
            ("caption", Some(slicer.caption.clone())),
            ("startItem", Some(slicer.first.to_string())),
            ("columnCount", Some(slicer.columns.to_string())),
            ("showCaption", on(slicer.header)),
            ("rowHeight", Some(slicer.row_emu.to_string())),
            ("style", Some(slicer.style.clone())),
        ],
        SheetGraphic::Timeline(timeline) => vec![
            ("caption", Some(timeline.caption.clone())),
            ("style", Some(timeline.style.clone())),
            ("showHeader", on(timeline.header)),
            ("showSelectionLabel", on(timeline.label)),
            ("showTimeLevel", on(timeline.scale)),
            ("showHorizontalScrollbar", on(timeline.scrollbar)),
            (
                "level",
                Some(
                    match timeline.level {
                        TimelineLevel::Years => "0",
                        TimelineLevel::Quarters => "1",
                        TimelineLevel::Months => "2",
                        TimelineLevel::Days => "3",
                    }
                    .to_owned(),
                ),
            ),
            (
                "scrollPosition",
                timeline.first.map(|day| moment(day, system)).transpose()?,
            ),
        ],
        _ => Vec::new(),
    })
}

/// The name of a slicer or timeline with the fields that differ. None if something else differs too.
pub(super) fn changed(
    old: &SheetGraphic,
    new: &SheetGraphic,
    system: DateSystem,
) -> Result<Option<(String, Fields)>> {
    let name = match (old, new) {
        (SheetGraphic::Slicer(a), SheetGraphic::Slicer(b)) => {
            let same = Slicer {
                caption: a.caption.clone(),
                header: a.header,
                columns: a.columns,
                row_emu: a.row_emu,
                first: a.first,
                descending: a.descending,
                calendar: a.calendar,
                marks: a.marks,
                style: a.style.clone(),
                // The cache holds it, see `relinked`.
                source: a.source.clone(),
                ..(**b).clone()
            };
            (same == **a).then_some(&a.name)
        }
        (SheetGraphic::Timeline(a), SheetGraphic::Timeline(b)) => {
            let same = Timeline {
                caption: a.caption.clone(),
                header: a.header,
                label: a.label,
                scale: a.scale,
                scrollbar: a.scrollbar,
                level: a.level,
                first: a.first,
                style: a.style.clone(),
                source: a.source.clone(),
                ..(**b).clone()
            };
            (same == **a).then_some(&a.name)
        }
        _ => None,
    };
    let Some(name) = name else {
        return Ok(None);
    };
    let (before, after) = (fields(old, system)?, fields(new, system)?);
    let differ = after.into_iter().zip(before).filter(|(a, b)| a != b);
    Ok(Some((name.clone(), differ.map(|(a, _)| a).collect())))
}

/// Writes changed settings into the slicer and timeline parts of a worksheet.
pub(super) fn update(
    book: &Opc<'_>,
    path: &str,
    changed: &BTreeMap<String, Fields>,
    out: &mut Parts,
) -> Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    let mut left = changed.len();
    let parts = [
        targets(book, path, "slicer")?,
        targets(book, path, "timeline")?,
    ];
    for part in parts.concat() {
        let source = out.text(&part)?.to_owned();
        let doc = xml::parse(&source)?;
        let mut edits = Edits::default();
        for node in doc.root_element().children().filter(Node::is_element) {
            let Some(fields) = node.attribute("name").and_then(|name| changed.get(name)) else {
                continue;
            };
            for (key, value) in fields {
                match value {
                    Some(value) => set_attribute(node, key, value, &mut edits)?,
                    None => {
                        if let Some(attr) = xml::unqualified(node, key) {
                            edits.replace(attr.range(), String::new());
                        }
                    }
                }
            }
            left = left.checked_sub(1).ok_or(Error::InvalidXml)?;
        }
        let updated = edits.apply(&source)?;
        if updated != source {
            out.set(&part, updated)?;
        }
    }
    if left != 0 {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn column_name(model: &Model, table: u32, column: u32) -> Option<&str> {
    model.order().iter().find_map(|&id| {
        let Ok(Object::Table(sheet)) = model.object(id) else {
            return None;
        };
        let found = sheet.structured_tables().iter().find(|t| t.id == table)?;
        let found = found.columns.iter().find(|c| c.id == column)?;
        Some(found.name.as_str())
    })
}

/// The values that the items of a cache count, from the definition of its pivot tables in `out`.
fn shared_items(
    book: &Opc<'_>,
    cache: &str,
    field: &str,
    system: DateSystem,
    out: &Parts,
) -> Result<Vec<PivotItem>> {
    let staged = Opc::open(out)?;
    let ns = book.class.sheet();
    for part in targets(&staged, staged.main, "pivotCacheDefinition")? {
        let doc = xml::parse(staged.xml(&part)?)?;
        let own = doc
            .descendants()
            .find(|n| n.has_tag_name((SLICER, "pivotCacheDefinition")));
        if own.and_then(|n| n.attribute("pivotCacheId")) != Some(cache) {
            continue;
        }
        for node in doc
            .descendants()
            .filter(|n| n.has_tag_name((ns, "cacheField")))
        {
            if decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)? != field {
                continue;
            }
            let list = child(node, "sharedItems")?.ok_or(Error::Unrepresentable)?;
            let mut budget = crate::MAX_EXPANDED_BYTES;
            return super::pivot::items(list, system, &mut budget);
        }
    }
    // Excel would repair a slicer whose pivot tables have no such cache any more.
    Err(Error::Unrepresentable)
}

/// The items that every cache over pivot tables stores as without data.
pub(super) fn gaps(book: &Opc<'_>) -> Result<Vec<(String, Vec<PivotItem>)>> {
    let mut all = Vec::new();
    for part in targets(book, book.main, "slicerCache")? {
        let doc = xml::parse(book.xml(&part)?)?;
        let root = doc.root_element();
        let node = |name| root.descendants().find(|n| n.has_tag_name((SLICER, name)));
        let (Some(tabular), Some(list)) = (node("tabular"), node("items")) else {
            continue;
        };
        let id = tabular.attribute("pivotCacheId").ok_or(Error::InvalidXml)?;
        let field = decode_name(root.attribute("sourceName").ok_or(Error::InvalidXml)?)?;
        let system = super::settings::read(book)?.date_system;
        let shared = match shared_items(book, id, &field, system, book.parts) {
            // Without its records the slicer has no items that EOC could show.
            Err(Error::Unrepresentable) => continue,
            shared => shared?,
        };
        let mut empty = Vec::new();
        for item in list.children().filter(|n| n.has_tag_name((SLICER, "i"))) {
            if flag(item, "nd")? == Some(true) {
                let place = number(item.attribute("x").ok_or(Error::InvalidXml)?)?;
                empty.extend(shared.get(place as usize).cloned());
            }
        }
        let name = root.attribute("name").ok_or(Error::InvalidXml)?;
        all.push((name.to_owned(), empty));
    }
    Ok(all)
}

/// The cache with the choice that its pivot tables have now. Excel shows the items in their stored
/// order until it refreshes them, so a changed list gets the order of the slicer.
fn items(
    book: &Opc<'_>,
    after: &Model,
    (source, sorted): (&str, bool),
    cache: Node<'_, '_>,
    fields: &PivotSource,
    out: &Parts,
) -> Result<String> {
    let choices =
        eoc_table::slicers::pivot_choices(after, fields).map_err(|_| Error::Unrepresentable)?;
    if choices.is_empty() {
        // A pivot table that EOC cannot read stays as it is, and so does its slicer.
        return Ok(source.to_owned());
    }
    let choices: BTreeMap<_, _> = choices
        .into_iter()
        .map(|(item, chosen, _)| (item, chosen))
        .collect();
    let inner = |name: &str| {
        cache
            .descendants()
            .find(|n| n.has_tag_name((SLICER, name)))
            .ok_or(Error::InvalidXml)
    };
    let (tabular, list) = (inner("tabular")?, inner("items")?);
    let id = tabular.attribute("pivotCacheId").ok_or(Error::InvalidXml)?;
    let system = after.calculation_settings().date_system;
    let shared = shared_items(book, id, &fields.field, system, out)?;
    // A stored item without records keeps its place, chosen only while nothing narrows the field.
    let all = choices.values().all(|chosen| *chosen);
    let state = |place: u32| -> Result<bool> {
        let item = shared.get(place as usize).ok_or(Error::Unrepresentable)?;
        Ok(choices.get(item).copied().unwrap_or(all))
    };
    let shown = cache
        .attribute("name")
        .and_then(|name| slicer_of(after, name));
    let shown = shown.map(|slicer| eoc_table::slicers::pivot_order(after, slicer));
    let shown = shown.transpose().map_err(|_| Error::Unrepresentable)?;
    let order: BTreeMap<_, _> = shown
        .iter()
        .flatten()
        .enumerate()
        .map(|(index, (item, has_data))| (item, (index, *has_data)))
        .collect();
    let seen = |place: u32| order.get(shared.get(place as usize)?).copied();
    let mut places = Vec::new();
    let mut same = sorted;
    for node in list.children().filter(|n| n.has_tag_name((SLICER, "i"))) {
        let place = number(node.attribute("x").ok_or(Error::InvalidXml)?)?;
        same &= (flag(node, "s")? == Some(true)) == state(place)?;
        let empty = flag(node, "nd")? == Some(true);
        same &= seen(place).is_none_or(|(_, has_data)| has_data != empty);
        places.push((place, node.attribute("nd")));
    }
    let known: BTreeSet<_> = places.iter().map(|(place, _)| *place).collect();
    for place in (0..shared.len() as u32).filter(|place| !known.contains(place)) {
        places.push((place, None));
        same = false;
    }
    if same {
        return Ok(source.to_owned());
    }
    // Items without any record stay behind the others.
    places.sort_by_key(|(place, _)| seen(*place).map_or(usize::MAX, |(index, _)| index));
    let mut content = String::new();
    for &(place, empty) in &places {
        content.push_str(&format!(r#"<i xmlns="{SLICER}" x="{place}""#));
        if state(place)? {
            content.push_str(r#" s="1""#);
        }
        let empty = match seen(place) {
            Some((_, has_data)) => (!has_data).then_some("1"),
            None => empty,
        };
        if let Some(empty) = empty {
            content.push_str(&format!(r#" nd="{}""#, escape(empty)?));
        }
        content.push_str("/>");
    }
    let mut edits = Edits::default();
    set_attribute(list, "count", &places.len().to_string(), &mut edits)?;
    edits.set_inner(list, content)?;
    edits.apply(source)
}

fn within<'a, 'i>(parent: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    let mut all = parent.children();
    all.find(|n| n.has_tag_name((TABLE, name)))
}

/// Brings the chosen days of the pivot tables into the timeline caches.
pub(super) fn times(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let parts = targets(book, book.main, "timelineCache")?;
    if parts.is_empty() {
        return Ok(());
    }
    let system = after.calculation_settings().date_system;
    let (tabs, now) = (tabs(book, &names(before))?, controlled(after));
    for part in parts
        .into_iter()
        .filter(|part| out.contains(part))
        .collect::<Vec<_>>()
    {
        let mut source = out.text(&part)?.to_owned();
        if let Some(text) = linked_now(book, after, &source, (&tabs, &now), out)? {
            out.set(&part, text.clone())?;
            source = text;
        }
        let doc = xml::parse(&source)?;
        let root = doc.root_element();
        let own = root.attribute("name").and_then(|name| now.get(name));
        let fields = match own {
            Some(SlicerSource::Pivots(fields)) => Some(fields.clone()),
            _ => pivots(root, &tabs)?,
        };
        let Some(fields) = fields else {
            continue;
        };
        let chosen = match eoc_table::slicers::pivot_days(after, &fields) {
            Ok(chosen) => chosen,
            // A pivot table that EOC cannot read stays as it is, and so does its timeline.
            Err(_) => continue,
        };
        let state = within(root, "state").ok_or(Error::InvalidXml)?;
        let selection = within(state, "selection");
        let stored = selection
            .map(|node| {
                let end = |key| node.attribute(key).and_then(|text| day(text, system));
                Some([end("startDate")?, end("endDate")?])
            })
            .unwrap_or_default();
        if stored == chosen {
            continue;
        }
        let mut edits = Edits::default();
        let text = chosen
            .map(|[first, last]| -> Result<String> {
                Ok(format!(
                    r#"<selection xmlns="{TABLE}" startDate="{}" endDate="{}"/>"#,
                    moment(first, system)?,
                    moment(last, system)?
                ))
            })
            .transpose()?
            .unwrap_or_default();
        let kind = if chosen.is_some() {
            "dateBetween"
        } else {
            "unknown"
        };
        set_attribute(state, "filterType", kind, &mut edits)?;
        match selection {
            Some(node) => edits.replace(node.range(), text),
            // The schema wants the selection before the bounds.
            None => match state.children().find(Node::is_element) {
                Some(next) => edits.replace(next.range().start..next.range().start, text),
                None => edits.append(state, text)?,
            },
        }
        let updated = edits.apply(&source)?;
        drop(doc);
        out.set(&part, updated)?;
    }
    Ok(())
}

/// `relinked` for the objects of the model that use this cache.
fn linked_now(
    book: &Opc<'_>,
    after: &Model,
    source: &str,
    (tabs, now): (&BTreeMap<String, ObjectId>, &BTreeMap<&str, SlicerSource>),
    out: &mut Parts,
) -> Result<Option<String>> {
    let doc = xml::parse(source)?;
    let name = doc.root_element().attribute("name");
    match name.and_then(|name| now.get(name)) {
        Some(SlicerSource::Pivots(fields)) => relinked(book, after, source, (tabs, fields), out),
        _ => Ok(None),
    }
}

fn names(model: &Model) -> Vec<(ObjectId, &str)> {
    let order = model.order().iter();
    order
        .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect()
}

/// Every cache repeats the name of its column, which Excel compares with the table, and the choice of
/// its pivot tables.
pub(super) fn sources(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    drop_caches(book, [before, after], out)?;
    add_caches(book, after, out)?;
    let (tabs, now) = (tabs(book, &names(before))?, controlled(after));
    for part in targets(book, book.main, "slicerCache")? {
        if !out.contains(&part) {
            continue;
        }
        let mut source = out.text(&part)?.to_owned();
        if let Some(text) = linked_now(book, after, &source, (&tabs, &now), out)? {
            out.set(&part, text.clone())?;
            source = text;
        }
        let arranged = arranged(&source, &tabs, after)?;
        let sorted = arranged.is_none();
        if let Some(updated) = arranged {
            out.set(&part, updated.clone())?;
            source = updated;
        }
        let doc = xml::parse(&source)?;
        let root = doc.root_element();
        let own = root
            .attribute("name")
            .and_then(|name| now.get(name))
            .cloned();
        let own = match own {
            Some(own) => Some(own),
            None => cached(root, &tabs)?.map(|(own, _)| own),
        };
        let (table, column) = match own {
            Some(SlicerSource::Table { table, column }) => (table, column),
            Some(SlicerSource::Pivots(fields)) => {
                // Excel would repair a slicer whose pivot table has another name or is gone.
                let lost = |model| {
                    let found = eoc_table::slicers::pivot_choices(model, &fields);
                    !found.is_ok_and(|choices| !choices.is_empty())
                };
                if lost(after) && !lost(before) {
                    return Err(Error::Unrepresentable);
                }
                let updated = items(book, after, (&source, sorted), root, &fields, out)?;
                if updated != source {
                    out.set(&part, updated)?;
                }
                continue;
            }
            None => continue,
        };
        // A slicer without its column would make Excel repair the file.
        let name = column_name(after, table, column).ok_or(Error::Unrepresentable)?;
        let stored = root.attribute("sourceName").ok_or(Error::InvalidXml)?;
        if decode_name(stored)? != name {
            let mut edits = Edits::default();
            set_attribute(root, "sourceName", &encode_name(name)?, &mut edits)?;
            out.set(&part, edits.apply(&source)?)?;
        }
    }
    Ok(())
}

/// The parts of slicers and of timelines: relationship, its cache, and the content types of both.
const KINDS: [[&str; 4]; 2] = [
    [
        "slicer",
        "slicerCache",
        "application/vnd.ms-excel.slicer+xml",
        "application/vnd.ms-excel.slicerCache+xml",
    ],
    [
        "timeline",
        "timelineCache",
        "application/vnd.ms-excel.timeline+xml",
        "application/vnd.ms-excel.timelineCache+xml",
    ],
];

fn linked(book: &Opc<'_>, from: &str, kind: &str) -> Result<Vec<(String, String)>> {
    let links = book.links.get(from).into_iter().flatten();
    links
        .filter(|(_, link)| link.matches(book.class, kind))
        .map(|(id, link)| Ok((id.clone(), link.internal(from, book.parts)?)))
        .collect()
}

/// The text without the element that names a relationship, and without the lists that held nothing else.
fn unlisted(source: &str, rel: &str, id: &str) -> Result<String> {
    let doc = xml::parse(source)?;
    let mut node = doc
        .descendants()
        .find(|n| n.attribute((rel, "id")) == Some(id))
        .ok_or(Error::Unrepresentable)?;
    while let Some(parent) = node.parent_element().filter(|n| *n != doc.root_element()) {
        if parent.children().filter(Node::is_element).count() != 1 {
            break;
        }
        node = parent;
    }
    let mut edits = Edits::default();
    edits.replace(node.range(), String::new());
    edits.apply(source)
}

/// Takes removed slicers and timelines out of the parts of a worksheet. Returns its new text.
pub(super) fn detach(
    book: &Opc<'_>,
    path: &str,
    mut text: String,
    [old, new]: [&[SheetDrawing]; 2],
    out: &mut Parts,
) -> Result<String> {
    let [gone, _] = drawings::exchanged(old, new)?;
    let gone: BTreeSet<_> = gone
        .iter()
        .filter_map(|drawing| Some(drawing.graphic.cached()?.0))
        .collect();
    if gone.is_empty() {
        return Ok(text);
    }
    let mut left = gone.len();
    for [kind, _, content, _] in KINDS {
        for (id, part) in linked(book, path, kind)? {
            let source = out.text(&part)?.to_owned();
            let doc = xml::parse(&source)?;
            let all = || doc.root_element().children().filter(Node::is_element);
            let lost = |node: &Node<'_, '_>| {
                let name = node.attribute("name");
                name.is_some_and(|name| gone.contains(name))
            };
            let count = all().filter(&lost).count();
            left = left.checked_sub(count).ok_or(Error::InvalidXml)?;
            if count == 0 {
                continue;
            }
            if count == all().count() {
                discard(out, path, &id, &part, content)?;
                text = unlisted(&text, book.class.rel(), &id)?;
                continue;
            }
            let mut edits = Edits::default();
            for node in all().filter(&lost) {
                edits.replace(node.range(), String::new());
            }
            out.set(&part, edits.apply(&source)?)?;
        }
    }
    if left != 0 {
        return Err(Error::Unrepresentable);
    }
    Ok(text)
}

/// The caches that the slicers or timelines of all worksheets name.
fn used(book: &Opc<'_>, kind: &str) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    for from in book.links.keys() {
        for part in targets(book, from, kind)? {
            let doc = xml::parse(book.xml(&part)?)?;
            let caches = doc.root_element().children();
            names.extend(
                caches
                    .filter_map(|n| n.attribute("cache"))
                    .map(str::to_owned),
            );
        }
    }
    Ok(names)
}

/// Whether two slicers choose from the same column. Their pivot tables may differ.
pub(super) fn same_field(a: &SlicerSource, b: &SlicerSource) -> bool {
    match (a, b) {
        (SlicerSource::Pivots(a), SlicerSource::Pivots(b)) => a.field == b.field,
        (a, b) => a == b,
    }
}

/// Whether two sources have no pivot table in common, so that their records may differ.
fn apart(a: &SlicerSource, b: &SlicerSource) -> bool {
    matches!((a, b), (SlicerSource::Pivots(a), SlicerSource::Pivots(b))
        if !a.pivots.iter().any(|pivot| b.pivots.contains(pivot)))
}

/// The text of a cache with the pivot tables that its objects control now, if they are others.
fn relinked(
    book: &Opc<'_>,
    after: &Model,
    source: &str,
    (tabs, fields): (&BTreeMap<String, ObjectId>, &PivotSource),
    out: &mut Parts,
) -> Result<Option<String>> {
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    if pivots(root, tabs)?.is_none_or(|old| old == *fields) {
        return Ok(None);
    }
    let ns = root.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let mut nodes = root.descendants();
    let stored = nodes.find_map(|node| node.attribute("pivotCacheId"));
    let (list, number) = pivot_list(book, after, ns, fields, out)?;
    if stored != Some(&*number.to_string()) {
        return Err(Error::Unrepresentable);
    }
    let node = root
        .children()
        .find(|n| n.has_tag_name((ns, "pivotTables")))
        .ok_or(Error::InvalidXml)?;
    let mut edits = Edits::default();
    edits.set_inner(node, list)?;
    edits.apply(source).map(Some)
}

/// What the caches of all slicers and timelines choose from.
fn controlled(model: &Model) -> BTreeMap<&str, SlicerSource> {
    let tables = model
        .order()
        .iter()
        .filter_map(|id| match model.object(*id) {
            Ok(Object::Table(table)) => Some(table.drawings()),
            _ => None,
        });
    let sources = tables.flatten().filter_map(|drawing| {
        let source = match &drawing.graphic {
            SheetGraphic::Slicer(slicer) => slicer.source.clone(),
            SheetGraphic::Timeline(timeline) => SlicerSource::Pivots(timeline.source.clone()),
            _ => return None,
        };
        Some((drawing.graphic.cached()?.1, source))
    });
    sources.collect()
}

/// Removes the caches whose last slicer or timeline is gone. A new one may have taken the name.
fn drop_caches(book: &Opc<'_>, models: [&Model; 2], out: &mut Parts) -> Result<()> {
    let [old, new] = models.map(controlled);
    let stale = |name: &str| match (old.get(name), new.get(name)) {
        (Some(a), Some(b)) => !same_field(a, b) || apart(a, b),
        _ => false,
    };
    for [kind, cache, _, content] in KINDS {
        let caches = linked(book, book.main, cache)?;
        if caches.is_empty() {
            continue;
        }
        let gone: BTreeSet<_> = {
            let after = used(&Opc::open(out)?, kind)?;
            let before = used(book, kind)?;
            before.difference(&after).cloned().collect()
        };
        for (id, part) in caches {
            let doc = xml::parse(book.xml(&part)?)?;
            let name = doc.root_element().attribute("name");
            if name.is_none_or(|name| !gone.contains(name) && !stale(name)) {
                continue;
            }
            let text = unlisted(out.text(book.main)?, book.class.rel(), &id)?;
            out.set(book.main, text)?;
            discard(out, book.main, &id, &part, content)?;
        }
    }
    Ok(())
}
