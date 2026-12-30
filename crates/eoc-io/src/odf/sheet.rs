pub(crate) mod cache;
pub(crate) mod convert;
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Cell, CellAddress, Model, Object, Table};
use roxmltree::{Attribute, Node};

use super::{OFFICE, TABLE, TEXT, text, units};
use crate::sheet::order;
use crate::xml::{Edits, escape};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

mod constraints;
mod structure;
#[cfg(test)]
mod tests;

const ROWS: u32 = 1_048_576;
const COLUMNS: u32 = 16_384;
const ROW_REPEAT: &str = "number-rows-repeated";
const COLUMN_REPEAT: &str = "number-columns-repeated";
const ROW_GROUPS: &[&str] = &["table-rows", "table-header-rows", "table-row-group"];
const COLUMN_GROUPS: &[&str] = &[
    "table-columns",
    "table-header-columns",
    "table-column-group",
];

type RowChanges<'a> = BTreeMap<u32, Option<&'a str>>;
type Changes<'a> = BTreeMap<u32, RowChanges<'a>>;

pub(super) fn blank() -> &'static str {
    concat!(
        r#"<table:table table:name="Sheet1"><table:table-column table:number-columns-repeated="16384"/>"#,
        "<table:table-row><table:table-cell/></table:table-row></table:table>"
    )
}

fn axis<'a, 'i>(
    table: Node<'a, 'i>,
    name: &'static str,
    groups: &'static [&'static str],
) -> impl Iterator<Item = Node<'a, 'i>> {
    table.descendants().filter(move |node| {
        node.has_tag_name((TABLE, name))
            && node
                .ancestors()
                .skip(1)
                .take_while(|n| *n != table)
                .all(|n| {
                    n.tag_name().namespace() == Some(TABLE) && groups.contains(&n.tag_name().name())
                })
    })
}

fn cells<'a, 'i>(row: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    row.children().filter(|n| {
        n.has_tag_name((TABLE, "table-cell")) || n.has_tag_name((TABLE, "covered-table-cell"))
    })
}

pub(crate) fn positive(node: Node<'_, '_>, key: &str) -> Result<u32> {
    let Some(value) = node.attribute((TABLE, key)) else {
        return Ok(1);
    };
    let count = value.trim().parse::<u32>().map_err(|_| Error::InvalidXml)?;
    if count == 0 {
        return Err(Error::InvalidXml);
    }
    Ok(count)
}

pub(crate) fn extent(
    node: Node<'_, '_>,
    key: &str,
    next: &mut u32,
    limit: u32,
) -> Result<Range<u32>> {
    let start = *next;
    *next = start
        .checked_add(positive(node, key)?)
        .filter(|&n| n <= limit)
        .ok_or(Error::Limit)?;
    Ok(start..*next)
}

fn column_count(sheet: Node<'_, '_>) -> Result<u32> {
    let mut columns = 0;
    for col in axis(sheet, "table-column", COLUMN_GROUPS) {
        extent(col, COLUMN_REPEAT, &mut columns, COLUMNS)?;
    }
    Ok(columns)
}

fn append(out: &mut String, value: &str) -> Result<()> {
    if value.len() > MAX_EXPANDED_BYTES - out.len() {
        return Err(Error::Limit);
    }
    out.try_reserve(value.len()).map_err(|_| Error::Limit)?;
    out.push_str(value);
    Ok(())
}

fn append_attribute(out: &mut String, value: &str) -> Result<()> {
    let mut start = 0;
    for (at, ch) in value.match_indices(['\t', '\n']) {
        if at > start {
            append(out, &escape(&value[start..at])?)?;
        }
        append(out, if ch == "\t" { "&#9;" } else { "&#10;" })?;
        start = at + ch.len();
    }
    append(out, &escape(&value[start..])?)
}

