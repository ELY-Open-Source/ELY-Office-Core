use std::collections::{BTreeMap, HashSet};

use eoc_model::{
    CalculatedValue, PivotField, PivotForm, PivotGroup, PivotItem, PivotPeriod, PivotSort,
};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::{Field, attr, cache, child, children, count, flag, index, known, number, spend};
use crate::{Error, Result, xml};

pub(super) fn members(
    group: &PivotGroup,
    raw: &[PivotItem],
    labels: &[PivotItem],
) -> Result<Vec<Vec<PivotItem>>> {
    let mut field = PivotField::new(0);
    field.group = Some(group.clone());
    let keys = eoc_table::pivot::grouped_items(&field, raw).map_err(|_| Error::Unsupported)?;
    let lookup: BTreeMap<_, _> = labels
        .iter()
        .enumerate()
        .map(|(i, item)| (item, i))
        .collect();
    let mut members = vec![Vec::new(); labels.len()];
    for (item, key) in raw.iter().zip(keys) {
        let Some(&index) = lookup.get(&key) else {
            return Err(Error::Unsupported);
        };
        members[index].push(item.clone());
    }
    Ok(members)
}

fn numeric_or_date(range: Node<'_, '_>, system: DateSystem) -> Result<PivotGroup> {
    known(
        range,
        &[
            "groupBy",
            "autoStart",
            "autoEnd",
            "startNum",
            "endNum",
            "startDate",
            "endDate",
            "groupInterval",
        ],
        &[],
    )?;
    let step = range
        .attribute("groupInterval")
        .map(xml::finite_number)
        .transpose()?
        .unwrap_or(1.);
    let kind = range.attribute("groupBy").unwrap_or("range");
    if kind == "range" {
        if flag(range, "autoStart")? != Some(false) || flag(range, "autoEnd")? != Some(false) {
            return Err(Error::Unsupported);
        }
        let start = xml::finite_number(attr(range, "startNum")?)?;
        let end = xml::finite_number(attr(range, "endNum")?)?;
        return Ok(PivotGroup::numbers(start, end, step)?);
    }
    if step != 1.
        || flag(range, "autoStart")? == Some(false)
        || flag(range, "autoEnd")? == Some(false)
    {
        return Err(Error::Unsupported);
    }
    let period = match kind {
        "years" => PivotPeriod::Year,
        "quarters" => PivotPeriod::Quarter,
        "months" => PivotPeriod::Month,
        "days" => PivotPeriod::Day,
        _ => return Err(Error::Unsupported),
    };
    Ok(PivotGroup::Date {
        period,
        excel1904: system == DateSystem::Excel1904,
    })
}

fn manual(
    map: Node<'_, '_>,
    raw: &[PivotItem],
    labels: &[PivotItem],
) -> Result<(PivotGroup, Vec<Vec<PivotItem>>)> {
    known(map, &["count"], &["x"])?;
    let mut selected = vec![Vec::new(); labels.len()];
    let mut links = children(map, "x");
    count(map, raw.len())?;
    for value in raw {
        let entry = links.next().ok_or(Error::InvalidXml)?;
        known(entry, &["v"], &[])?;
        let i = entry.attribute("v").map(number).transpose()?.unwrap_or(0) as usize;
        selected
            .get_mut(i)
            .ok_or(Error::InvalidXml)?
            .push(value.clone());
    }
    if links.next().is_some() {
        return Err(Error::InvalidXml);
    }
    let mut groups = Vec::new();
    for (name, items) in labels.iter().zip(&selected) {
        if items.len() == 1 && items[0] == *name {
            continue;
        }
        let CalculatedValue::Text(caption) = name.value() else {
            return Err(Error::Unsupported);
        };
        if items.is_empty() {
            return Err(Error::Unsupported);
        }
        groups.push((caption, items.clone()));
    }
    if groups.is_empty() {
        return Err(Error::Unsupported);
    }
    Ok((PivotGroup::Items(groups), selected))
}

pub(super) fn group(
    fields: &mut [Field],
    i: usize,
    width: usize,
    node: Node<'_, '_>,
    system: DateSystem,
    budget: &mut usize,
) -> Result<()> {
    known(
        node,
        &["par", "base"],
        &["discretePr", "rangePr", "groupItems"],
    )?;
    if let Some(parent) = node.attribute("par")
        && (number(parent)? as usize >= fields.len() || i >= width)
    {
        return Err(Error::Unsupported);
    }
    let Some(base) = node.attribute("base") else {
        if node.attribute("par").is_none() || i >= width || node.children().any(|n| n.is_element())
        {
            return Err(Error::Unsupported);
        }
        return Ok(());
    };
    let base = number(base)? as usize;
    if base >= width || (i < width && base != i) {
        return Err(Error::Unsupported);
    }
    let labels = cache::items(
        child(node, "groupItems")?.ok_or(Error::InvalidXml)?,
        system,
        budget,
    )?;
    let raw = &fields[base].raw;
    spend(
        budget,
        labels
            .len()
            .saturating_mul(size_of::<Vec<PivotItem>>())
            .saturating_add(raw.len().saturating_mul(2 * size_of::<PivotItem>())),
    )?;
    let (group, members) = match (child(node, "discretePr")?, child(node, "rangePr")?) {
        (Some(map), None) => manual(map, raw, &labels)?,
        (None, Some(range)) => {
            let group = numeric_or_date(range, system)?;
            let members = members(&group, raw, &labels)?;
            (group, members)
        }
        _ => return Err(Error::Unsupported),
    };
    fields[i].source = base as u32;
    fields[i].group = Some(group);
    fields[i].labels = labels;
    fields[i].members = members;
    Ok(())
}

