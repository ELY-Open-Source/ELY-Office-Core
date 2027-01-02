use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use eoc_model::{
    CalculatedValue, PivotBase, PivotCache, PivotField, PivotFieldKey, PivotGroup, PivotItem,
    PivotPeriod, PivotTable,
};
use eoc_table::format::DateSystem;
use eoc_table::pivot::Grouping;

use super::notes::Notes;
use crate::sheet::child;
use crate::sheet::pivot::{cache, fields, show, spend};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

#[derive(Default)]
pub(super) struct Dictionary {
    pub values: Vec<PivotItem>,
    pub indexes: HashMap<PivotItem, usize>,
}

impl Dictionary {
    fn insert(&mut self, item: &PivotItem, budget: &mut usize) -> Result<()> {
        if !self.indexes.contains_key(item) {
            if self.values.len() >= 1_048_576 {
                return Err(Error::Limit);
            }
            // Account for each distinct value, its index entry and the selection/group maps.
            spend(budget, 128)?;
            self.indexes.insert(item.clone(), self.values.len());
            self.values.push(item.clone());
        }
        Ok(())
    }

    /// Like `insert`, but the spelling of the records replaces that of the file.
    fn respell(&mut self, item: &PivotItem, budget: &mut usize) -> Result<()> {
        self.insert(item, budget)?;
        self.values[self.indexes[item]].clone_from(item);
        Ok(())
    }
}

/// The distinct values of one source field.
#[derive(Default)]
pub(super) struct Source {
    pub items: Dictionary,
    /// Some pivot field lists the values, so records refer to them by number.
    pub listed: bool,
    /// The numbers are stored as dates, as groups, date filters and timelines need them.
    pub dated: bool,
}

/// One entry of pivotFields and cacheFields. The source fields come first, then the groups made from them.
#[derive(Clone, Default)]
pub(super) struct Slot<'a> {
    pub source: usize,
    pub name: Option<String>,
    /// The place of a formula in the layout.
    pub made: Option<usize>,
    /// The field whose group this is, of any report on the cache.
    pub maker: Option<&'a PivotField>,
    /// The field of this report. Without one the report does not show the entry.
    pub field: Option<&'a PivotField>,
    pub axis: &'static str,
    pub groups: Option<Rc<Dictionary>>,
    pub hidden: HashSet<usize>,
    /// The limits of a group of dates.
    pub dates: Option<(String, String)>,
}

/// The entries of one report. Reports on one cache have the same entries.
pub(super) struct Fields<'a> {
    pub sources: Rc<Vec<Source>>,
    pub slots: Vec<Slot<'a>>,
}

impl Fields<'_> {
    pub fn keys(&self, slot: usize) -> &Dictionary {
        let slot = &self.slots[slot];
        let raw = &self.sources[slot.source].items;
        slot.groups.as_deref().unwrap_or(raw)
    }

    pub fn find(&self, field: &PivotField) -> Result<usize> {
        self.slots
            .iter()
            .position(|slot| slot.field.is_some_and(|own| std::ptr::eq(own, field)))
            .ok_or(Error::Unrepresentable)
    }

    /// The entry of a base field.
    pub fn key(&self, key: &PivotFieldKey) -> Result<usize> {
        let name = key.name.as_deref();
        self.slots
            .iter()
            .position(|slot| {
                let own = |field: &PivotField| field.field == key.field && field.name() == name;
                slot.field.is_some_and(own)
            })
            .ok_or(Error::Unrepresentable)
    }

    /// The number of the field that a value adds up.
    pub fn value(&self, field: u32) -> Result<usize> {
        match (field as usize).checked_sub(self.sources.len()) {
            None => Ok(field as usize),
            Some(made) => self
                .slots
                .iter()
                .position(|slot| slot.made == Some(made))
                .ok_or(Error::Unrepresentable),
        }
    }

    /// The last group made from a source field.
    pub fn parent(&self, source: usize) -> Option<usize> {
        let mut groups = self.slots.iter().skip(self.sources.len());
        let last = groups.rposition(|slot| slot.made.is_none() && slot.source == source)?;
        Some(self.sources.len() + last)
    }
}

fn text(s: String) -> Result<PivotItem> {
    Ok(PivotItem::try_from(CalculatedValue::Text(s))?)
}

