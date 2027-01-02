use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use eoc_model::{Chart, ChartData, ChartKind};
use roxmltree::Node;

use super::{single, write::Xml};
use crate::odf::{OFFICE, TABLE, TEXT, paragraph, read_text, sheet::extent};
use crate::sheet::{COLUMNS, ROWS};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(super) const COLUMN_REPEAT: &str = "number-columns-repeated";
pub(super) const ROW_REPEAT: &str = "number-rows-repeated";

fn string(out: &mut Xml, value: Option<&str>) -> Result<()> {
    let Some(text) = value else {
        return out.push("<table:table-cell/>");
    };
    out.push(r#"<table:table-cell office:value-type="string">"#)?;
    out.push(&paragraph(text)?)?;
    out.push("</table:table-cell>")
}

fn number(out: &mut Xml, value: Option<f64>) -> Result<()> {
    let Some(n) = value else {
        return out.push("<table:table-cell/>");
    };
    out.push(&format!(
        r#"<table:table-cell office:value-type="float" office:value="{n}"><text:p>{n}</text:p></table:table-cell>"#
    ))
}

enum Domain<'a> {
    Names(&'a [Option<String>]),
    Places(&'a [Option<f64>]),
}

// Category and scatter domains precede the series. A shared domain occupies one column.
pub(super) fn write(out: &mut Xml, chart: &Chart, data: &ChartData) -> Result<()> {
    let mut seen = HashSet::new();
    let mut domains = Vec::new();
    for (series, column) in chart.series.iter().zip(&data.series) {
        let places = column.category_numbers.as_deref();
        let places = places.filter(|_| series.kind == ChartKind::Scatter);
        if let Some(range) = series.categories
            && seen.insert((range, places.is_some()))
        {
            let names = column.categories.as_deref().ok_or(Error::Unrepresentable)?;
            domains.push(places.map_or(Domain::Names(names), Domain::Places));
        }
    }
    let n = data.series.len();
    let k = domains.len();
    let rows = data
        .series
        .iter()
        .map(|s| s.values.len())
        .max()
        .ok_or(Error::Unrepresentable)?;
    if k + n > COLUMNS as usize
        || rows >= ROWS as usize
        || (k + n)
            .checked_mul(rows)
            .is_none_or(|size| size > 4_194_304)
    {
        return Err(Error::Limit);
    }
    out.push(r#"<table:table table:name="local-table">"#)?;
    if k > 0 {
        out.push(&format!(
            r#"<table:table-header-columns><table:table-column table:number-columns-repeated="{k}"/></table:table-header-columns>"#
        ))?;
    }
    out.push(&format!(
        r#"<table:table-columns><table:table-column table:number-columns-repeated="{n}"/></table:table-columns>"#
    ))?;
    out.push("<table:table-header-rows><table:table-row>")?;
    if k > 0 {
        out.push(&format!(
            r#"<table:table-cell table:number-columns-repeated="{k}"/>"#
        ))?;
    }
    for column in &data.series {
        string(out, Some(&column.name))?;
    }
    out.push("</table:table-row></table:table-header-rows><table:table-rows>")?;
    for row in 0..rows {
        out.push("<table:table-row>")?;
        for domain in &domains {
            match domain {
                Domain::Names(names) => string(out, names.get(row).and_then(Option::as_deref))?,
                Domain::Places(places) => number(out, places.get(row).copied().flatten())?,
            }
        }
        for column in &data.series {
            number(out, column.values.get(row).copied().flatten())?;
        }
        out.push("</table:table-row>")?;
    }
    out.push("</table:table-rows></table:table>")
}

fn name(cell: Node<'_, '_>, limit: usize) -> Result<String> {
    if cell.has_attribute((TABLE, "formula")) {
        return Err(Error::Unsupported);
    }
    if let Some(value) = cell.attribute((OFFICE, "string-value")) {
        return if value.len() <= limit {
            Ok(value.to_owned())
        } else {
            Err(Error::Limit)
        };
    }
    if let Some(p) = single(cell, TEXT, "p")? {
        return read_text(p, limit);
    }
    let value = cell
        .attribute((OFFICE, "value"))
        .or_else(|| cell.attribute((OFFICE, "boolean-value")))
        .or_else(|| cell.attribute((OFFICE, "date-value")))
        .unwrap_or_default();
    if value.len() > limit {
        return Err(Error::Limit);
    }
    Ok(value.to_owned())
}

pub(super) fn cells<'a, 'i>(row: Node<'a, 'i>) -> Result<Vec<(Range<u32>, Node<'a, 'i>)>> {
    let mut next = 0;
    let mut result = Vec::new();
    for cell in row.children().filter(Node::is_element) {
        if !cell.has_tag_name((TABLE, "table-cell"))
            && !cell.has_tag_name((TABLE, "covered-table-cell"))
        {
            return Err(Error::Unsupported);
        }
        result.push((extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?, cell));
    }
    Ok(result)
}

type Targets = BTreeMap<(u32, u32), Vec<usize>>;

fn targets(
    chart: &Chart,
    table: Node<'_, '_>,
    local: bool,
    first_row_labels: bool,
) -> Result<Targets> {
    let mut skip = 0;
    let columns = single(table, TABLE, "table-header-columns")?;
    if let Some(header) = columns {
        for col in header
            .children()
            .filter(|n| n.has_tag_name((TABLE, "table-column")))
        {
            extent(col, COLUMN_REPEAT, &mut skip, COLUMNS)?;
        }
    }
    let header = single(table, TABLE, "table-header-rows")?;
    if let Some(header) = header {
        let row = single(header, TABLE, "table-row")?.ok_or(Error::InvalidXml)?;
        if columns.is_none() {
            let width = cells(row)?.last().map_or(0, |(range, _)| range.end);
            skip = width.saturating_sub(chart.series.len() as u32);
        }
    }
    let mut targets = Targets::new();
    for (index, series) in chart.series.iter().enumerate() {
        let key = if local && let Some(addr) = series.name_cell {
            (addr.row, addr.column)
        } else if header.is_some() || first_row_labels {
            (0, skip + index as u32)
        } else {
            continue;
        };
        targets.entry(key).or_default().push(index);
    }
    Ok(targets)
}

// Resolve only requested cells, without expanding arbitrary row or column repeats.
pub(super) fn names(
    chart: &mut Chart,
    table: Node<'_, '_>,
    local: bool,
    first_row_labels: bool,
    budget: &mut usize,
) -> Result<()> {
    let targets = targets(chart, table, local, first_row_labels)?;
    let mut next = 0;
    for row in table
        .descendants()
        .filter(|n| n.has_tag_name((TABLE, "table-row")))
    {
        if !row.parent().is_some_and(|p| {
            p == table
                || (p.parent() == Some(table)
                    && (p.has_tag_name((TABLE, "table-header-rows"))
                        || p.has_tag_name((TABLE, "table-rows"))))
        }) {
            return Err(Error::Unsupported);
        }
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let cols = cells(row)?;
        for (&(_, column), group) in targets.range((rows.start, 0)..(rows.end, 0)) {
            let index = cols.partition_point(|(range, _)| range.end <= column);
            if let Some((_, cell)) = cols.get(index) {
                let value = name(*cell, (*budget / group.len()).min(MAX_EXPANDED_BYTES))?;
                for &series in group {
                    *budget = budget.checked_sub(value.len()).ok_or(Error::Limit)?;
                    chart.series[series].name.clone_from(&value);
                }
            }
        }
    }
    Ok(())
}