pub(super) fn field(
    node: Node<'_, '_>,
    binding: &Field,
    axis: &str,
    selected: Option<usize>,
    excel: bool,
    budget: &mut usize,
) -> Result<(PivotField, Vec<Option<PivotItem>>)> {
    if node.attribute("axis").is_some_and(|stored| stored != axis) {
        return Err(Error::InvalidXml);
    }
    let format = node.attribute("numFmtId").map(number).transpose()?;
    // A field without an axis shows no labels.
    let shown = !axis.is_empty();
    if shown && (binding.formatted || format.is_some_and(|n| n != 0)) {
        return Err(Error::Unsupported);
    }
    let mut result = PivotField::new(binding.source);
    result.subtotal = flag(node, "defaultSubtotal")?.unwrap_or(true);
    result.group = binding.group.clone();
    let Some(list) = child(node, "items")? else {
        if selected.is_some() {
            return Err(Error::Unsupported);
        }
        if excel {
            placement(node, &[], &mut result)?;
        }
        return Ok((result, Vec::new()));
    };
    known(list, &["count"], &["item"])?;
    let mut items = Vec::new();
    let mut keys = Vec::new();
    let mut filtered =
        selected.is_some() || flag(node, "multipleItemSelectionAllowed")? == Some(true);
    let mut seen = HashSet::new();
    for item in children(list, "item") {
        known(item, &["x", "h", "t", "m", "sd"], &[])?;
        // A collapsed item hides rows the report would write.
        if shown && flag(item, "sd")? == Some(false) {
            return Err(Error::Unsupported);
        }
        match item.attribute("t").unwrap_or("data") {
            "default" | "grand" | "blank" => {
                items.push(None);
                keys.push(None);
            }
            "data" => {
                let i = index(item, "x")?;
                if i >= binding.items().len() || !seen.insert(i) {
                    return Err(Error::InvalidXml);
                }
                let hidden = flag(item, "h")?.unwrap_or(false);
                filtered |= hidden;
                items.push((!hidden).then_some(i));
                spend(budget, size_of::<PivotItem>())?;
                keys.push(Some(binding.items()[i].clone()));
            }
            _ => return Err(Error::Unsupported),
        }
    }
    count(list, items.len())?;
    if selected.is_some_and(|i| items.get(i).is_none_or(Option::is_none)) {
        return Err(Error::InvalidXml);
    }
    if filtered {
        let mut visible = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            if let Some(index) = item
                && selected.is_none_or(|j| j == i)
            {
                if binding.group.is_none() {
                    spend(budget, size_of::<PivotItem>())?;
                    visible.push(binding.raw[index].clone());
                } else {
                    let members = &binding.members[index];
                    spend(budget, members.len() * size_of::<PivotItem>())?;
                    visible.extend_from_slice(members);
                }
            }
        }
        result.include = Some(visible);
    }
    if excel {
        placement(node, &keys, &mut result)?;
    }
    Ok((result, keys))
}

fn placement(node: Node<'_, '_>, keys: &[Option<PivotItem>], field: &mut PivotField) -> Result<()> {
    let set = |name| Ok::<_, Error>(flag(node, name)?.unwrap_or(true));
    field.form = match (set("compact")?, set("outline")?) {
        (_, false) => PivotForm::Tabular,
        (false, true) => PivotForm::Outline,
        (true, true) => PivotForm::Compact,
    };
    field.subtotal_top = set("subtotalTop")?;
    field.sort = match node.attribute("sortType").unwrap_or("manual") {
        "manual" => PivotSort::Manual,
        "ascending" => PivotSort::Ascending,
        "descending" => PivotSort::Descending,
        _ => return Err(Error::InvalidXml),
    };
    let stored: Vec<_> = keys.iter().flatten().cloned().collect();
    let mut sorted = stored.clone();
    eoc_table::pivot::arrange_keys(field, &mut sorted);
    // Excel sorts by the rules of its language. Where these differ, the stored order stands.
    if field.sort == PivotSort::Manual || sorted != stored {
        field.order = stored;
    }
    Ok(())
}