pub(super) fn datetime(n: f64, system: DateSystem) -> Result<String> {
    let mut value = crate::odf::sheet::dates::write("date", n, system)?;
    if !value.contains('T') {
        value.push_str("T00:00:00");
    }
    Ok(value)
}

fn groups(
    field: &PivotField,
    group: &PivotGroup,
    values: &[PivotItem],
    records: &PivotCache,
    system: DateSystem,
    budget: &mut usize,
) -> Result<(Dictionary, Option<(String, String)>)> {
    let mut grouped = Dictionary::default();
    let mut dates = None;
    match group {
        PivotGroup::Date { .. } | PivotGroup::Numbers { .. } if field.labelled() => {
            let grouping = Grouping::new(field, records.column(field.field))
                .map_err(|_| Error::Unrepresentable)?;
            for label in &grouping.labels {
                grouped.insert(label, budget)?;
            }
            if let PivotGroup::Date { excel1904, .. } = group {
                if *excel1904 != (system == DateSystem::Excel1904) {
                    return Err(Error::Unrepresentable);
                }
                let limit = |serial| datetime(serial, system);
                dates = Some((limit(grouping.first)?, limit(grouping.last)?));
            }
            return Ok((grouped, dates));
        }
        PivotGroup::Items(items) => {
            for (name, _) in items {
                grouped.insert(&text(name.clone())?, budget)?;
            }
        }
        PivotGroup::Numbers { start, end, step } => {
            let (Some(a), Some(b), Some(step)) =
                (start.as_number(), end.as_number(), step.as_number())
            else {
                return Err(Error::Unrepresentable);
            };
            grouped.insert(&text(format!("<{a}"))?, budget)?;
            let extent = (b - a) / step;
            let size = if (extent - extent.round()).abs() <= 4. * f64::EPSILON * extent.abs() {
                extent.round()
            } else {
                extent.ceil()
            };
            if size > 1_048_574. {
                return Err(Error::Limit);
            }
            for index in 0..size as usize {
                grouped.insert(&PivotItem::number((index as f64).mul_add(step, a))?, budget)?;
            }
            grouped.insert(&text(format!(">{b}"))?, budget)?;
        }
        PivotGroup::Date { period, excel1904 } => {
            if *excel1904 != (system == DateSystem::Excel1904) {
                return Err(Error::Unrepresentable);
            }
            let mut numbers = values.iter().filter_map(PivotItem::as_number);
            let first = numbers.next().ok_or(Error::Unrepresentable)?;
            let (low, high) =
                numbers.fold((first, first), |(low, high), n| (low.min(n), high.max(n)));
            let start = datetime(low, system)?;
            let end = datetime(high, system)?;
            grouped.insert(&text(format!("<{start}"))?, budget)?;
            let year = |n: f64| {
                system
                    .date(n.floor() as i64)
                    .map(|x| x.0)
                    .map_err(|_| Error::Unrepresentable)
            };
            let units = match period {
                PivotPeriod::Year => year(low)?..=year(high)?,
                PivotPeriod::Quarter => 1..=4,
                PivotPeriod::Month => 1..=12,
                PivotPeriod::Day => low.floor() as i32..=high.floor() as i32,
                _ => return Err(Error::Unrepresentable),
            };
            if *units.end() - *units.start() > 1_048_573 {
                return Err(Error::Limit);
            }
            for value in units {
                grouped.insert(&PivotItem::number(f64::from(value))?, budget)?;
            }
            grouped.insert(&text(format!(">{end}"))?, budget)?;
            dates = Some((start, end));
        }
    }
    let keys =
        eoc_table::pivot::grouped_items(field, values).map_err(|_| Error::Unrepresentable)?;
    for key in keys {
        grouped.insert(&key, budget)?;
    }
    Ok((grouped, dates))
}

/// The keys that a selection leaves out.
fn hidden(field: &PivotField, values: &[PivotItem], keys: &Dictionary) -> Result<HashSet<usize>> {
    let Some(include) = &field.include else {
        return Ok(HashSet::new());
    };
    let selected: HashSet<_> = include.iter().collect();
    let mut hidden = HashSet::new();
    if field.group.is_some() && !field.labelled() {
        let partitions = fields::members(field, values, &keys.values)?;
        for (i, bucket) in partitions.iter().enumerate() {
            let n = bucket.iter().filter(|v| selected.contains(*v)).count();
            if n == 0 {
                hidden.insert(i);
            } else if n != bucket.len() {
                return Err(Error::Unrepresentable);
            }
        }
    } else {
        let items = if field.labelled() {
            &keys.values
        } else {
            values
        };
        for (i, item) in items.iter().enumerate() {
            if !selected.contains(item) {
                hidden.insert(i);
            }
        }
    }
    Ok(hidden)
}

