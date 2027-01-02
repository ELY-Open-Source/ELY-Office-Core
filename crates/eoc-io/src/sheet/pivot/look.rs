//! ISO/IEC 29500-1 §18.10.1. The shape of a report and its style, which Excel also shows for reports
//! that have no layout here.
use eoc_model::{PivotLabels, PivotLine, PivotLineKind, PivotLook};
use roxmltree::Node;

use super::{area, child, children, excel, flag, number};
use crate::{Error, Result};

fn amount(node: Node<'_, '_>, key: &str) -> Result<u32> {
    node.attribute(key).map_or(Ok(0), number)
}

/// The rows or columns of the values. A list of another length is filled up with plain details.
pub(super) fn lines(
    node: Node<'_, '_>,
    name: &'static str,
    count: u32,
    budget: &mut usize,
) -> Result<Vec<PivotLine>> {
    *budget = budget
        .checked_sub(count as usize * size_of::<PivotLine>())
        .ok_or(Error::Limit)?;
    let mut lines = Vec::new();
    lines
        .try_reserve_exact(count as usize)
        .map_err(|_| Error::Limit)?;
    if let Some(list) = child(node, name)? {
        for item in children(list, "i").take(count as usize) {
            lines.push(PivotLine {
                kind: match item.attribute("t") {
                    None | Some("data") => PivotLineKind::Data,
                    Some("grand") => PivotLineKind::Grand,
                    Some("blank") => PivotLineKind::Blank,
                    Some(_) => PivotLineKind::Subtotal,
                },
                level: amount(item, "r")?,
                fields: children(item, "x").count() as u32,
            });
        }
    }
    lines.resize(count as usize, PivotLine::default());
    Ok(lines)
}

/// The fields of an axis. A negative number stands for the values.
pub(super) fn fields(node: Node<'_, '_>, name: &'static str) -> Result<Vec<Option<usize>>> {
    let Some(list) = child(node, name)? else {
        return Ok(Vec::new());
    };
    children(list, "field")
        .map(|field| {
            let index = field.attribute("x").ok_or(Error::InvalidXml)?;
            let index = index.parse::<i64>().map_err(|_| Error::InvalidXml)?;
            Ok(usize::try_from(index).ok())
        })
        .collect()
}

/// None for a report without a style.
pub(super) fn read(node: Node<'_, '_>, budget: &mut usize) -> Result<Option<PivotLook>> {
    let Some(info) = child(node, "pivotTableStyleInfo")? else {
        return Ok(None);
    };
    let Some(style) = info.attribute("name") else {
        return Ok(None);
    };
    let place = child(node, "location")?.ok_or(Error::InvalidXml)?;
    let (rows, columns) = area(place.attribute("ref").ok_or(Error::InvalidXml)?)?;
    let header_rows = amount(place, "firstDataRow")?;
    let label_columns = amount(place, "firstDataCol")?;
    let (Some(height), Some(width)) = (
        (rows.end - rows.start).checked_sub(header_rows),
        (columns.end - columns.start).checked_sub(label_columns),
    ) else {
        return Ok(None);
    };
    let known: Vec<_> = child(node, "pivotFields")?
        .map(|list| children(list, "pivotField").collect())
        .unwrap_or_default();
    let mut column = 0;
    let mut row_fields = Vec::new();
    for index in fields(node, "rowFields")? {
        let field: Option<&Node<'_, '_>> = index.and_then(|index| known.get(index));
        let on = |key| match field {
            Some(field) => flag(*field, key).map(|value| value.unwrap_or(true)),
            None => Ok(true),
        };
        let (outline, compact) = (on("outline")?, on("compact")?);
        row_fields.push(PivotLabels {
            column: column.min(label_columns.saturating_sub(1)),
            tabular: !outline,
        });
        // Only the labels of a compact field share their column with the next one.
        column += u32::from(!outline || !compact);
    }
    let on = |key| flag(info, key).map(|value| value.unwrap_or(false));
    let pages = child(node, "pageFields")?;
    let pages = pages.map_or(0, |list| children(list, "pageField").count() as u32);
    let size = (
        amount(place, "rowPageCount")?,
        amount(place, "colPageCount")?,
    );
    let across = flag(node, "pageOverThenDown")? == Some(true);
    Ok(Some(PivotLook {
        style: style.into(),
        first: (rows.start, columns.start),
        // Other programs leave no empty row below the page fields.
        page_rows: if excel(node) { size.0 } else { 0 },
        page_columns: PivotLook::page_heights(if excel(node) { pages } else { 0 }, size, across),
        heading_row: amount(place, "firstHeaderRow")?,
        header_rows,
        label_columns,
        rows: lines(node, "rowItems", height, budget)?,
        columns: lines(node, "colItems", width, budget)?,
        row_fields,
        column_fields: fields(node, "colFields")?.len() as u32,
        row_headers: on("showRowHeaders")?,
        column_headers: on("showColHeaders")?,
        row_stripes: on("showRowStripes")?,
        column_stripes: on("showColStripes")?,
    }))
}
