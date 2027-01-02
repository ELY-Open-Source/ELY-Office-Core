use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Model, ObjectId, Table};
use roxmltree::Node;

use super::{
    COLUMN_REPEAT, COLUMNS, OFFICE, ROW_GROUPS, ROW_REPEAT, ROWS, TABLE, TEXT, axis, cache, cells,
    column_count, convert, extent, grid, positive, protected, text, typed,
};
use crate::xml::Edits;
use crate::{Error, MAX_EXPANDED_BYTES, Result};

const HEIGHT: &str = "number-rows-spanned";
const WIDTH: &str = "number-columns-spanned";

const MATRIX: [&str; 2] = [
    "number-matrix-rows-spanned",
    "number-matrix-columns-spanned",
];

/// A matrix of one cell is a formula like any other.
pub(super) fn ordinary(cell: Node<'_, '_>) -> bool {
    (cell.has_attribute((TABLE, HEIGHT)) || cell.has_attribute((TABLE, WIDTH)))
        && MATRIX.iter().all(|&name| {
            cell.attribute((TABLE, name))
                .is_none_or(|count| count == "1")
        })
}

type Corners = BTreeMap<(u32, u32), i64>;

fn rectangle(edges: &mut Corners, rows: Range<u32>, cols: Range<u32>, sign: i64) -> Result<()> {
    for (row, y) in [(rows.start, sign), (rows.end, -sign)] {
        for (column, change) in [(cols.start, y), (cols.end, -y)] {
            let key = (row, column);
            let value = edges.entry(key).or_default();
            *value += change;
            if *value == 0 {
                edges.remove(&key);
            }
        }
    }
    if edges.len() > MAX_EXPANDED_BYTES / size_of::<((u32, u32), i64)>() {
        return Err(Error::Limit);
    }
    Ok(())
}

// Compare the signed rectangle corners, including repeated blank rows, without expanding the grid.
pub(crate) fn complete(sheet: Node<'_, '_>) -> Result<bool> {
    let mut edges = Corners::new();
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut column = 0;
        for node in cells(row) {
            let cols = extent(node, COLUMN_REPEAT, &mut column, COLUMNS)?;
            if node.has_tag_name((TABLE, "covered-table-cell")) {
                if node.attributes().any(|a| {
                    a.namespace() != Some(TABLE)
                        || !matches!(a.name(), COLUMN_REPEAT | "style-name")
                }) || node
                    .children()
                    .any(|n| !n.is_text() || !n.text().unwrap_or_default().trim().is_empty())
                {
                    return Ok(false);
                }
                rectangle(&mut edges, rows.clone(), cols, -1)?;
            } else if node.has_attribute((TABLE, HEIGHT)) || node.has_attribute((TABLE, WIDTH)) {
                if !ordinary(node)
                    || node.has_attribute((TABLE, "formula"))
                        && (!cache::eligible(node, true)? || typed::formula(node).is_none())
                {
                    return Ok(false);
                }
                let height = positive(node, HEIGHT)?;
                let width = positive(node, WIDTH)?;
                if height > 1 && rows.len() > 1 || width > 1 && cols.len() > 1 {
                    return Ok(false);
                }
                let bottom = (rows.end - 1)
                    .checked_add(height)
                    .filter(|&v| v <= ROWS)
                    .ok_or(Error::Limit)?;
                let right = (cols.end - 1)
                    .checked_add(width)
                    .filter(|&v| v <= COLUMNS)
                    .ok_or(Error::Limit)?;
                rectangle(&mut edges, rows.start..bottom, cols.start..right, 1)?;
                rectangle(&mut edges, rows.clone(), cols, -1)?;
            }
        }
    }
    Ok(edges.is_empty())
}

fn spans(table: &Table) -> impl Iterator<Item = ((u32, u32), u32, u32)> + '_ {
    table
        .cells()
        .filter(|(_, c)| c.row_span > 1 || c.column_span > 1)
        .map(|(key, c)| (key, c.row_span, c.column_span))
}

pub(super) fn same(old: &Table, new: &Table) -> bool {
    spans(old).eq(spans(new))
}

fn whitespace(node: Node<'_, '_>) -> bool {
    node.is_text() && node.text().is_some_and(|s| s.trim().is_empty())
}

fn plain(cell: Node<'_, '_>) -> Result<bool> {
    if !cell.has_tag_name((TABLE, "table-cell"))
        && !cell.has_tag_name((TABLE, "covered-table-cell"))
    {
        return Ok(false);
    }
    if cell.attributes().any(|a| match a.namespace() {
        Some(TABLE) => {
            !matches!(
                a.name(),
                COLUMN_REPEAT | HEIGHT | WIDTH | "style-name" | "formula"
            ) && !(MATRIX.contains(&a.name()) && a.value() == "1")
        }
        Some(OFFICE) => !matches!(
            a.name(),
            "value-type" | "string-value" | "value" | "boolean-value" | "error"
        ),
        _ => true,
    }) {
        return Ok(false);
    }
    if cell.has_tag_name((TABLE, "covered-table-cell")) {
        return Ok(true);
    }
    if !(typed::scalar(cell) || cache::eligible(cell, true)? && typed::formula(cell).is_some()) {
        return Ok(false);
    }
    let mut paragraph = None;
    for p in cell.children().filter(|&n| !whitespace(n)) {
        if !p.has_tag_name((TEXT, "p"))
            || paragraph.replace(p).is_some()
            || p.attributes().len() != 0
            || !p.children().all(text::plain)
        {
            return Ok(false);
        }
    }
    if let Some(p) = paragraph
        && let Some(attr) = cell
            .attributes()
            .find(|attr| attr.namespace() == Some(OFFICE) && attr.name() != "value-type")
    {
        let displayed = text::read(p, MAX_EXPANDED_BYTES)?;
        if displayed != attr.value()
            && typed::projection(cell, attr.value()) != Some(displayed.as_str())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

// A change of coverage needs a new row run. Refuse to reconstruct rows carrying other semantics.
pub(super) fn replace(
    sheet: Node<'_, '_>,
    table: &Table,
    remaining: &mut usize,
    edits: &mut Edits,
    source: (&Model, ObjectId),
) -> Result<()> {
    if table.rows() != ROWS || table.columns() != COLUMNS || protected(sheet)? || !complete(sheet)?
    {
        return Err(Error::Unrepresentable);
    }
    let mut rows = Vec::new();
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        if row.attributes().any(|a| {
            a.namespace() != Some(TABLE)
                || !matches!(
                    a.name(),
                    ROW_REPEAT | "style-name" | "default-cell-style-name" | "visibility"
                )
        }) {
            return Err(Error::Unrepresentable);
        }
        for cell in row.children().filter(|&n| !whitespace(n)) {
            if !plain(cell)? {
                return Err(Error::Unrepresentable);
            }
        }
        rows.push(row);
    }
    let mut columns = String::new();
    let existing = column_count(sheet)?;
    let required = table
        .cells()
        .map(|((_, c), cell)| c + cell.column_span)
        .max()
        .unwrap_or(1);
    if required > existing {
        let extra = required - existing;
        columns = format!(
            r#"<table:table-column xmlns:table="{TABLE}" table:number-columns-repeated="{extra}"/>"#
        );
    }
    let mut xml = String::new();
    convert::render_rows(
        &mut xml,
        table,
        remaining,
        Some(source),
        typed::errors(sheet),
        true,
    )?;
    grid::merge::replace(sheet, &rows, columns, xml, edits)
}