/// The items a field had in the file, and whether some were dates. Slicers refer to them by number.
fn stored(
    notes: Option<&Notes<'_, '_>>,
    name: &str,
    system: DateSystem,
    budget: &mut usize,
) -> Result<(Vec<PivotItem>, bool)> {
    let Some([_, source]) = notes.and_then(|notes| notes.field(name)) else {
        return Ok((Vec::new(), false));
    };
    let Some(list) = child(source, "sharedItems")? else {
        return Ok((Vec::new(), false));
    };
    let dated = list.children().any(|item| item.has_tag_name("d"));
    Ok((cache::items(list, system, budget)?, dated))
}

/// Collects the values of a source field: those the file had, those its groups and selections name, those in use.
fn collect(
    reports: &[&PivotTable],
    index: usize,
    system: DateSystem,
    notes: Option<&Notes<'_, '_>>,
    budget: &mut usize,
) -> Result<Source> {
    let cache = &reports[0].cache;
    let fields: Vec<_> = reports
        .iter()
        .flat_map(|report| report.layout.placed())
        .filter(|field| field.field as usize == index)
        .collect();
    let mut source = Source {
        listed: !fields.is_empty(),
        ..Source::default()
    };
    if !source.listed {
        return Ok(source);
    }
    let (items, dated) = stored(notes, &cache.fields()[index], system, budget)?;
    // The limits of a group without labels follow from its items, so only those still in use count.
    let plain = |field: &&PivotField| field.group.is_some() && field.texts.is_none();
    if fields.iter().any(plain) {
        let used: HashSet<_> = cache.column(index as u32).collect();
        for item in items.iter().filter(|item| used.contains(item)) {
            source.items.insert(item, budget)?;
        }
    } else {
        for item in &items {
            source.items.insert(item, budget)?;
        }
    }
    for field in &fields {
        if let Some(PivotGroup::Items(groups)) = &field.group {
            for item in groups.iter().flat_map(|(_, items)| items) {
                source.items.insert(item, budget)?;
            }
        }
        let chosen = field.include.iter().filter(|_| !field.labelled());
        let closed = field.closed.iter().filter(|_| field.group.is_none());
        for item in chosen.flatten().chain(closed) {
            source.items.insert(item, budget)?;
        }
    }
    // An item that was formatted by hand can be one that the records no longer have.
    let paints = reports.iter().flat_map(|report| &report.layout.painted);
    for (key, items) in paints.flat_map(|paint| &paint.picks) {
        if key.field as usize == index
            && key.name.is_none()
            && fields
                .iter()
                .all(|f| f.name().is_some() || f.group.is_none())
        {
            for item in items {
                source.items.insert(item, budget)?;
            }
        }
    }
    // So can a base item.
    let shows = reports.iter().flat_map(|report| &report.layout.values);
    for show in shows.filter_map(|value| value.show.as_ref()) {
        if let (_, _, Some(key), Some(PivotBase::Item(item))) = show::parts(show)
            && key.field as usize == index
            && key.name.is_none()
            && fields
                .iter()
                .all(|field| field.name().is_some() || field.group.is_none())
        {
            source.items.insert(item, budget)?;
        }
    }
    for item in cache.column(index as u32) {
        source.items.respell(item, budget)?;
    }
    let mut numbers = source.items.values.iter().filter_map(PivotItem::as_number);
    source.dated = dated && numbers.all(|n| datetime(n, system).is_ok())
        || reports
            .iter()
            .flat_map(|report| &report.layout.dates)
            .any(|d| d.field as usize == index)
        || fields
            .iter()
            .any(|field| matches!(field.group, Some(PivotGroup::Date { .. })));
    Ok(source)
}

