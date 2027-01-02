use eoc_model::{PivotField, PivotLayout, PivotTable};
use eoc_table::pivot::{AxisItem, ItemKind, Report};

use super::dictionary::{Fields, Slot};
use super::{filters, name, pair};
use crate::sheet::pivot::layout;
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

/// The item of a report filter that shows one item only. Excel refuses a file that names it and hides
/// the others as well.
fn page(slot: &Slot<'_>, count: usize) -> Option<usize> {
    let one = slot.axis == "axisPage" && slot.hidden.len() + 1 == count;
    let chosen = slot.field.is_some_and(|field| field.include.is_some());
    let mut items = (0..count).filter(|_| one && chosen);
    items.find(|i| !slot.hidden.contains(i))
}

fn pivot_fields(xml: &mut String, layout: &PivotLayout, maps: &Fields<'_>) -> Result<()> {
    xml.push_str(&format!(r#"<pivotFields count="{}">"#, maps.slots.len()));
    for (index, column) in maps.slots.iter().enumerate() {
        let source = column.source;
        xml.push_str("<pivotField");
        if source == index && layout.values.iter().any(|v| v.field as usize == source) {
            xml.push_str(r#" dataField="1""#);
        }
        if let Some(field) = column.field {
            let flag = u8::from(field.subtotal);
            if !column.axis.is_empty() {
                xml.push_str(&format!(r#" axis="{}""#, column.axis));
            }
            xml.push_str(&format!(
                r#" defaultSubtotal="{flag}" compact="0" outline="0" showAll="0""#
            ));
            let n = maps.keys(index).values.len();
            let single = page(column, n).is_some();
            if field.include.is_some() && !single {
                xml.push_str(r#" multipleItemSelectionAllowed="1" includeNewItemsInFilter="0""#);
            }
            xml.push_str(&format!(
                r#"><items count="{}">"#,
                n + usize::from(field.subtotal)
            ));
            for i in 0..n {
                let hidden = if column.hidden.contains(&i) && !single {
                    r#" h="1""#
                } else {
                    ""
                };
                xml.push_str(&format!(r#"<item x="{i}"{hidden}/>"#));
            }
            if field.subtotal {
                xml.push_str(r#"<item t="default"/>"#);
            }
            xml.push_str("</items></pivotField>");
        } else {
            xml.push_str("/>");
        }
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    xml.push_str("</pivotFields>");
    Ok(())
}

fn axis(
    xml: &mut String,
    axis: &str,
    fields: &[PivotField],
    items: &[AxisItem],
    maps: &Fields<'_>,
    measures: usize,
) -> Result<()> {
    let count = fields.len() + usize::from(measures > 1);
    if count > 0 {
        xml.push_str(&format!(r#"<{axis}Fields count="{count}">"#));
        for f in fields {
            let id = maps.find(f)?;
            xml.push_str(&format!(r#"<field x="{id}"/>"#));
        }
        if measures > 1 {
            xml.push_str(r#"<field x="-2"/>"#);
        }
        xml.push_str(&format!("</{axis}Fields>"));
    }
    if items.is_empty() {
        return Ok(());
    }
    xml.push_str(&format!(
        r#"<{axis}Items count="{}">"#,
        items.len() * measures.max(1)
    ));
    for item in items {
        let kind = match item.kind {
            ItemKind::Detail | ItemKind::Heading => "",
            ItemKind::Subtotal => r#" t="default""#,
            // Only reports in the layout of Excel have chosen subtotals.
            ItemKind::Across => return Err(Error::Unrepresentable),
            ItemKind::GrandTotal => r#" t="grand""#,
        };
        for measure in 0..measures.max(1) {
            xml.push_str(&format!(r#"<i{kind} i="{measure}">"#));
            for (key, field) in item.path.iter().zip(fields) {
                let index = maps
                    .keys(maps.find(field)?)
                    .indexes
                    .get(key)
                    .ok_or(Error::Unrepresentable)?;
                xml.push_str(&format!(r#"<x v="{index}"/>"#));
            }
            if measures > 1 {
                xml.push_str(&format!(r#"<x v="{measure}"/>"#));
            } else if item.path.is_empty() {
                xml.push_str("<x/>");
            }
            xml.push_str("</i>");
            if xml.len() > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
        }
    }
    xml.push_str(&format!("</{axis}Items>"));
    Ok(())
}

pub(super) fn definition(
    class: Conformance,
    pivot: &PivotTable,
    report: &Report,
    maps: &Fields<'_>,
    id: u32,
) -> Result<String> {
    let spec = &pivot.layout;
    let ns = class.sheet();
    let title = name(&spec.name)?;
    let caption = spec
        .values
        .first()
        .map(|v| name(&v.caption))
        .transpose()?
        .unwrap_or_else(|| title.clone());
    let row = u8::from(spec.column_grand_totals);
    let col = u8::from(spec.row_grand_totals);
    let mut xml = format!(
        r#"<pivotTableDefinition xmlns="{ns}" name="{title}" cacheId="{id}" dataCaption="{caption}" rowGrandTotals="{row}" colGrandTotals="{col}" compact="0" compactData="0""#
    );
    if let Some(grand) = &spec.grand_total_caption {
        xml.push_str(&format!(r#" grandTotalCaption="{}""#, name(grand)?));
    }
    let mut body = pivot.output;
    let pages = spec.pages.len() as u32;
    let above = spec.filter_rows();
    body.first_row += above;
    body.column_count = pivot.body_columns;
    body.row_count = body
        .row_count
        .checked_sub(above)
        .ok_or(Error::Unrepresentable)?;
    if pages > 0 && !spec.close {
        xml.push_str(r#" pageWrap="0""#);
    }
    let region = pair(body);
    let first = report.first_data_row - above;
    let left = report.first_data_column;
    xml.push_str(&format!(r#"><location ref="{region}" firstHeaderRow="1" firstDataRow="{first}" firstDataCol="{left}""#));
    if pages > 0 {
        xml.push_str(&format!(r#" rowPageCount="{pages}" colPageCount="1""#));
    }
    xml.push_str("/>");
    pivot_fields(&mut xml, spec, maps)?;
    axis(&mut xml, "row", &spec.rows, &report.rows, maps, 1)?;
    axis(
        &mut xml,
        "col",
        &spec.columns,
        &report.columns,
        maps,
        spec.values.len(),
    )?;
    if pages > 0 {
        xml.push_str(&format!(r#"<pageFields count="{pages}">"#));
        for field in &spec.pages {
            let slot = maps.find(field)?;
            xml.push_str(&format!(r#"<pageField fld="{slot}" hier="-1""#));
            if let Some(index) = page(&maps.slots[slot], maps.keys(slot).values.len()) {
                xml.push_str(&format!(r#" item="{index}""#));
            }
            xml.push_str("/>");
        }
        xml.push_str("</pageFields>");
    }
    if !spec.values.is_empty() {
        xml.push_str(&format!(r#"<dataFields count="{}">"#, spec.values.len()));
        for value in &spec.values {
            let n = name(&value.caption)?;
            let f = layout::name(value.function);
            xml.push_str(&format!(
                r#"<dataField name="{n}" fld="{}" subtotal="{f}"/>"#,
                value.field
            ));
        }
        xml.push_str("</dataFields>");
    }
    filters::write(&mut xml, pivot, maps, None)?;
    xml.push_str("</pivotTableDefinition>");
    Ok(xml)
}
