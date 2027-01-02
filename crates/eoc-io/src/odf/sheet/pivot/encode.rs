use std::collections::BTreeSet;

use eoc_model::{PivotField, PivotGroup, PivotPeriod, PivotTable};
use roxmltree::Node;

use super::groups::{self, Members};
use super::{Book, FUNCTIONS, TABLE, sheet};
use crate::odf::sheet::{append, append_attribute};
use crate::{Error, Result, chart};

fn attr(xml: &mut String, key: &str, value: &str) -> Result<()> {
    append(xml, &format!(r#" table:{key}=""#))?;
    append_attribute(xml, value)?;
    append(xml, "\"")
}

fn groups(
    xml: &mut String,
    book: &Book<'_>,
    source: &str,
    field: &PivotField,
    values: &Members,
) -> Result<()> {
    // The labels of an Excel group have no place in this format.
    if field.texts.is_some() {
        return Err(Error::Unrepresentable);
    }
    append(xml, "<table:data-pilot-groups")?;
    attr(xml, "source-field-name", source)?;
    match field.group.as_ref().ok_or(Error::Unrepresentable)? {
        PivotGroup::Items(_) if !book.legacy => {}
        PivotGroup::Numbers { start, end, step } if !book.legacy => {
            for (key, item) in [("start", start), ("end", end), ("step", step)] {
                attr(xml, key, &groups::name(item))?;
            }
        }
        PivotGroup::Date { period, excel1904 } => {
            if values.excel1904(book.system)? != *excel1904 {
                return Err(Error::Unrepresentable);
            }
            let unit = match period {
                PivotPeriod::Year => "years",
                PivotPeriod::Quarter => "quarters",
                PivotPeriod::Month => "months",
                PivotPeriod::Day => "days",
                _ => return Err(Error::Unrepresentable),
            };
            attr(xml, "grouped-by", unit)?;
            append(
                xml,
                r#" table:date-start="auto" table:date-end="auto" table:step="1""#,
            )?;
        }
        _ => return Err(Error::Unrepresentable),
    }
    append(xml, ">")?;
    let groups = values.partitions(field)?;
    if groups.is_empty() {
        return Err(Error::Unrepresentable);
    }
    for (title, items) in groups {
        append(xml, "<table:data-pilot-group")?;
        attr(xml, "name", &title)?;
        append(xml, ">")?;
        for item in items {
            append(xml, "<table:data-pilot-group-member")?;
            attr(xml, "name", &groups::name(&item))?;
            append(xml, "/>")?;
        }
        append(xml, "</table:data-pilot-group>")?;
    }
    append(xml, "</table:data-pilot-groups>")
}

fn members(xml: &mut String, values: &Members, field: &PivotField) -> Result<()> {
    let include = field.include.as_deref().ok_or(Error::Unrepresentable)?;
    let chosen: BTreeSet<_> = include.iter().collect();
    append(xml, "<table:data-pilot-members>")?;
    for item in include
        .iter()
        .chain(values.iter().filter(|v| !chosen.contains(*v)))
    {
        let name = groups::name(item);
        if values.get(&name)? != *item {
            return Err(Error::Unrepresentable);
        }
        append(xml, "<table:data-pilot-member")?;
        attr(xml, "name", &name)?;
        attr(
            xml,
            "display",
            if chosen.contains(item) {
                "true"
            } else {
                "false"
            },
        )?;
        append(xml, "/>")?;
    }
    append(xml, "</table:data-pilot-members>")
}

fn dimension(
    xml: &mut String,
    book: &Book<'_>,
    pivot: &PivotTable,
    axis: &str,
    field: &PivotField,
    budget: &mut usize,
) -> Result<()> {
    let source = pivot.layout.source;
    let name = &pivot.cache.fields()[field.field as usize];
    append(xml, "<table:data-pilot-field")?;
    attr(xml, "source-field-name", name)?;
    attr(xml, "orientation", axis)?;
    let values = if field.include.is_some() || field.group.is_some() {
        Members::collect(
            sheet(book.model, source.table)?,
            source,
            field.field,
            budget,
        )?
    } else {
        Members::default()
    };
    if field.group.is_some() && field.include.is_some() {
        return Err(Error::Unrepresentable);
    }
    let page = axis == "page";
    if page {
        let Some([selected]) = field.include.as_deref() else {
            return Err(Error::Unrepresentable);
        };
        let value = groups::name(selected);
        if !pivot.layout.values.iter().any(|v| v.field == field.field)
            || values.get(&value)? != *selected
        {
            return Err(Error::Unrepresentable);
        }
        attr(xml, "selected-page", &value)?;
    }
    append(xml, ">")?;
    if field.subtotal || !page && field.include.is_some() {
        append(xml, "<table:data-pilot-level>")?;
        if field.subtotal {
            append(
                xml,
                r#"<table:data-pilot-subtotals><table:data-pilot-subtotal table:function="auto"/></table:data-pilot-subtotals>"#,
            )?;
        }
        if !page && field.include.is_some() {
            members(xml, &values, field)?;
        }
        append(xml, "</table:data-pilot-level>")?;
    }
    if field.group.is_some() {
        groups(xml, book, name, field, &values)?;
    }
    append(xml, "</table:data-pilot-field>")
}

pub(super) fn entry(
    book: &Book<'_>,
    pivot: &PivotTable,
    previous: Option<Node<'_, '_>>,
    budget: &mut usize,
) -> Result<String> {
    let spec = &pivot.layout;
    if spec.stack().is_some()
        || spec.lost.is_some()
        || spec.page_size().1 > 1
        || spec.placed().any(|field| {
            !field.totals.is_empty()
                || !field.captions.is_empty()
                || field.heading.is_some()
                || field.subtotal_caption.is_some()
        })
        || !spec.filters.is_empty()
        || !spec.dates.is_empty()
        || !spec.calculated.is_empty()
    {
        return Err(Error::Unrepresentable);
    }
    let mut xml = format!(r#"<table:data-pilot-table xmlns:table="{TABLE}""#);
    attr(&mut xml, "name", &spec.name)?;
    attr(
        &mut xml,
        "target-range-address",
        &chart::reference(pivot.output, &book.sheets, true)?,
    )?;
    let totals = match (spec.row_grand_totals, spec.column_grand_totals) {
        (true, true) => "both",
        (true, false) => "row",
        (false, true) => "column",
        (false, false) => "none",
    };
    attr(&mut xml, "grand-total", totals)?;
    if let Some(original) = previous {
        for key in [
            "application-data",
            "show-filter-button",
            "drill-down-on-double-click",
            "buttons",
        ] {
            if let Some(a) = original.attribute_node((TABLE, key)) {
                let r = a.range_value();
                let raw = &original.document().input_text()[r.start - 1..r.end + 1];
                append(&mut xml, &format!(" table:{key}={raw}"))?;
            }
        }
    } else {
        append(&mut xml, r#" table:show-filter-button="false""#)?;
    }
    append(&mut xml, "><table:source-cell-range")?;
    attr(
        &mut xml,
        "cell-range-address",
        &chart::reference(spec.source, &book.sheets, true)?,
    )?;
    append(&mut xml, "/>")?;
    for (axis, fields) in [
        ("row", &spec.rows),
        ("column", &spec.columns),
        ("page", &spec.pages),
    ] {
        for field in fields {
            dimension(&mut xml, book, pivot, axis, field, budget)?;
        }
    }
    if spec.values.len() > 1 {
        append(
            &mut xml,
            r#"<table:data-pilot-field table:source-field-name="" table:orientation="column" table:is-data-layout-field="true"/>"#,
        )?;
    }
    for measure in &spec.values {
        append(&mut xml, "<table:data-pilot-field")?;
        attr(
            &mut xml,
            "source-field-name",
            &pivot.cache.fields()[measure.field as usize],
        )?;
        let key = FUNCTIONS
            .iter()
            .find(|(f, _)| *f == measure.function)
            .ok_or(Error::Unrepresentable)?
            .1;
        attr(&mut xml, "function", key)?;
        append(&mut xml, r#" table:orientation="data"/>"#)?;
    }
    append(&mut xml, "</table:data-pilot-table>")?;
    Ok(xml)
}
