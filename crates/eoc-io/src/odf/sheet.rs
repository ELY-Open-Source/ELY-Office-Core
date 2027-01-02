pub(crate) mod cache;
pub(crate) mod convert;
pub(crate) mod settings;
pub(crate) use matrix::anchors;
pub(crate) use merges::complete as complete_merges;
use std::collections::BTreeMap;
use std::ops::Range;
pub(crate) use typed::formula as typed_formula;

use eoc_model::{Cell, CellAddress, CellValue, Model, Object, Settlement, Table};
use roxmltree::{Attribute, Node};

use super::{OFFICE, TABLE, TEXT, text, units};
use crate::settle::Waiting;
use crate::sheet::{order, signs};
use crate::xml::{Edits, escape};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(crate) mod book;
mod constraints;
pub(crate) mod dates;
pub(super) mod drawings;
pub(super) mod filters;
pub(super) mod grid;
pub(crate) use grid::{NUMBER, decode_number, encode_number};
pub(crate) mod matrix;
mod merges;
pub(crate) mod notes;
pub(super) mod pivot;
pub(crate) mod rules;
pub(crate) mod scenario;
mod structure;
#[cfg(test)]
mod tests;
mod typed;
#[cfg(test)]
mod typed_tests;

const ROWS: u32 = 1_048_576;
const COLUMNS: u32 = 16_384;
const ROW_REPEAT: &str = "number-rows-repeated";
const COLUMN_REPEAT: &str = "number-columns-repeated";
pub(crate) const ROW_GROUPS: &[&str] = &["table-rows", "table-header-rows", "table-row-group"];
const COLUMN_GROUPS: &[&str] = &[
    "table-columns",
    "table-header-columns",
    "table-column-group",
];

/// Reads again, now against every sheet, the reports whose source sheet was loaded later.
pub(crate) fn settle(
    body: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<Settlement> {
    let waiting = Waiting::take(model)?;
    if !waiting.tables.is_empty() {
        pivot::read(body, model, &waiting.tables, remaining)?;
    }
    waiting.finish(model)
}

type RowChanges<'a> = BTreeMap<u32, Option<typed::Value<'a>>>;
type Changes<'a> = BTreeMap<u32, RowChanges<'a>>;

pub(super) fn blank() -> &'static str {
    concat!(
        r#"<table:table table:name="Sheet1"><table:table-column table:number-columns-repeated="16384"/>"#,
        "<table:table-row><table:table-cell/></table:table-row></table:table>"
    )
}

pub(crate) fn axis<'a, 'i>(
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
    for (step, col) in axis(sheet, "table-column", COLUMN_GROUPS).enumerate() {
        grid::checkpoint(step)?;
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
    let value = &*eoc_model::halves::without(value);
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
            .children()
            .filter(|n| !n.has_tag_name((OFFICE, "annotation")))
            .flat_map(|n| n.descendants())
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
    let protect = protected(sheet)?;
    let external = if protect && parts.contains(super::STYLES) {
        let version = root
            .attribute((OFFICE, "version"))
            .ok_or(Error::InvalidXml)?;
        Some(super::styles(parts, version)?)
    } else {
        None
    };
    let catalog = protect
        .then(|| grid::styles::Catalog::new(root, external.as_ref().map(|doc| doc.root_element())))
        .transpose()?;
    let mut remaining = MAX_EXPANDED_BYTES;
    read_table(
        sheet,
        &mut remaining,
        &fonts,
        true,
        catalog.as_ref(),
        eoc_table::format::DateSystem::ODF,
    )
    .map(|(table, _, _)| table)
}

type DeclaredFonts<'a> = Vec<(Range<u32>, Range<u32>, text::FontRanges<'a>)>;