fn cell_text<'a>(
    cell: Node<'_, '_>,
    limit: usize,
    fonts: &text::Fonts<'a, '_>,
    ranges: &mut text::FontRanges<'a>,
) -> Result<Option<String>> {
    if cell.has_tag_name((TABLE, "covered-table-cell")) {
        return Ok(None);
    }
    let kind = cell.attribute((OFFICE, "value-type"));
    let key = match kind {
        Some("string") | None => "string-value",
        Some("float" | "percentage" | "currency") => "value",
        Some("boolean") => "boolean-value",
        Some("date") => "date-value",
        Some("time") => "time-value",
        Some("error") => "error",
        Some("void") => return Ok(None),
        _ => return Err(Error::Unsupported),
    };
    if let Some(value) = cell.attribute((OFFICE, key)) {
        if value.len() > limit {
            return Err(Error::Limit);
        }
        fonts.collect(cell, 0, value, ranges)?;
        return Ok(Some(value.to_owned()));
    }
    if key != "string-value" {
        return Err(Error::InvalidXml);
    }
    let mut value = String::new();
    for (index, p) in cell
        .children()
        .filter(|n| n.has_tag_name((TEXT, "p")))
        .enumerate()
    {
        if index != 0 {
            append(&mut value, "\n")?;
        }
        let available = limit.checked_sub(value.len()).ok_or(Error::Limit)?;
        let (line, spans) = text::read_with_ranges(p, available, fonts)?;
        let offset = value.len();
        ranges.try_reserve(spans.len()).map_err(|_| Error::Limit)?;
        for (bytes, name) in spans {
            ranges.push((offset + bytes.start..offset + bytes.end, name));
        }
        append(&mut value, &line)?;
    }
    if value.is_empty() {
        if kind.is_none() {
            return Ok(None);
        }
        if cell
            .descendants()
            .skip(1)
            .filter(Node::is_element)
            .any(|n| !n.has_tag_name((TEXT, "p")) && !n.has_tag_name((TEXT, "span")))
            || cell
                .children()
                .any(|n| n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty()))
        {
            return Err(Error::Unsupported);
        }
    }
    Ok(Some(value))
}

fn charge(
    remaining: &mut usize,
    text: &str,
    spans: &[(Range<usize>, &str)],
    rows: usize,
    cols: usize,
) -> Result<()> {
    let size = spans
        .iter()
        .try_fold(size_of::<Cell>(), |bytes, span| {
            bytes
                .checked_add(size_of_val(span))?
                .checked_add(span.1.len())
        })
        .and_then(|bytes| bytes.checked_add(text.len()))
        .and_then(|bytes| bytes.checked_mul(rows))
        .and_then(|bytes| bytes.checked_mul(cols))
        .ok_or(Error::Limit)?;
    *remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
    Ok(())
}

pub(crate) fn merge_table(parts: &Parts, index: usize) -> Result<Table> {
    let doc = crate::xml::parse(parts.text(super::CONTENT)?)?;
    let root = doc.root_element();
    let body = super::body(root, DocumentApp::Table)?;
    let sheet = units(body, DocumentApp::Table)
        .nth(index)
        .ok_or(Error::InvalidRange)?;
    let fonts = text::Fonts::new(root, None);
    let mut remaining = MAX_EXPANDED_BYTES;
    read_table(sheet, &mut remaining, &fonts, true).map(|(table, _)| table)
}

type DeclaredFonts<'a> = Vec<(Range<u32>, Range<u32>, text::FontRanges<'a>)>;

