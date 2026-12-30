use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CalculatedValue as Value, CellRange, CellValue, PivotField, PivotGroup, PivotItem, PivotPeriod,
    Table,
};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::{Book, TABLE, attr, known, spend};
use crate::{Error, Result, xml};

pub(super) fn name(value: &PivotItem) -> String {
    match value.value() {
        Value::Blank => String::new(),
        Value::Text(s) | Value::Error(s) => s,
        Value::Boolean(b) => (if b { "TRUE" } else { "FALSE" }).into(),
        Value::Number(n) => n.to_string(),
    }
}

// ODF members carry labels only. Reject ambiguous text/number, error/text or empty/blank pairs.
#[derive(Default)]
pub(super) struct Members(BTreeMap<String, PivotItem>);

impl Members {
    pub(super) fn collect(
        table: &Table,
        source: CellRange,
        field: u32,
        budget: &mut usize,
    ) -> Result<Self> {
        let mut items = BTreeMap::new();
        spend(budget, source.row_count as usize)?;
        for row in 1..source.row_count {
            let item = PivotItem::try_from(
                match table.value(source.first_row + row, source.first_column + field) {
                    CellValue::Blank => Value::Blank,
                    CellValue::Text(s) => Value::Text(s),
                    CellValue::Number(n) => Value::Number(n),
                    CellValue::Boolean(b) => Value::Boolean(b),
                    CellValue::Error(s) => Value::Error(s),
                    CellValue::Formula(_) => return Err(Error::Unsupported),
                },
            )?;
            let text = name(&item);
            if let Some(old) = items.get(&text) {
                if *old != item {
                    return Err(Error::Unsupported);
                }
            } else {
                spend(budget, 112 + 2 * text.len())?;
                items.insert(text, item);
            }
        }
        Ok(Self(items))
    }

    pub(super) fn get(&self, text: &str) -> Result<PivotItem> {
        self.0.get(text).cloned().ok_or(Error::Unsupported)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &PivotItem> {
        self.0.values()
    }

    pub(super) fn partitions(&self, field: &PivotField) -> Result<Vec<(String, Vec<PivotItem>)>> {
        if let Some(PivotGroup::Items(groups)) = &field.group {
            for (_, items) in groups {
                for item in items {
                    if self.get(&name(item))? != *item {
                        return Err(Error::Unsupported);
                    }
                }
            }
            return Ok(groups.clone());
        }
        let raw = self.iter().cloned().collect::<Vec<_>>();
        let grouped =
            eoc_table::pivot::grouped_items(field, &raw).map_err(|_| Error::Unsupported)?;
        let mut partitions = BTreeMap::<PivotItem, Vec<PivotItem>>::new();
        for (key, value) in grouped.into_iter().zip(raw) {
            partitions.entry(key).or_default().push(value);
        }
        Ok(partitions.into_iter().map(|(k, v)| (name(&k), v)).collect())
    }

    pub(super) fn excel1904(&self, system: DateSystem) -> Result<bool> {
        let excel = match system {
            DateSystem::ODF => DateSystem::Excel1900,
            DateSystem::Odf {
                year: 1904,
                month: 1,
                day: 1,
            } => DateSystem::Excel1904,
            _ => return Err(Error::Unsupported),
        };
        for item in self.iter().filter(|v| !v.is_blank()) {
            let day = item.as_number().ok_or(Error::Unsupported)?.floor() as i64;
            let date = system.date(day).map_err(|_| Error::Unsupported)?;
            if excel.date(day) != Ok(date) {
                return Err(Error::Unsupported);
            }
        }
        Ok(excel == DateSystem::Excel1904)
    }
}

pub(super) fn read(
    book: &Book<'_>,
    node: Node<'_, '_>,
    field: &mut PivotField,
    members: &Members,
    budget: &mut usize,
) -> Result<()> {
    known(
        node,
        &[
            "source-field-name",
            "date-start",
            "date-end",
            "start",
            "end",
            "step",
            "grouped-by",
        ],
        &["data-pilot-group"],
    )?;
    let mut groups = Vec::new();
    let mut unique = BTreeSet::new();
    let mut used = BTreeSet::new();
    for group in node.children().filter(Node::is_element) {
        known(group, &["name"], &["data-pilot-group-member"])?;
        let title = attr(group, "name")?;
        if !unique.insert(title) {
            return Err(Error::Unsupported);
        }
        let mut entries = Vec::new();
        for item in group.children().filter(Node::is_element) {
            known(item, &["name"], &[])?;
            spend(budget, size_of::<PivotItem>())?;
            let text = attr(item, "name")?;
            if !used.insert(text) {
                return Err(Error::Unsupported);
            }
            entries.push(members.get(text)?);
        }
        if entries.is_empty() {
            return Err(Error::Unsupported);
        }
        groups.push((title.to_owned(), entries));
    }
    if groups.is_empty() {
        return Err(Error::Unsupported);
    }
    let start = node.attribute((TABLE, "start"));
    let end = node.attribute((TABLE, "end"));
    let step = node
        .attribute((TABLE, "step"))
        .map(xml::finite_number)
        .transpose()?;
    let dates = (
        node.attribute((TABLE, "date-start")),
        node.attribute((TABLE, "date-end")),
    );
    let by = node.attribute((TABLE, "grouped-by"));
    if book.legacy && (step.is_none() || by.is_none() || dates != (Some("auto"), Some("auto"))) {
        return Err(Error::Unsupported);
    }
    if by.is_none() && start.is_none() && end.is_none() && step.is_none() && dates == (None, None) {
        field.group = Some(PivotGroup::Items(groups));
        return Ok(());
    }
    field.group = Some(match (by, start, end, step) {
        (None, Some(a), Some(b), Some(n))
            if dates == (None, None) && a != "auto" && b != "auto" =>
        {
            PivotGroup::numbers(xml::finite_number(a)?, xml::finite_number(b)?, n)
                .map_err(|_| Error::Unsupported)?
        }
        (Some(unit), None, None, n)
            if n.unwrap_or(1.) == 1.
                && matches!(dates, (None | Some("auto"), None | Some("auto"))) =>
        {
            let period = match unit {
                "years" => PivotPeriod::Year,
                "quarters" => PivotPeriod::Quarter,
                "months" => PivotPeriod::Month,
                "days" => PivotPeriod::Day,
                _ => return Err(Error::Unsupported),
            };
            PivotGroup::Date {
                period,
                excel1904: members.excel1904(book.system)?,
            }
        }
        _ => return Err(Error::Unsupported),
    });
    // Preserve externally supplied labels or exclusions as opaque when the model cannot express them.
    let mut labels = BTreeMap::new();
    for (label, items) in &groups {
        for item in items {
            labels.insert(item.clone(), label.as_str());
        }
    }
    let values = labels.keys().cloned().collect::<Vec<_>>();
    let keys = eoc_table::pivot::grouped_items(field, &values).map_err(|_| Error::Unsupported)?;
    if labels
        .values()
        .zip(&keys)
        .any(|(text, key)| *text != name(key))
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}