fn read_table<'a>(
    sheet: Node<'a, '_>,
    remaining: &mut usize,
    fonts: &text::Fonts<'a, '_>,
    merge: bool,
    protection: Option<&grid::styles::Catalog<'_, '_>>,
    system: eoc_table::format::DateSystem,
) -> Result<(Table, DeclaredFonts<'a>, bool)> {
    let mut hidden = crate::merge::Axis::default();
    let mut concealed = crate::merge::Axis::default();
    if merge {
        let mut next = 0;
        for (step, col) in axis(sheet, "table-column", COLUMN_GROUPS).enumerate() {
            grid::checkpoint(step)?;
            let range = extent(col, COLUMN_REPEAT, &mut next, COLUMNS)?;
            if !crate::merge::odf_visible(col, sheet)? {
                hidden.hide(range);
            } else if let Some(styles) = protection
                && styles.hidden(col.attribute((TABLE, "default-cell-style-name")))?
            {
                concealed.hide(hidden.project(range));
            }
        }
        if next < COLUMNS
            && let Some(styles) = protection
            && styles.hidden(None)?
        {
            concealed.hide(hidden.project(next..COLUMNS));
        }
    } else {
        column_count(sheet)?;
    }
    let mut table = Table::new(ROWS, COLUMNS)?;
    let complete = !merge && merges::complete(sheet)?;
    let mut declared = Vec::new();
    let mut next_row = 0;
    let mut skipped = 0;
    let mut processed = 0;
    for (step, row) in axis(sheet, "table-row", ROW_GROUPS).enumerate() {
        grid::checkpoint(step)?;
        let rows = extent(row, ROW_REPEAT, &mut next_row, ROWS)?;
        if merge && !crate::merge::odf_visible(row, sheet)? {
            skipped += rows.end - rows.start;
            continue;
        }
        let rows = rows.start - skipped..rows.end - skipped;
        let mut next_col = 0;
        for (position, node) in cells(row).enumerate() {
            grid::checkpoint(position + 1)?;
            let cols = extent(node, COLUMN_REPEAT, &mut next_col, COLUMNS)?;
            let cols = if merge { hidden.project(cols) } else { cols };
            if cols.is_empty() {
                continue;
            }
            // A protected value is blank at the same field position. Only hidden tracks shift fields.
            let mut mask = None;
            if let Some(styles) = protection {
                if let Some(name) = node
                    .attribute((TABLE, "style-name"))
                    .or_else(|| row.attribute((TABLE, "default-cell-style-name")))
                {
                    if styles.hidden(Some(name))? {
                        continue;
                    }
                } else {
                    mask = Some(&concealed);
                }
            }
            let cols = if let Some(axis) = mask {
                axis.project(cols)
            } else {
                cols
            };
            if cols.is_empty() {
                continue;
            }
            let limit = (*remaining / rows.len() / cols.len()).saturating_sub(size_of::<Cell>());
            let mut spans = Vec::new();
            let kind = node.attribute((OFFICE, "value-type"));
            if merge
                && (node.has_tag_name((TABLE, "covered-table-cell"))
                    || positive(node, "number-rows-spanned")? != 1
                    || positive(node, "number-columns-spanned")? != 1
                    || kind == Some("error")
                    || node.attribute((TABLE, "formula")).is_some_and(|f| {
                        f.trim().is_empty() || matches!(kind, None | Some("void"))
                    }))
            {
                return Err(Error::Unrepresentable);
            }
            if node.has_tag_name((TABLE, "covered-table-cell")) {
                continue;
            }
            let single = rows.len() == 1 && cols.len() == 1;
            let formula = if !merge && single {
                typed::formula(node)
            } else {
                None
            };
            let (row_span, column_span) = if complete {
                (
                    positive(node, "number-rows-spanned")?,
                    positive(node, "number-columns-spanned")?,
                )
            } else {
                (1, 1)
            };
            let projection = cell_text(node, limit, fonts, &mut spans)?;
            if projection.is_none()
                && formula.is_none()
                && row_span == 1
                && column_span == 1
                && (merge || !single || kind != Some("void"))
            {
                continue;
            }
            let mut value = projection.unwrap_or_default();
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
            let data = if let Some(source) = formula {
                *remaining = remaining.checked_sub(source.len()).ok_or(Error::Limit)?;
                CellValue::Formula(source)
            } else if merge || node.has_attribute((TABLE, "formula")) {
                CellValue::Text(value.clone())
            } else {
                typed::read(node, &value, system)?
            };
            if let CellValue::Boolean(on) = data {
                value = eoc_model::logical_text(on).into();
            } else if !merge
                && !matches!(&data, CellValue::Text(_))
                && let Some(display) = typed::projection(node, &value)
            {
                value = display.to_owned();
            }
            if !merge && !spans.is_empty() {
                declared.push((rows.clone(), cols.clone(), spans));
            }
            for r in rows.clone() {
                for c in cols.clone() {
                    processed += 1;
                    grid::checkpoint(processed)?;
                    let c = mask.map_or(c, |axis| axis.source(c));
                    table.set_typed(
                        r,
                        c,
                        Cell {
                            text: value.clone(),
                            row_span,
                            column_span,
                            ..Cell::default()
                        },
                        data.clone(),
                    )?;
                }
            }
        }
    }
    Ok((table, declared, complete))
}

