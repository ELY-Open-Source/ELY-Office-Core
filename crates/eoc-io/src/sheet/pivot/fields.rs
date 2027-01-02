use std::collections::{BTreeMap, HashSet};

use eoc_model::{
    CalculatedValue, PivotField, PivotForm, PivotGroup, PivotItem, PivotPeriod, PivotSort,
    PivotTexts,
};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::show::Formats;
use super::{
    Field, attr, cache, child, children, count, decode_name, flag, index, known, number, spend,
};
use crate::{Error, Result, xml};

pub(super) fn members(
    field: &PivotField,
    raw: &[PivotItem],
    labels: &[PivotItem],
) -> Result<Vec<Vec<PivotItem>>> {
    let keys = eoc_table::pivot::grouped_items(field, raw).map_err(|_| Error::Unsupported)?;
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

/// Excel stores the labels of a group as texts. Other programs store its numbers.
fn labelled(
    range: Node<'_, '_>,
    labels: &[PivotItem],
    system: DateSystem,
) -> Result<Option<(PivotGroup, PivotTexts)>> {
    let words: Option<Vec<_>> = labels
        .iter()
        .map(|label| match label.value() {
            CalculatedValue::Text(text) => Some(text),
            _ => None,
        })
        .collect();
    let Some([below, words @ .., above]) = words.as_deref() else {
        return Ok(None);
    };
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
    let period = match range.attribute("groupBy").unwrap_or("range") {
        "range" => None,
        "years" => Some(PivotPeriod::Year),
        "quarters" => Some(PivotPeriod::Quarter),
        "months" => Some(PivotPeriod::Month),
        "days" => Some(PivotPeriod::Day),
        "hours" => Some(PivotPeriod::Hour),
        "minutes" => Some(PivotPeriod::Minute),
        "seconds" => Some(PivotPeriod::Second),
        _ => return Err(Error::InvalidXml),
    };
    let step = range
        .attribute("groupInterval")
        .map(xml::finite_number)
        .transpose()?
        .unwrap_or(1.);
    let limit = |number, date| match period {
        None => xml::finite_number(attr(range, number)?),
        Some(_) => crate::odf::sheet::dates::date(attr(range, date)?, system),
    };
    let first = limit("startNum", "startDate")?;
    let last = limit("endNum", "endDate")?;
    let fixed = |name, value| {
        Ok::<_, Error>(if flag(range, name)? == Some(false) {
            Some(PivotItem::number(value)?)
        } else {
            None
        })
    };
    let mut texts = PivotTexts {
        first: fixed("autoStart", first)?,
        last: fixed("autoEnd", last)?,
        days: 1,
        ..PivotTexts::default()
    };
    let Some(period) = period else {
        let group = PivotGroup::numbers(first, last, step).map_err(|_| Error::Unsupported)?;
        return Ok(Some((group, texts)));
    };
    if step.fract() != 0. || !(1. ..=32_767.).contains(&step) {
        return Err(Error::Unsupported);
    }
    texts.days = step as u32;
    if texts.days > 1 && period != PivotPeriod::Day {
        return Err(Error::Unsupported);
    }
    if eoc_table::pivot::word_count(period, texts.days).is_some() {
        texts.words = words.to_vec();
    }
    let sides = [
        (first, below.strip_prefix('<').ok_or(Error::Unsupported)?),
        (last, above.strip_prefix('>').ok_or(Error::Unsupported)?),
    ];
    texts.pattern = eoc_table::pivot::date_pattern(&sides, system).ok_or(Error::Unsupported)?;
    let group = PivotGroup::Date {
        period,
        excel1904: system == DateSystem::Excel1904,
    };
    Ok(Some((group, texts)))
}

/// The same group with the limits of the file, whether they follow the values or not.
fn limited(field: &PivotField, range: Node<'_, '_>, system: DateSystem) -> Result<PivotField> {
    let mut field = field.clone();
    let names = if matches!(field.group, Some(PivotGroup::Date { .. })) {
        ["startDate", "endDate"]
    } else {
        ["startNum", "endNum"]
    };
    let value = |name: &str| {
        let text = attr(range, name)?;
        let number = if name.ends_with("Date") {
            crate::odf::sheet::dates::date(text, system)?
        } else {
            xml::finite_number(text)?
        };
        Ok::<_, Error>(Some(PivotItem::number(number)?))
    };
    if let Some(texts) = &mut field.texts {
        (texts.first, texts.last) = (value(names[0])?, value(names[1])?);
    }
    Ok(field)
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
    (width, name): (usize, Option<String>),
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
    let mut field = PivotField::new(base as u32);
    let members = match (child(node, "discretePr")?, child(node, "rangePr")?) {
        (Some(map), None) => {
            let (group, members) = manual(map, raw, &labels)?;
            field.group = Some(group);
            field.texts = name.is_some().then(PivotTexts::default);
            members
        }
        (None, Some(range)) => {
            let source = if let Some((group, texts)) = labelled(range, &labels, system)? {
                field.group = Some(group);
                field.texts = Some(texts);
                let limited = limited(&field, range, system)?;
                let found = eoc_table::pivot::Grouping::new(&limited, raw.iter());
                // Labels that do not follow from the limits cannot be written again after a refresh.
                if !found.is_ok_and(|grouping| grouping.labels == labels) {
                    return Err(Error::Unsupported);
                }
                limited
            } else {
                field.group = Some(numeric_or_date(range, system)?);
                field.clone()
            };
            members(&source, raw, &labels)?
        }
        _ => return Err(Error::Unsupported),
    };
    if let Some(texts) = &mut field.texts {
        texts.name = name;
    }
    fields[i].source = base as u32;
    fields[i].group = field.group;
    fields[i].texts = field.texts;
    fields[i].labels = labels;
    fields[i].members = members;
    Ok(())
}

pub(super) fn field(
    node: Node<'_, '_>,
    binding: &Field,
    axis: &str,
    selected: Option<usize>,
    (excel, formats): (bool, &Formats),
    budget: &mut usize,
) -> Result<(PivotField, Vec<Option<PivotItem>>)> {
    if node.attribute("axis").is_some_and(|stored| stored != axis) {
        return Err(Error::InvalidXml);
    }
    // A field without an axis shows no labels.
    let shown = !axis.is_empty();
    let mut result = PivotField::new(binding.source);
    if shown {
        let format = node.attribute("numFmtId").map(number).transpose()?;
        result.format = formats.code(format.unwrap_or(0))?;
        if result.format.is_some() && !excel {
            return Err(Error::Unsupported);
        }
    }
    result.subtotal = flag(node, "defaultSubtotal")?.unwrap_or(true);
    if excel {
        let text = |name| node.attribute(name).map(decode_name).transpose();
        (result.heading, result.subtotal_caption) = (text("name")?, text("subtotalCaption")?);
    } else if node.has_attribute("name") || node.has_attribute("subtotalCaption") {
        return Err(Error::Unsupported);
    }
    for (function, name, _) in super::layout::SUBTOTALS {
        if flag(node, name)? == Some(true) {
            // Other programs give these a meaning that is not measured.
            if !excel {
                return Err(Error::Unsupported);
            }
            result.totals.push(function);
            result.subtotal = true;
        }
    }
    result.group = binding.group.clone();
    result.texts = binding.texts.clone();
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
        known(item, &["x", "h", "t", "m", "sd", "n"], &[])?;
        let caption = item.attribute("n").map(decode_name).transpose()?;
        if caption.is_some() && !excel {
            return Err(Error::Unsupported);
        }
        let closed = shown && flag(item, "sd")? == Some(false);
        if closed && !excel {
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
                let key = &binding.items()[i];
                if let Some(caption) = caption {
                    spend(budget, size_of::<PivotItem>() + caption.len())?;
                    result.captions.push((key.clone(), caption));
                }
                if closed {
                    result.closed.push(key.clone());
                }
                keys.push(Some(key.clone()));
            }
            // One entry for each chosen subtotal.
            name if super::layout::SUBTOTALS
                .iter()
                .any(|(.., own)| *own == name) =>
            {
                items.push(None);
                keys.push(None);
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
                if binding.group.is_none() || result.labelled() {
                    spend(budget, size_of::<PivotItem>())?;
                    visible.push(binding.items()[index].clone());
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
