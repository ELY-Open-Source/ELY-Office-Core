use roxmltree::Node;

use super::look::Extent;
use super::{geometry, update};
use crate::word::sections::{measure, one};
use crate::xml::Edits;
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

/// Writes the columns that a row leaves free before its first and after its last cell.
fn leave_free(
    row: Node<'_, '_>,
    layout: eoc_model::RowLayout,
    w: &'static str,
    edits: &mut Edits,
) -> Result<()> {
    let pr = one(row, w, "trPr")?;
    let width = |name| match pr {
        Some(pr) => geometry::width(pr, w, name),
        None => Ok(None),
    };
    let counts = [layout.before, layout.after];
    let old = [
        skipped(row, w, "gridBefore")?,
        skipped(row, w, "gridAfter")?,
    ];
    if (old, [width("wBefore")?, width("wAfter")?]) == (counts, layout.gaps) {
        return Ok(());
    }
    let mut text = String::new();
    for (name, count) in ["gridBefore", "gridAfter"].into_iter().zip(counts) {
        if count > 0 {
            text += &format!(r#"<w:{name} xmlns:w="{w}" w:val="{count}"/>"#);
        }
    }
    for (name, width) in ["wBefore", "wAfter"].into_iter().zip(layout.gaps) {
        text.extend(width.map(|width| geometry::render_width(w, name, width)));
    }
    let Some(pr) = pr else {
        // ECMA-376-1 §17.4.78: the exceptions of the table come first.
        let cell = row.first_element_child().ok_or(Error::InvalidPackage)?;
        let exceptions = one(row, w, "tblPrEx")?;
        let at = exceptions.map_or(cell.range().start, |n| n.range().end);
        edits.replace(at..at, format!(r#"<w:trPr xmlns:w="{w}">{text}</w:trPr>"#));
        return Ok(());
    };
    for name in ["gridBefore", "gridAfter", "wBefore", "wAfter"] {
        if let Some(old) = one(pr, w, name)? {
            edits.replace(old.range(), String::new());
        }
    }
    update::insert_first(pr, text, edits)
}

/// Gives the cells of a table the spans of this grid, after one cell was taken out.
pub(in crate::word) fn regrid(
    node: Node<'_, '_>,
    table: &eoc_model::Table,
    gone: Node<'_, '_>,
    w: &'static str,
    edits: &mut Edits,
) -> Result<()> {
    let layout = table.document_layout();
    for (index, row) in (0..).zip(super::rows(node, w)) {
        let free = layout.and_then(|layout| layout.rows.get(&index));
        leave_free(row, free.copied().unwrap_or_default(), w, edits)?;
        let cells: Vec<_> = super::cells(row, w).filter(|cell| *cell != gone).collect();
        let places = table.row_cells(index);
        if cells.len() != places.len() {
            return Err(Error::Unrepresentable);
        }
        for (cell, (row, column)) in cells.into_iter().zip(places) {
            let wide = table.cell(row, column).map_or(1, |cell| cell.column_span);
            let pr = one(cell, w, "tcPr")?;
            if span(pr, w)? == wide {
                continue;
            }
            let old = pr.map(|pr| one(pr, w, "gridSpan")).transpose()?.flatten();
            let new = match wide {
                1 => String::new(),
                _ => format!(r#"<w:gridSpan xmlns:w="{w}" w:val="{wide}"/>"#),
            };
            match (old, pr) {
                (Some(old), _) => edits.replace(old.range(), new),
                (None, Some(pr)) => {
                    // ECMA-376-1 §17.4.69: the span follows the width.
                    let width = one(pr, w, "tcW")?.or(one(pr, w, "cnfStyle")?);
                    let first = pr.first_child().ok_or(Error::Unrepresentable)?;
                    let at = width.map_or(first.range().start, |n| n.range().end);
                    edits.replace(at..at, new);
                }
                (None, None) => return Err(Error::Unrepresentable),
            }
        }
    }
    let Some(grid) = one(node, w, "tblGrid")? else {
        return Ok(());
    };
    let widths = layout.map_or(&[][..], |layout| &layout.widths);
    let columns = xml::children(grid).filter(|n| n.has_tag_name((w, "gridCol")));
    let columns: Vec<_> = columns.collect();
    let same = columns.len() == table.columns() as usize
        && columns
            .iter()
            .map(|n| measure(n.attribute((w, "w")), 0u32))
            .zip(widths)
            .all(|(old, new)| old.is_ok_and(|old| old == *new));
    if !same {
        edits.replace(grid.range(), render(widths, table.columns(), w)?);
    }
    Ok(())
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