#[cfg(test)]
fn read(
    sheet: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
    fonts: &text::Fonts<'_, '_>,
) -> Result<eoc_model::ObjectId> {
    read_with_grid(
        sheet,
        model,
        remaining,
        fonts,
        &grid::Reader::default(),
        &notes::parents(sheet.document().root_element()),
    )
}

pub(super) fn read_with_grid(
    sheet: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
    fonts: &text::Fonts<'_, '_>,
    grid: &grid::Reader<'_, '_>,
    parents: &std::collections::BTreeSet<&str>,
) -> Result<eoc_model::ObjectId> {
    *remaining = remaining
        .checked_sub(size_of::<Object>())
        .ok_or(Error::Limit)?;
    let (mut table, declared, complete) =
        read_table(sheet, remaining, fonts, false, None, grid.epoch())?;
    grid.apply(sheet, &mut table, remaining)?;
    let cached = matrix::read(sheet, &mut table, remaining, grid.epoch())?;
    let trials = scenario::read(sheet, &mut table, remaining, grid.epoch())?;
    let id = model.insert(Object::Table(table))?;
    for (step, ((row, column), value)) in cached.into_iter().chain(trials).enumerate() {
        grid::checkpoint(step)?;
        model.record_formula_cache(
            crate::sheet::region(id, row..row + 1, column..column + 1),
            Some(value),
        )?;
    }
    grid.read_print(sheet, id, model, remaining)?;
    notes::read(sheet, id, model, parents, remaining)?;
    let mut processed = 0;
    for (rows, cols, spans) in declared {
        for row in rows {
            for column in cols.clone() {
                processed += 1;
                grid::checkpoint(processed)?;
                if matches!(model.object(id)?, Object::Table(tab)
                    if tab.cell_kind(row, column) == eoc_model::CellKind::Blank
                        && tab.formula_region(row,column).is_some())
                {
                    continue;
                }
                let at = CellAddress {
                    table: id,
                    row,
                    column,
                };
                let own = model.cell_format(at)?.font_family;
                if spans.iter().all(|(_, name)| own.as_deref() == Some(*name)) {
                    continue;
                }
                for (bytes, name) in &spans {
                    model.record_cell_font(
                        CellAddress {
                            table: id,
                            row,
                            column,
                        },
                        bytes.clone(),
                        *name,
                    )?;
                }
            }
        }
    }
    constraints::report(model, id, sheet, complete)?;
    Ok(id)
}

pub(super) fn protection(node: Node<'_, '_>) -> Result<eoc_model::SheetProtection> {
    use eoc_model::SheetProtection;
    if !protected(node)? {
        return Ok(SheetProtection::None);
    }
    if node.attribute((TABLE, "name")).is_none_or(str::is_empty)
        || node.has_attribute((TABLE, "protect"))
        || crate::odf::guard::key(node, TABLE).is_err()
    {
        return Ok(SheetProtection::Source);
    }
    Ok(SheetProtection::Locked)
}

pub(super) fn key(node: Node<'_, '_>) -> Result<Option<eoc_model::StoredKey>> {
    if protection(node)? != eoc_model::SheetProtection::Locked {
        return Ok(None);
    }
    crate::odf::guard::key(node, TABLE)
}

fn changes<'a>(old: &Table, new: &'a Table, remaining: &mut usize) -> Result<Changes<'a>> {
    if new.rows() != ROWS || new.columns() != COLUMNS {
        return Err(Error::Unrepresentable);
    }
    let mut changes = Changes::new();
    for (step, ((r, c), cell)) in new.cells().enumerate() {
        grid::checkpoint(step)?;
        if cell.style.is_some() {
            return Err(Error::Unrepresentable);
        }
        charge(remaining, &cell.text, &[], 1, 1)?;
        if let Some(source) = new.formula(r, c) {
            *remaining = remaining.checked_sub(source.len()).ok_or(Error::Limit)?;
        }
        if (old.cell(r, c) != Some(cell) || !typed::same(old, new, r, c))
            && !scenario::member(new, r, c)
        {
            let value = typed::Value::from_cell(new, r, c, cell, None)?;
            changes.entry(r).or_default().insert(c, Some(value));
        }
    }
    for (step, ((r, c), _)) in old.cells().enumerate() {
        grid::checkpoint(step)?;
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
    editable_content(cell)
}

