use std::collections::BTreeMap;

use eoc_model::Table;
use roxmltree::Node;

use super::strings::{Shared, editable_value, encode};
use super::{COLUMNS, ROWS, area, cells, child, children, root, rows};
use crate::xml::{Edits, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

type Changes<'a> = BTreeMap<(u32, u32), Option<&'a str>>;

fn changes<'a>(old: &Table, new: &'a Table) -> Result<Changes<'a>> {
    if new.rows() != ROWS || new.columns() != COLUMNS {
        return Err(Error::Unrepresentable);
    }
    let mut changes = BTreeMap::new();
    for ((row, col), cell) in new.cells() {
        if cell.row_span != 1 || cell.column_span != 1 || cell.style.is_some() {
            return Err(Error::Unrepresentable);
        }
        if old.cell(row, col) != Some(cell) {
            changes.insert((row, col), Some(cell.text.as_str()));
        }
    }
    for (key, _) in old.cells() {
        if new.cell(key.0, key.1).is_none() {
            changes.insert(key, None);
        }
    }
    Ok(changes)
}

pub(crate) fn reference(row: u32, column: u32) -> String {
    let mut value = column + 1;
    let mut letters = String::new();
    while value > 0 {
        value -= 1;
        letters.insert(0, char::from(b'A' + (value % 26) as u8));
        value /= 26;
    }
    format!("{letters}{}", row + 1)
}

