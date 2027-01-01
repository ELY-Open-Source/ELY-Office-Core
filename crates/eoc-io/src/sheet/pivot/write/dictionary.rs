use std::collections::{HashMap, HashSet};

use eoc_model::{CalculatedValue, PivotField, PivotGroup, PivotItem, PivotPeriod, PivotTable};
use eoc_table::format::DateSystem;

use super::notes::Notes;
use crate::sheet::child;
use crate::sheet::pivot::{cache, fields, spend};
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
}

pub(super) struct Column<'a> {
    pub field: Option<&'a PivotField>,
    pub axis: &'static str,
    pub slot: usize,
    pub raw: Dictionary,
    pub groups: Option<Dictionary>,
    pub hidden: HashSet<usize>,
    pub dates: Option<(String, String)>,
    /// The numbers are stored as dates, as a date filter and a timeline need them.
    pub dated: bool,
}

impl Column<'_> {
    pub fn keys(&self) -> &Dictionary {
        self.groups.as_ref().unwrap_or(&self.raw)
    }

    pub fn date(&self) -> bool {
        self.dated || self.dates.is_some()
    }
}

pub(super) struct Fields<'a> {
    pub columns: Vec<Column<'a>>,
    pub source: Vec<usize>,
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
    column: &mut Column<'_>,
    system: DateSystem,
    budget: &mut usize,
) -> Result<Dictionary> {
    let mut grouped = Dictionary::default();
    match group {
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
            let mut numbers = column.raw.values.iter().filter_map(PivotItem::as_number);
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
            };
            if *units.end() - *units.start() > 1_048_573 {
                return Err(Error::Limit);
            }
            for value in units {
                grouped.insert(&PivotItem::number(f64::from(value))?, budget)?;
            }
            grouped.insert(&text(format!(">{end}"))?, budget)?;
            column.dates = Some((start, end));
        }
    }
    let keys = eoc_table::pivot::grouped_items(field, &column.raw.values)
        .map_err(|_| Error::Unrepresentable)?;
    for key in keys {
        grouped.insert(&key, budget)?;
    }
    Ok(grouped)
}

fn selection(column: &mut Column<'_>, field: &PivotField) -> Result<()> {
    let Some(include) = &field.include else {
        return Ok(());
    };
    let selected: HashSet<_> = include.iter().collect();
    let mut hidden = HashSet::new();
    if let Some(group) = &field.group {
        let partitions = fields::members(group, &column.raw.values, &column.keys().values)?;
        for (i, bucket) in partitions.iter().enumerate() {
            let n = bucket.iter().filter(|v| selected.contains(*v)).count();
            if n == 0 {
                hidden.insert(i);
            } else if n != bucket.len() {
                return Err(Error::Unrepresentable);
            }
        }
    } else {
        for (i, item) in column.raw.values.iter().enumerate() {
            if !selected.contains(item) {
                hidden.insert(i);
            }
        }
    }
    column.hidden = hidden;
    Ok(())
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

pub(super) fn build<'a>(
    report: &'a PivotTable,
    system: DateSystem,
    notes: Option<&Notes<'_, '_>>,
) -> Result<Fields<'a>> {
    let mut budget = MAX_EXPANDED_BYTES;
    let mut columns: Vec<_> = (0..report.cache.fields().len())
        .map(|slot| Column {
            field: None,
            axis: "",
            slot,
            raw: Dictionary::default(),
            groups: None,
            hidden: HashSet::new(),
            dates: None,
            dated: false,
        })
        .collect();
    let mut source: Vec<_> = (0..columns.len()).collect();
    let layout = &report.layout;
    for (axis, fields) in [
        ("axisRow", &layout.rows),
        ("axisCol", &layout.columns),
        ("axisPage", &layout.pages),
        ("", &layout.filters),
    ] {
        for field in fields {
            let index = field.field as usize;
            let column = columns.get_mut(index).ok_or(Error::Unrepresentable)?;
            column.field = Some(field);
            column.axis = axis;
            let name = &report.cache.fields()[index];
            let (items, dated) = stored(notes, name, system, &mut budget)?;
            // The limits of a group follow from its items, so only those still in use count.
            let used: HashSet<_> = if field.group.is_some() {
                (0..report.cache.len())
                    .filter_map(|row| Some(&report.cache.record(row)?[index]))
                    .collect()
            } else {
                items.iter().collect()
            };
            for item in items.iter().filter(|item| used.contains(item)) {
                column.raw.insert(item, &mut budget)?;
            }
            if let Some(PivotGroup::Items(groups)) = &field.group {
                column.slot = source.len();
                source.push(index);
                for (_, items) in groups {
                    for item in items {
                        column.raw.insert(item, &mut budget)?;
                    }
                }
            }
            if let Some(items) = &field.include {
                for item in items {
                    column.raw.insert(item, &mut budget)?;
                }
            }
            for row in 0..report.cache.len() {
                let record = report.cache.record(row).ok_or(Error::Unrepresentable)?;
                column.raw.insert(&record[index], &mut budget)?;
            }
            column.dated = dated
                && column
                    .raw
                    .values
                    .iter()
                    .filter_map(PivotItem::as_number)
                    .all(|n| datetime(n, system).is_ok());
            if let Some(group) = &field.group {
                column.groups = Some(groups(field, group, column, system, &mut budget)?);
            }
            selection(column, field)?;
        }
    }
    for dates in &layout.dates {
        columns[dates.field as usize].dated = true;
    }
    Ok(Fields { columns, source })
}