fn editable_content<'a, 'i>(cell: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut p = None;
    let mut extension = false;
    for child in cell.children().filter(Node::is_element) {
        // Drawings are out of their cells while these are written.
        if notes::plain(child) || drawings::drawn(child) {
            continue;
        }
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
            .any(|n| Some(n) != p && !notes::plain(n))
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
                (
                    Some(TABLE),
                    "table-row" | "table-cell" | "covered-table-cell"
                ) | (Some(TEXT), "p" | "span" | "s" | "line-break" | "tab")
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
    for (step, (&at, value)) in hits.enumerate() {
        grid::checkpoint(step + 1)?;
        emit(at - next, None)?;
        emit(1, Some(value))?;
        next = at + 1;
    }
    emit(span.end - next, None)?;
    edits.replace(node.range(), output);
    Ok(())
}

fn more_cells(first: u32, changes: &RowChanges<'_>, errors: bool) -> Result<String> {
    let mut xml = String::new();
    let mut next = first;
    for (step, (&col, value)) in changes.range(first..).enumerate() {
        grid::checkpoint(step + 1)?;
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
        let attrs = value.attributes(None, errors)?;
        let p = text::paragraph(&value.display())?;
        append(
            &mut xml,
            &format!(
                r#"<table:table-cell xmlns:table="{TABLE}" xmlns:office="{OFFICE}"{attrs}>{p}</table:table-cell>"#
            ),
        )?;
        next = col + 1;
    }
    Ok(xml)
}

fn edit_row(
    row: Node<'_, '_>,
    source: (&Table, u32),
    changes: &RowChanges<'_>,
    edits: &mut Edits,
    complete: bool,
    system: eoc_table::format::DateSystem,
) -> Result<()> {
    let mut next = 0;
    for (step, cell) in cells(row).enumerate() {
        grid::checkpoint(step + 1)?;
        let span = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
        let trial = scenario::member(source.0, source.1, span.start);
        split(cell, COLUMN_REPEAT, span, changes, edits, |value, patch| {
            typed::edit(cell, *value, patch, complete, trial, system)
        })?;
    }
    let tail = more_cells(next, changes, typed::errors(row))?;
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

fn edit_sheet(
    sheet: Node<'_, '_>,
    old: &Table,
    changes: &Changes<'_>,
    edits: &mut Edits,
    system: eoc_table::format::DateSystem,
) -> Result<()> {
    if protection(sheet)? == eoc_model::SheetProtection::Source {
        return Err(Error::Unrepresentable);
    }
    let complete = merges::complete(sheet)?;
    let mut next = 0;
    for (step, row) in axis(sheet, "table-row", ROW_GROUPS).enumerate() {
        grid::checkpoint(step)?;
        let rows = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        let mut col = 0;
        for (position, cell) in cells(row).enumerate() {
            grid::checkpoint(position + 1)?;
            let cols = extent(cell, COLUMN_REPEAT, &mut col, COLUMNS)?;
            if complete && merges::ordinary(cell)
                || matrix::present(cell)
                    && old
                        .formula_region(rows.start, cols.start)
                        .is_some_and(|r| r.anchor() == (rows.start, cols.start))
            {
                continue;
            }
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
        let first = rows.start;
        split(row, ROW_REPEAT, rows, changes, edits, |values, patch| {
            edit_row(row, (old, first), values, patch, complete, system)
        })?;
    }
    extend_sheet(sheet, changes, next, edits, |values| {
        more_cells(0, values, typed::errors(sheet))
    })
}

fn extend_sheet<T>(
    sheet: Node<'_, '_>,
    changes: &BTreeMap<u32, BTreeMap<u32, T>>,
    mut next: u32,
    edits: &mut Edits,
    render: impl Fn(&BTreeMap<u32, T>) -> Result<String>,
) -> Result<()> {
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
    for (step, (&row, values)) in changes.range(next..).enumerate() {
        grid::checkpoint(step + 1)?;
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
        append(&mut tail, &render(values)?)?;
        append(&mut tail, "</table:table-row>")?;
        next = row + 1;
    }
    if !tail.is_empty() {
        if let Some(names) = sheet.children().find(|n| {
            n.has_tag_name((TABLE, "named-expressions"))
                || n.tag_name().namespace() == Some(crate::odf::CALCEXT)
        }) {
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
    charts: &std::collections::BTreeSet<String>,
) -> Result<()> {
    let sheets: Vec<_> = units(body, DocumentApp::Table).collect();
    let system = dates::epoch(body.document().root_element())?;
    if sheets.len() != before.order().len() {
        return Err(Error::InvalidPackage);
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    let patch = |index: usize, id, edits: &mut Edits, remaining: &mut usize| -> Result<()> {
        let source = before.order()[index];
        let (Object::Table(old), Object::Table(new)) = (before.object(source)?, after.object(id)?)
        else {
            return Err(Error::Unrepresentable);
        };
        if after.object_style(id)?.is_some() {
            return Err(Error::Unrepresentable);
        }
        *remaining = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        let old = signs::lowered(before, source, old)?;
        let new = signs::lowered(after, id, new)?;
        let (old, new) = (old.as_ref(), new.as_ref());
        if !merges::same(old, new) {
            return merges::replace(sheets[index], new, remaining, edits, (after, id));
        }
        let mut changed = changes(old, new, remaining)
            .inspect_err(|code| eprintln!("stage=ods_cell_diff code={code:?}"))?;
        scenario::patch(old, new, (after, id), &mut changed, remaining)?;
        if !changed.is_empty() {
            edit_sheet(sheets[index], old, &changed, edits, system)
                .inspect_err(|code| eprintln!("stage=ods_cell_edits code={code:?}"))?;
        }
        Ok(())
    };
    if before.order() == after.order() && !crate::sheet::metadata_changed(before, after) {
        for (index, &id) in after.order().iter().enumerate() {
            patch(index, id, edits, &mut remaining)?;
        }
        return Ok(());
    }
    let unchanged = order::unchanged_positions(before, after)?;
    // A sheet that was unlocked may change like any other.
    let open = before.order().iter().enumerate().filter(|(_, id)| {
        let sheet = after.sheet(**id);
        sheet.is_some_and(|sheet| sheet.protection == eoc_model::SheetProtection::None)
    });
    let free = unchanged.iter().copied().chain(open.map(|(at, _)| at));
    let mut names = structure::verify(body, (parts, charts), &sheets, &free.collect())?;
    let mut seen = std::collections::BTreeSet::new();
    let sources = before
        .order()
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect::<BTreeMap<_, _>>();
    let replacements = after.order().iter().map(|&id| {
        let tab = after.sheet(id).ok_or(Error::Unrepresentable)?;
        let source = after.copy_source(id).unwrap_or(id);
        let Some(&index) = sources.get(&source) else {
            if !seen.insert(tab.name.to_uppercase()) {
                return Err(Error::Unrepresentable);
            }
            return book::new_sheet(after, id, &mut remaining, typed::errors(body));
        };
        let sheet = sheets[index];
        let mut local = Edits::default();
        let attr = sheet
            .attribute_node((TABLE, "name"))
            .ok_or(Error::InvalidPackage)?;
        let name = if id != source && !after.sheet_name_assigned(id) {
            order::copy_name(attr.value(), &mut names, usize::MAX)?
        } else {
            tab.name.clone()
        };
        if !seen.insert(name.to_uppercase()) {
            return Err(Error::Unrepresentable);
        }
        if attr.value() != name {
            set_attribute(sheet, attr, escape(&name)?, &mut local)?;
            if let Some(area) = sheet
                .attribute_node((TABLE, "print-ranges"))
                .filter(|a| !a.value().trim().is_empty())
            {
                let Object::Table(previous) = before.object(source)? else {
                    return Err(Error::Unrepresentable);
                };
                let ranges = grid::print_addresses(id, &name, &previous.print_settings().areas)?;
                if ranges.is_empty() {
                    return Err(Error::Unrepresentable);
                }
                set_attribute(sheet, area, escape(&ranges)?, &mut local)?;
            }
        }
        patch(index, id, &mut local, &mut remaining)?;
        local.apply_node(sheet)
    });
    if after.order().is_empty() {
        return Err(Error::Unrepresentable);
    }
    order::rewrite(&sheets, replacements, edits)
}