/// The entries of each report. All reports have the same cache, and their groups do not contradict each other.
/// `notes` are those of the cache part that is replaced.
pub(super) fn build<'a>(
    reports: &[&'a PivotTable],
    system: DateSystem,
    notes: Option<&Notes<'_, '_>>,
) -> Result<Vec<Fields<'a>>> {
    let mut budget = MAX_EXPANDED_BYTES;
    let cache = &reports[0].cache;
    if !cache.available() {
        return Err(Error::Unrepresentable);
    }
    let width = cache.fields().len();
    let sources = (0..width)
        .map(|index| collect(reports, index, system, notes, &mut budget))
        .collect::<Result<Vec<_>>>()?;
    let blank = |source| Slot {
        source,
        ..Slot::default()
    };
    let mut slots: Vec<_> = (0..width).map(blank).collect();
    let mut derived = Vec::<Slot<'_>>::new();
    for field in reports.iter().flat_map(|report| report.layout.placed()) {
        let Some(group) = &field.group else { continue };
        let source = field.field as usize;
        let slot = if apart(field) {
            if derived.iter().any(|slot| makes(slot, field)) {
                continue;
            }
            derived.push(blank(source));
            derived.last_mut()
        } else {
            slots.get_mut(source)
        };
        let slot = slot.ok_or(Error::Unrepresentable)?;
        if slot.maker.is_some() {
            if !makes(slot, field) {
                return Err(Error::Unrepresentable);
            }
            continue;
        }
        let values = &sources[source].items.values;
        let (keys, dates) = groups(field, group, values, cache, system, &mut budget)?;
        slot.name = field.name().map(str::to_owned);
        slot.maker = Some(field);
        (slot.groups, slot.dates) = (Some(Rc::new(keys)), dates);
    }
    for (made, own) in reports[0].layout.calculated.iter().enumerate() {
        derived.push(Slot {
            name: Some(own.name.clone()),
            made: Some(made),
            ..Slot::default()
        });
    }
    // Groups keep the order of the file. Later ones are made from earlier ones.
    let place = |slot: &Slot<'_>| {
        let name = slot.name.as_deref()?;
        notes?.place(name)
    };
    derived.sort_by_key(|slot| place(slot).unwrap_or(usize::MAX));
    slots.extend(derived);
    let sources = Rc::new(sources);
    reports
        .iter()
        .map(|report| {
            let mut own = slots.clone();
            let layout = &report.layout;
            for (axis, fields) in [
                ("axisRow", &layout.rows),
                ("axisCol", &layout.columns),
                ("axisPage", &layout.pages),
                ("", &layout.filters),
            ] {
                for field in fields {
                    let source = field.field as usize;
                    let index = if apart(field) {
                        let found = own.iter().skip(width).position(|slot| makes(slot, field));
                        width + found.ok_or(Error::Unrepresentable)?
                    } else {
                        source
                    };
                    let slot = &mut own[index];
                    // A field grouped in place shows its groups in every report.
                    if slot.field.is_some() || slot.maker.is_some() != field.group.is_some() {
                        return Err(Error::Unrepresentable);
                    }
                    let raw = &sources[source].items;
                    let keys = slot.groups.as_deref().unwrap_or(raw);
                    slot.hidden = hidden(field, &raw.values, keys)?;
                    (slot.field, slot.axis) = (Some(field), axis);
                }
            }
            Ok(Fields {
                sources: Rc::clone(&sources),
                slots: own,
            })
        })
        .collect()
}

/// Whether the group is an entry of its own beside its source field.
fn apart(field: &PivotField) -> bool {
    field.name().is_some() || matches!(field.group, Some(PivotGroup::Items(_)))
}

fn makes(slot: &Slot<'_>, field: &PivotField) -> bool {
    slot.maker.is_some_and(|maker| {
        maker.field == field.field && maker.group == field.group && maker.texts == field.texts
    })
}

/// Whether one cache part can hold the groups of both reports.
pub(super) fn compatible(a: &PivotTable, b: &PivotTable) -> bool {
    // A reader gives every report the named groups of its cache.
    let named = |report: &PivotTable| -> HashSet<_> {
        let names = report.layout.placed().filter(|field| apart(field));
        names
            .map(|field| (field.field, field.name().map(str::to_lowercase)))
            .collect()
    };
    a.layout.calculated == b.layout.calculated
        && named(a) == named(b)
        && a.layout.placed().all(|left| {
            b.layout
                .placed()
                .filter(|right| right.field == left.field && right.name() == left.name())
                .all(|right| right.group == left.group && right.texts == left.texts)
        })
}
