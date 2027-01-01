//! Filters that no cell of the report shows, ECMA-376 Part 1 §18.10.1.34 and MS-XLSX §2.6.
use eoc_model::{PivotDates, PivotLayout};
use roxmltree::Node;

use super::limits;
use super::show::Formats;
use super::{Bound, attr, child, children, count, fields, flag, index, known, number};
use crate::{Error, Result, xml};

pub(super) const WHOLE_DAYS: &str = "{0605FD5F-26C8-4AEB-8148-2DB25E43C511}";

pub(super) fn read(
    node: Node<'_, '_>,
    pivots: &[Node<'_, '_>],
    bound: &Bound,
    (excel, formats): (bool, &Formats),
    layout: &mut PivotLayout,
    budget: &mut usize,
) -> Result<()> {
    for (&pivot, binding) in pivots.iter().zip(&bound.fields) {
        // A group stays a field of its own even when nothing shows it.
        let named = binding.texts.as_ref().is_some_and(|t| t.name.is_some());
        let items = child(pivot, "items")?;
        if pivot.has_attribute("axis") || items.is_none() && !named {
            continue;
        }
        layout
            .filters
            .push(fields::field(pivot, binding, "", None, (excel, formats), budget)?.0);
    }
    layout
        .filters
        .sort_by_key(|field| (field.field, field.name().map(str::to_lowercase)));
    let Some(list) = child(node, "filters")? else {
        return Ok(());
    };
    known(list, &["count"], &["filter"])?;
    for filter in children(list, "filter") {
        // Timelines filter by whole days and need no axis. Other filters belong to a field on one.
        if child(filter, "extLst")?.is_some() {
            layout.dates.push(dates(filter, bound)?);
        } else {
            layout.limits.push(limits::read(filter, bound)?);
        }
    }
    count(list, layout.dates.len() + layout.limits.len())?;
    layout.dates.sort_by_key(|dates| dates.field);
    Ok(())
}

fn dates(filter: Node<'_, '_>, bound: &Bound) -> Result<PivotDates> {
    known(
        filter,
        &["fld", "type", "evalOrder", "id", "name"],
        &["autoFilter", "extLst"],
    )?;
    if attr(filter, "type")? != "dateBetween" || !whole_days(filter)? {
        return Err(Error::Unsupported);
    }
    let field = bound
        .fields
        .get(index(filter, "fld")?)
        .ok_or(Error::InvalidXml)?;
    // The filter of a group compares its members, not the dates below them.
    if field.group.is_some() {
        return Err(Error::Unsupported);
    }
    let area = child(filter, "autoFilter")?.ok_or(Error::InvalidXml)?;
    known(area, &["ref"], &["filterColumn"])?;
    let column = child(area, "filterColumn")?.ok_or(Error::InvalidXml)?;
    known(column, &["colId"], &["customFilters"])?;
    let list = child(column, "customFilters")?.ok_or(Error::InvalidXml)?;
    known(list, &["and"], &["customFilter"])?;
    let limits: Vec<_> = children(list, "customFilter").collect();
    let [first, last] = limits.as_slice() else {
        return Err(Error::Unsupported);
    };
    let limit = |node: Node<'_, '_>, operator: &str| {
        known(node, &["operator", "val"], &[])?;
        let day = xml::finite_number(attr(node, "val")?)?;
        let whole = day.fract() == 0. && (0. ..=3_000_000.).contains(&day);
        if node.attribute("operator") != Some(operator) || !whole {
            return Err(Error::Unsupported);
        }
        Ok(day as i32)
    };
    if flag(list, "and")? != Some(true) || index(column, "colId")? != 0 {
        return Err(Error::Unsupported);
    }
    Ok(PivotDates {
        field: field.source,
        first: limit(*first, "greaterThanOrEqual")?,
        last: limit(*last, "lessThanOrEqual")?,
    })
}

fn whole_days(filter: Node<'_, '_>) -> Result<bool> {
    let Some(list) = child(filter, "extLst")? else {
        return Ok(false);
    };
    known(list, &[], &["ext"])?;
    let mut whole = false;
    for ext in list.children().filter(Node::is_element) {
        if !attr(ext, "uri")?.eq_ignore_ascii_case(WHOLE_DAYS) {
            return Err(Error::Unsupported);
        }
        for node in ext.children().filter(Node::is_element) {
            known(node, &["useWholeDay"], &[])?;
            whole |= flag(node, "useWholeDay")? == Some(true);
        }
    }
    Ok(whole)
}

/// The number of the filter a report already had on a field, by its place in `pivotFields`.
pub(super) fn stored_id(table: Node<'_, '_>, slot: usize, kind: &str) -> Result<Option<u32>> {
    let Some(list) = child(table, "filters")? else {
        return Ok(None);
    };
    for filter in children(list, "filter") {
        if index(filter, "fld")? == slot && filter.attribute("type") == Some(kind) {
            return filter.attribute("id").map(number).transpose();
        }
    }
    Ok(None)
}