fn read_table<'a>(
    sheet: Node<'a, '_>,
    remaining: &mut usize,
    fonts: &text::Fonts<'a, '_>,
    merge: bool,
) -> Result<(Table, DeclaredFonts<'a>)> {
    column_count(sheet)?;
    let mut table = Table::new(ROWS, COLUMNS)?;
    let mut declared = Vec::new();
    let mut next_row = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next_row, ROWS)?;
        let mut next_col = 0;
        for node in cells(row) {
            let cols = extent(node, COLUMN_REPEAT, &mut next_col, COLUMNS)?;
            let limit = (*remaining / rows.len() / cols.len()).saturating_sub(size_of::<Cell>());
            let mut spans = Vec::new();
            let kind = node.attribute((OFFICE, "value-type"));
            if merge
                && (node.has_tag_name((TABLE, "covered-table-cell"))
                    || positive(node, "number-rows-spanned")? != 1
                    || positive(node, "number-columns-spanned")? != 1
                    || kind == Some("error")
                    || (node.has_attribute((TABLE, "formula"))
                        && matches!(kind, None | Some("void"))))
            {
                return Err(Error::Unrepresentable);
            }
            let Some(mut value) = cell_text(node, limit, fonts, &mut spans)? else {
                continue;
            };
            if merge {
                match kind {
                    Some("boolean") => value = crate::merge::boolean(value.trim())?,
                    Some("float" | "percentage" | "currency") => {
                        crate::xml::finite_number(&value)?;
                    }
                    _ => {}
                }
            }
            charge(remaining, &value, &spans, rows.len(), cols.len())?;
            if !merge && !spans.is_empty() {
                declared.push((rows.clone(), cols.clone(), spans));
            }
            for r in rows.clone() {
                for c in cols.clone() {
                    table.set(
                        r,
                        c,
                        Cell {
                            text: value.clone(),
                            ..Cell::default()
                        },
                    )?;
                }
            }
        }
    }
    Ok((table, declared))
}

pub(super) fn read(
    sheet: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
    fonts: &text::Fonts<'_, '_>,
) -> Result<()> {
    *remaining = remaining
        .checked_sub(size_of::<Object>())
        .ok_or(Error::Limit)?;
    let (table, declared) = read_table(sheet, remaining, fonts, false)?;
    let id = model.insert(Object::Table(table))?;
    for (rows, cols, spans) in declared {
        for row in rows {
            for column in cols.clone() {
                for (bytes, name) in &spans {
                    model.record_cell_font(
                        CellAddress {
                            table: id,
                            row,
                            column,
                        },
                        bytes.clone(),
                        name,
                    )?;
                }
            }
        }
    }
    constraints::report(model, id, sheet)
}

fn changes<'a>(old: &Table, new: &'a Table, remaining: &mut usize) -> Result<Changes<'a>> {
    if new.rows() != ROWS || new.columns() != COLUMNS {
        return Err(Error::Unrepresentable);
    }
    let mut changes = Changes::new();
    for ((r, c), cell) in new.cells() {
        if cell.style.is_some() || cell.row_span != 1 || cell.column_span != 1 {
            return Err(Error::Unrepresentable);
        }
        charge(remaining, &cell.text, &[], 1, 1)?;
        if old.cell(r, c) != Some(cell) {
            changes.entry(r).or_default().insert(c, Some(&cell.text));
        }
    }
    for ((r, c), _) in old.cells() {
        if new.cell(r, c).is_none() {
            changes.entry(r).or_default().insert(c, None);
        }
    }
    Ok(changes)
}

fn set_attribute(
    node: Node<'_, '_>,
    attr: Attribute<'_, '_>,
    value: String,
    edits: &mut Edits,
) -> Result<()> {
    let range = attr.range();
    let source = &node.document().input_text()[range.clone()];
    let quote = source.find(['"', '\'']).ok_or(Error::InvalidXml)?;
    edits.replace(range.start + quote + 1..range.end - 1, value);
    Ok(())
}