pub(super) fn check_range<T>(
    changes: &BTreeMap<(u32, u32), T>,
    range: &str,
    allow_anchor: bool,
) -> Result<()> {
    let (rows, columns) = area(range)?;
    let start = (rows.start, columns.start);
    let end = (rows.end - 1, columns.end - 1);
    for (&key, _) in changes.range(start..=end) {
        if (start.1..=end.1).contains(&key.1) && (!allow_anchor || key != start) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn dimension(table: &Table) -> String {
    let mut top = ROWS;
    let mut left = COLUMNS;
    let mut bottom = 0;
    let mut right = 0;
    for ((row, col), _) in table.cells() {
        top = top.min(row);
        left = left.min(col);
        bottom = bottom.max(row);
        right = right.max(col);
    }
    if top == ROWS {
        "A1".into()
    } else if (top, left) == (bottom, right) {
        reference(top, left)
    } else {
        format!("{}:{}", reference(top, left), reference(bottom, right))
    }
}

pub(super) fn insert_attr(edits: &mut Edits, node: Node<'_, '_>, attr: String) -> Result<()> {
    let range = node.range();
    let source = &node.document().input_text()[range.clone()];
    let at = range.start
        + source
            .find([' ', '\t', '\r', '\n', '>', '/'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(at..at, attr);
    Ok(())
}

fn inline(ns: &str, value: &str) -> Result<String> {
    let text = encode(value)?;
    Ok(format!(r#"<is xmlns="{ns}"><t>{text}</t></is>"#))
}

fn replace_cell(
    edits: &mut Edits,
    cell: Node<'_, '_>,
    new: Option<&str>,
    ns: &str,
    shared: &[Shared<'_, '_>],
) -> Result<bool> {
    let old = editable_value(cell, shared)?;
    let kind = cell.attribute("t").unwrap_or("n");
    let Some(text) = new else {
        if cell
            .attributes()
            .any(|a| a.namespace().is_some() || !matches!(a.name(), "r" | "t"))
            || crate::xml::children(cell).any(|n| {
                n.parent() != Some(cell)
                    || (Some(n) != old
                        && !(n.is_text() && n.text().is_some_and(|v| v.trim().is_empty())))
            })
        {
            return Err(Error::Unrepresentable);
        }
        edits.replace(cell.range(), String::new());
        return Ok(matches!(kind, "s" | "inlineStr" | "str"));
    };
    if let Some(v) = old
        && ((kind == "n" && text.parse::<f64>().is_ok_and(f64::is_finite))
            || (kind == "b" && matches!(text, "0" | "1")))
    {
        edits.set_inner(v, encode(text)?)?;
        return Ok(false);
    }
    if kind == "inlineStr"
        && let Some(item) = old
        && let Some(t) = child(item, "t")?
    {
        if let Some(attr) = t.attribute_node(("http://www.w3.org/XML/1998/namespace", "space"))
            && attr.value() == "default"
            && text.trim() != text
        {
            edits.replace(attr.range(), r#"xml:space="preserve""#.into());
        }
        edits.set_inner(t, encode(text)?)?;
        return Ok(false);
    }
    if kind != "inlineStr" {
        if let Some(attr) = cell.attribute_node("t") {
            edits.replace(attr.range(), r#"t="inlineStr""#.into());
        } else {
            insert_attr(edits, cell, r#" t="inlineStr""#.into())?;
        }
    }
    let value = inline(ns, text)?;
    if let Some(v) = old {
        edits.replace(v.range(), value);
    } else if let Some(first) = crate::xml::children(cell).find(Node::is_element) {
        let pos = first.range().start;
        edits.replace(pos..pos, value);
    } else {
        edits.append(cell, value)?;
    }
    Ok(!matches!(kind, "inlineStr" | "str") || old.is_none())
}

fn append(target: &mut String, text: &str) -> Result<()> {
    if text.len() > MAX_EXPANDED_BYTES - target.len() {
        return Err(Error::Limit);
    }
    target.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    target.push_str(text);
    Ok(())
}

fn new_cells(changes: &mut Changes<'_>, ns: &str, row: u32, stop: u32) -> Result<String> {
    let mut cells = String::new();
    while let Some((&(r, col), _)) = changes.first_key_value()
        && r == row
        && col < stop
    {
        let Some((_, Some(text))) = changes.pop_first() else {
            return Err(Error::Unrepresentable);
        };
        let addr = reference(row, col);
        let value = inline(ns, text)?;
        append(
            &mut cells,
            &format!(r#"<c xmlns="{ns}" r="{addr}" t="inlineStr">{value}</c>"#),
        )?;
    }
    Ok(cells)
}

fn new_rows(changes: &mut Changes<'_>, ns: &str, stop: u32) -> Result<String> {
    let mut rows = String::new();
    while let Some((&(row, _), _)) = changes.first_key_value()
        && row < stop
    {
        let n = row + 1;
        append(&mut rows, &format!(r#"<row xmlns="{ns}" r="{n}">"#))?;
        append(&mut rows, &new_cells(changes, ns, row, COLUMNS)?)?;
        append(&mut rows, "</row>")?;
    }
    Ok(rows)
}

fn update_row(
    edits: &mut Edits,
    row: Node<'_, '_>,
    r: u32,
    ns: &str,
    changes: &mut Changes<'_>,
    shared: &[Shared<'_, '_>],
) -> Result<bool> {
    let mut counts_changed = false;
    let mut deleted = false;
    if !row.has_attribute("r") {
        insert_attr(edits, row, format!(r#" r="{}""#, r + 1))?;
    }
    for item in cells(row, r) {
        let (c, cell) = item?;
        let inserted = new_cells(changes, ns, r, c)?;
        if !inserted.is_empty() {
            let pos = cell.range().start;
            edits.replace(pos..pos, inserted);
            counts_changed = true;
        }
        let changed = changes.remove(&(r, c));
        if deleted && changed != Some(None) && !cell.has_attribute("r") {
            insert_attr(edits, cell, format!(r#" r="{}""#, reference(r, c)))?;
        }
        deleted = changed == Some(None);
        if let Some(text) = changed {
            counts_changed |= replace_cell(edits, cell, text, ns, shared)?;
        }
    }
    let inserted = new_cells(changes, ns, r, COLUMNS)?;
    if !inserted.is_empty() {
        if let Some(ext) = child(row, "extLst")? {
            let pos = ext.range().start;
            edits.replace(pos..pos, inserted);
        } else {
            edits.append(row, inserted)?;
        }
        counts_changed = true;
    }
    Ok(counts_changed)
}

pub(super) fn table(
    source: &str,
    ns: &str,
    old: &Table,
    new: &Table,
    shared: &[Shared<'_, '_>],
) -> Result<(String, bool)> {
    let mut changes = changes(old, new)?;
    let doc = parse(source)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    if let Some(merges) = child(sheet, "mergeCells")? {
        for area in children(merges, "mergeCell") {
            check_range(
                &changes,
                area.attribute("ref").ok_or(Error::InvalidXml)?,
                true,
            )?;
        }
    }
    for f in data
        .descendants()
        .filter(|n| n.has_tag_name((ns, "f")) && crate::xml::selected(*n))
    {
        if let Some(range) = f.attribute("ref") {
            check_range(&changes, range, false)?;
        }
    }
    let mut edits = Edits::default();
    let structural = changes
        .iter()
        .any(|(&(r, c), value)| value.is_none() || old.cell(r, c).is_none());
    if structural && let Some(dim) = child(sheet, "dimension")? {
        let attr = dim.attribute_node("ref").ok_or(Error::InvalidXml)?;
        edits.replace(attr.range(), format!(r#"ref="{}""#, dimension(new)));
    }
    let mut counts_changed = false;
    for item in rows(data) {
        let (r, row) = item?;
        if structural && let Some(spans) = row.attribute_node("spans") {
            edits.replace(spans.range(), String::new());
        }
        let inserted = new_rows(&mut changes, ns, r)?;
        if !inserted.is_empty() {
            let pos = row.range().start;
            edits.replace(pos..pos, inserted);
            counts_changed = true;
        }
        if changes
            .first_key_value()
            .is_some_and(|(&(index, _), _)| index == r)
        {
            counts_changed |= update_row(&mut edits, row, r, ns, &mut changes, shared)?;
        }
    }
    let inserted = new_rows(&mut changes, ns, ROWS)?;
    if !inserted.is_empty() {
        edits.append(data, inserted)?;
        counts_changed = true;
    }
    Ok((edits.apply(source)?, counts_changed))
}
