use roxmltree::Node;

use super::look::Extent;
use crate::word::sections::{measure, one};
use crate::{Error, MAX_EXPANDED_BYTES, Result, xml};

pub(super) fn span(pr: Option<Node<'_, '_>>, w: &str) -> Result<u32> {
    let Some(pr) = pr else { return Ok(1) };
    let Some(node) = one(pr, w, "gridSpan")? else {
        return Ok(1);
    };
    let count: u32 = node
        .attribute((w, "val"))
        .ok_or(Error::InvalidPackage)?
        .trim_ascii()
        .parse()
        .map_err(|_| Error::InvalidPackage)?;
    if count == 0 {
        return Err(Error::InvalidPackage);
    }
    Ok(count)
}

/// Grid columns without a cell before the first or after the last cell of a row.
pub(super) fn skipped(row: Node<'_, '_>, w: &str, key: &str) -> Result<u32> {
    let pr = one(row, w, "trPr")?;
    let Some(node) = pr.map(|pr| one(pr, w, key)).transpose()?.flatten() else {
        return Ok(0);
    };
    let value = node.attribute((w, "val")).ok_or(Error::InvalidPackage)?;
    value
        .trim_ascii()
        .parse()
        .map_err(|_| Error::InvalidPackage)
}

/// Columns at the start of the grid in which no row has a cell. Word leaves them out.
pub(super) fn lead(table: Node<'_, '_>, w: &'static str) -> Result<u32> {
    let mut lead = None;
    for row in super::rows(table, w) {
        let before = skipped(row, w, "gridBefore")?;
        lead = Some(lead.map_or(before, |old: u32| old.min(before)));
    }
    Ok(lead.unwrap_or(0))
}

/// The cells of a row with their columns, counted without the first ones of the grid.
pub(super) fn extents<'a, 'i>(
    row: Node<'a, 'i>,
    w: &'static str,
    lead: u32,
) -> Result<Vec<(Node<'a, 'i>, Extent)>> {
    let before = skipped(row, w, "gridBefore")?;
    let mut start = before.checked_sub(lead).ok_or(Error::InvalidPackage)?;
    let mut cells = Vec::new();
    for cell in super::cells(row, w) {
        let span = span(one(cell, w, "tcPr")?, w)?;
        let end = start.checked_add(span).ok_or(Error::Limit)?;
        let place = Extent {
            start,
            end,
            first: cells.is_empty(),
            last: false,
        };
        cells.push((cell, place));
        start = end;
    }
    if let Some((_, place)) = cells.last_mut() {
        place.last = true;
    }
    Ok(cells)
}

pub(super) fn read(
    node: Node<'_, '_>,
    w: &str,
    (lead, columns): (u32, u32),
    remaining: &mut usize,
) -> Result<Vec<u32>> {
    let Some(grid) = one(node, w, "tblGrid")? else {
        return Ok(Vec::new());
    };
    let mut widths = Vec::new();
    let tracks = xml::children(grid).filter(|n| n.has_tag_name((w, "gridCol")));
    let tracks = tracks.skip(lead as usize).take(columns as usize);
    for (i, column) in tracks.enumerate() {
        let value = measure(column.attribute((w, "w")), 0u32)?;
        if value != 0 {
            if widths.is_empty() {
                let count = columns as usize;
                *remaining = remaining
                    .checked_sub(count * size_of::<u32>())
                    .ok_or(Error::Limit)?;
                widths.try_reserve_exact(count).map_err(|_| Error::Limit)?;
                widths.resize(count, 0);
            }
            widths[i] = value;
        }
    }
    Ok(widths)
}

pub(super) fn render(widths: &[u32], columns: u32, w: &str) -> Result<String> {
    let mut result = format!(r#"<w:tblGrid xmlns:w="{w}">"#);
    for index in 0..columns {
        let width = widths.get(index as usize).copied().unwrap_or_default();
        if width == 0 {
            result.push_str("<w:gridCol/>");
        } else {
            result.push_str(&format!(r#"<w:gridCol w:w="{width}"/>"#));
        }
        if result.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    result.push_str("</w:tblGrid>");
    Ok(result)
}