fn add_type(cell: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
    let mut extra = String::new();
    let mut name = "office".to_owned();
    if let Some(prefix) = cell.lookup_prefix(OFFICE) {
        name = prefix.to_owned();
    } else {
        let mut index = 0;
        while cell.lookup_namespace_uri(Some(&name)).is_some() {
            index += 1;
            name = format!("office{index}");
        }
        extra.push_str(&format!(r#" xmlns:{name}="{OFFICE}""#));
    }
    extra.push_str(&format!(r#" {name}:value-type="string""#));
    let range = cell.range();
    let source = &cell.document().input_text()[range.clone()];
    let at = range.start
        + source
            .find([' ', '\t', '\r', '\n', '>', '/'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(at..at, extra);
    Ok(())
}

fn protected(node: Node<'_, '_>) -> Result<bool> {
    for key in ["protected", "protect"] {
        match node.attribute((TABLE, key)).map(str::trim) {
            Some("1" | "true") => return Ok(true),
            Some("0" | "false") | None => {}
            _ => return Err(Error::InvalidXml),
        }
    }
    Ok(false)
}

fn editable_paragraph<'a, 'i>(cell: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    if cell.has_tag_name((TABLE, "covered-table-cell"))
        || cell.has_attribute((TABLE, "formula"))
        || cell
            .attribute((OFFICE, "value-type"))
            .is_some_and(|kind| kind != "string")
        || cell.attributes().any(|a| {
            a.namespace() == Some(OFFICE) && !matches!(a.name(), "value-type" | "string-value")
        })
    {
        return Err(Error::Unrepresentable);
    }
    let mut p = None;
    let mut extension = false;
    for child in cell.children().filter(Node::is_element) {
        if child.has_tag_name((TEXT, "p")) {
            if p.replace(child).is_some() {
                return Err(Error::Unrepresentable);
            }
        } else {
            if !cell.has_attribute(("http://www.w3.org/XML/1998/namespace", "id"))
                || child.descendants().filter(Node::is_element).any(|node| {
                    node.tag_name()
                        .namespace()
                        .is_none_or(|ns| ns.starts_with("urn:oasis:names:tc:opendocument:"))
                        || node
                            .attributes()
                            .any(|a| matches!(a.name(), "id" | "href" | "ref" | "formula"))
                })
            {
                return Err(Error::Unrepresentable);
            }
            extension = true;
        }
    }
    if extension && p.is_none() {
        return Err(Error::Unrepresentable);
    }
    Ok(p)
}

pub(crate) fn edit_cell(cell: Node<'_, '_>, value: Option<&str>, edits: &mut Edits) -> Result<()> {
    if protected(cell)? {
        return Err(Error::Unrepresentable);
    }
    let p = editable_paragraph(cell)?;
    if value.is_none_or(str::is_empty)
        && cell
            .children()
            .filter(Node::is_element)
            .any(|n| Some(n) != p)
    {
        return Err(Error::Unrepresentable);
    }
    let kind = cell.attribute_node((OFFICE, "value-type"));
    let stored = cell.attribute_node((OFFICE, "string-value"));
    if let Some(value) = value {
        if kind.is_none() {
            add_type(cell, edits)?;
        }
        if let Some(attr) = stored {
            let encoded = escape(value)?.replace('\t', "&#9;").replace('\n', "&#10;");
            set_attribute(cell, attr, encoded, edits)?;
        }
        if let Some(p) = p {
            text::set(p, value, edits)?;
        } else {
            edits.append(cell, text::paragraph(value)?)?;
        }
    } else {
        for attr in [kind, stored].into_iter().flatten() {
            edits.replace(attr.range(), String::new());
        }
        if let Some(p) = p {
            text::set(p, "", edits)?;
        }
    }
    Ok(())
}

fn can_split(node: Node<'_, '_>) -> bool {
    node.descendants().filter(Node::is_element).all(|n| {
        n.attributes()
            .all(|a| a.name() != "id" && matches!(a.namespace(), Some(TABLE | OFFICE | TEXT)))
            && !n.has_attribute((TABLE, "formula"))
            && matches!(
                (n.tag_name().namespace(), n.tag_name().name()),
                (Some(TABLE), "table-row" | "table-cell")
                    | (Some(TEXT), "p" | "span" | "s" | "line-break" | "tab")
            )
    })
}

pub(crate) fn split<T>(
    node: Node<'_, '_>,
    key: &str,
    span: Range<u32>,
    changes: &BTreeMap<u32, T>,
    edits: &mut Edits,
    update: impl Fn(&T, &mut Edits) -> Result<()>,
) -> Result<()> {
    let mut hits = changes.range(span.clone()).peekable();
    let Some(&(_, first)) = hits.peek() else {
        return Ok(());
    };
    if span.len() == 1 {
        return update(first, edits);
    }
    if !can_split(node) {
        return Err(Error::Unrepresentable);
    }
    let repeated = node.attribute_node((TABLE, key)).ok_or(Error::InvalidXml)?;
    let mut output = String::new();
    let mut emit = |count: u32, value: Option<&T>| -> Result<()> {
        if count > 0 {
            let mut copy = Edits::default();
            set_attribute(node, repeated, count.to_string(), &mut copy)?;
            if let Some(value) = value {
                update(value, &mut copy)?;
            }
            append(&mut output, &copy.apply_node(node)?)?;
        }
        Ok(())
    };
    let mut next = span.start;
    for (&at, value) in hits {
        emit(at - next, None)?;
        emit(1, Some(value))?;
        next = at + 1;
    }
    emit(span.end - next, None)?;
    edits.replace(node.range(), output);
    Ok(())
}

fn more_cells(first: u32, changes: &RowChanges<'_>) -> Result<String> {
    let mut xml = String::new();
    let mut next = first;
    for (&col, value) in changes.range(first..) {
        if col > next {
            let gap = col - next;
            append(
                &mut xml,
                &format!(
                    r#"<table:table-cell xmlns:table="{TABLE}" table:number-columns-repeated="{gap}"/>"#
                ),
            )?;
        }
        let value = value.ok_or(Error::Unrepresentable)?;
        let p = text::paragraph(value)?;
        append(
            &mut xml,
            &format!(
                r#"<table:table-cell xmlns:table="{TABLE}" xmlns:office="{OFFICE}" office:value-type="string">{p}</table:table-cell>"#
            ),
        )?;
        next = col + 1;
    }
    Ok(xml)
}

fn edit_row(row: Node<'_, '_>, changes: &RowChanges<'_>, edits: &mut Edits) -> Result<()> {
    let mut next = 0;
    for cell in cells(row) {
        let span = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
        split(cell, COLUMN_REPEAT, span, changes, edits, |value, patch| {
            edit_cell(cell, *value, patch)
        })?;
    }
    let tail = more_cells(next, changes)?;
    if !tail.is_empty() {
        edits.append(row, tail)?;
    }
    Ok(())
}

pub(crate) fn spans(
    node: Node<'_, '_>,
    rows: &Range<u32>,
    cols: &Range<u32>,
    mut check: impl FnMut(Range<u32>, Range<u32>) -> Result<()>,
) -> Result<()> {
    for (height, width) in [
        ("number-rows-spanned", "number-columns-spanned"),
        (
            "number-matrix-rows-spanned",
            "number-matrix-columns-spanned",
        ),
    ] {
        if !node.has_attribute((TABLE, height)) && !node.has_attribute((TABLE, width)) {
            continue;
        }
        let bottom = (rows.end - 1)
            .checked_add(positive(node, height)?)
            .filter(|&value| value <= ROWS)
            .ok_or(Error::Limit)?;
        let right = (cols.end - 1)
            .checked_add(positive(node, width)?)
            .filter(|&value| value <= COLUMNS)
            .ok_or(Error::Limit)?;
        check(rows.start..bottom, cols.start..right)?;
    }
    Ok(())
}

fn edit_sheet(sheet: Node<'_, '_>, changes: &Changes<'_>, edits: &mut Edits) -> Result<()> {
    if protected(sheet)? {
        return Err(Error::Unrepresentable);
    }
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut col = 0;
        for cell in cells(row) {
            let cols = extent(cell, COLUMN_REPEAT, &mut col, COLUMNS)?;
            spans(cell, &rows, &cols, |vertical, horizontal| {
                if changes
                    .range(vertical)
                    .any(|(_, row)| row.range(horizontal.clone()).next().is_some())
                {
                    return Err(Error::Unrepresentable);
                }
                Ok(())
            })?;
        }
        split(row, ROW_REPEAT, rows, changes, edits, |values, patch| {
            edit_row(row, values, patch)
        })?;
    }
    let mut tail = String::new();
    let existing = column_count(sheet)?;
    let required = changes
        .values()
        .filter_map(|row| row.last_key_value())
        .map(|(&c, _)| c + 1)
        .max()
        .ok_or(Error::Unrepresentable)?;
    if required > existing {
        let gap = required - existing;
        let extra = format!(
            r#"<table:table-column xmlns:table="{TABLE}" table:number-columns-repeated="{gap}"/>"#
        );
        if let Some(rows) = sheet.children().find(|n| {
            n.tag_name().namespace() == Some(TABLE)
                && (n.tag_name().name() == "table-row" || ROW_GROUPS.contains(&n.tag_name().name()))
        }) {
            let at = rows.range().start;
            edits.replace(at..at, extra);
        } else {
            tail = extra;
        }
    }
    for (&row, values) in changes.range(next..) {
        if row > next {
            let gap = row - next;
            append(
                &mut tail,
                &format!(
                    r#"<table:table-row xmlns:table="{TABLE}" table:number-rows-repeated="{gap}"><table:table-cell/></table:table-row>"#
                ),
            )?;
        }
        append(
            &mut tail,
            &format!(r#"<table:table-row xmlns:table="{TABLE}">"#),
        )?;
        append(&mut tail, &more_cells(0, values)?)?;
        append(&mut tail, "</table:table-row>")?;
        next = row + 1;
    }
    if !tail.is_empty() {
        if let Some(names) = sheet
            .children()
            .find(|n| n.has_tag_name((TABLE, "named-expressions")))
        {
            let at = names.range().start;
            edits.replace(at..at, tail);
        } else {
            edits.append(sheet, tail)?;
        }
    }
    Ok(())
}

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
    parts: &Parts,
) -> Result<()> {
    let sheets: Vec<_> = units(body, DocumentApp::Table).collect();
    if sheets.len() != before.order().len() {
        return Err(Error::InvalidPackage);
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut patch = |index: usize, id, edits: &mut Edits| -> Result<()> {
        let source = before.order()[index];
        let (Object::Table(old), Object::Table(new)) = (before.object(source)?, after.object(id)?)
        else {
            return Err(Error::Unrepresentable);
        };
        if after.object_style(id)?.is_some() {
            return Err(Error::Unrepresentable);
        }
        remaining = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        let changed = changes(old, new, &mut remaining)?;
        if !changed.is_empty() {
            edit_sheet(sheets[index], &changed, edits)?;
        }
        Ok(())
    };
    if before.order() == after.order() {
        for (index, &id) in after.order().iter().enumerate() {
            patch(index, id, edits)?;
        }
        return Ok(());
    }
    let sources = order::sources(before, after)?;
    let unchanged = order::unchanged_positions(before, after)?;
    let mut names = structure::verify(body, parts, &sheets, &unchanged)?;
    let replacements = sources.into_iter().zip(after.order()).map(|(index, &id)| {
        let sheet = sheets[index];
        let mut local = Edits::default();
        if before.order()[index] != id {
            let name = sheet
                .attribute_node((TABLE, "name"))
                .ok_or(Error::InvalidPackage)?;
            let copy = order::copy_name(name.value(), &mut names, usize::MAX)?;
            set_attribute(sheet, name, escape(&copy)?, &mut local)?;
        }
        patch(index, id, &mut local)?;
        local.apply_node(sheet)
    });
    order::rewrite(&sheets, replacements, edits)
}
