use std::borrow::Cow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use roxmltree::Node;

use super::{OFFICE, TABLE, TEXT, protected};
use crate::odf;
use crate::odf::sheet::{extent, positive, spans, split};
use crate::xml::{Edits, escape};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

const ROWS: u32 = 1_048_576;
const COLUMNS: u32 = 16_384;
const ROW_REPEAT: &str = "number-rows-repeated";
const COLUMN_REPEAT: &str = "number-columns-repeated";

type Rectangle = (Range<u32>, Range<u32>);

fn table<'a, 'i>(source: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let sheet = source.parent_element().ok_or(Error::Unrepresentable)?;
    if !sheet.has_tag_name((TABLE, "table"))
        || source.first_element_child().is_some()
        || sheet.children().any(|n| {
            n != source
                && (n.has_tag_name((TABLE, "table-source"))
                    || n.has_tag_name((OFFICE, "dde-source")))
        })
    {
        return Err(Error::Unrepresentable);
    }
    Ok(sheet)
}

fn range_cell<'a, 'i>(source: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let cell = source.parent_element().ok_or(Error::Unrepresentable)?;
    let row = cell.parent_element().ok_or(Error::Unrepresentable)?;
    if !cell.has_tag_name((TABLE, "table-cell"))
        || !row.has_tag_name((TABLE, "table-row"))
        || cell.first_element_child() != Some(source)
        || positive(cell, COLUMN_REPEAT)? != 1
        || positive(row, ROW_REPEAT)? != 1
        || source.first_element_child().is_some()
        || cell
            .children()
            .any(|n| n != source && n.has_tag_name((TABLE, "cell-range-source")))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(cell)
}

fn bounds(
    source: Node<'_, '_>,
    vertical: &Range<u32>,
    horizontal: &Range<u32>,
) -> Result<Rectangle> {
    let end = |key, start: u32, maximum| {
        if !source.has_attribute((TABLE, key)) {
            return Err(Error::Unrepresentable);
        }
        (start - 1)
            .checked_add(positive(source, key)?)
            .filter(|n| *n <= maximum)
            .ok_or(Error::Unrepresentable)
    };
    Ok((
        vertical.start..end("last-row-spanned", vertical.end, ROWS)?,
        horizontal.start..end("last-column-spanned", horizontal.end, COLUMNS)?,
    ))
}

fn locate<'a, 'i>(source: Node<'a, 'i>) -> Result<(Node<'a, 'i>, Rectangle)> {
    let cell = range_cell(source)?;
    let target = cell.parent_element().ok_or(Error::Unrepresentable)?;
    let sheet = target
        .ancestors()
        .find(|n| n.has_tag_name((TABLE, "table")))
        .ok_or(Error::Unrepresentable)?;
    let mut y = 0;
    for row in rows(sheet) {
        let vertical = extent(row, ROW_REPEAT, &mut y, ROWS)?;
        if row == target {
            let mut x = 0;
            for node in cells(row) {
                let horizontal = extent(node, COLUMN_REPEAT, &mut x, COLUMNS)?;
                if node == cell {
                    return Ok((sheet, bounds(source, &vertical, &horizontal)?));
                }
            }
            break;
        }
    }
    Err(Error::Unrepresentable)
}

fn intersection(span: &Range<u32>, target: &Range<u32>) -> Range<u32> {
    span.start.max(target.start)..span.end.min(target.end)
}

fn rows<'a, 'i>(sheet: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    sheet.descendants().filter(move |n| {
        n.has_tag_name((TABLE, "table-row"))
            && n.ancestors().skip(1).take_while(|p| *p != sheet).all(|p| {
                p.tag_name().namespace() == Some(TABLE)
                    && matches!(
                        p.tag_name().name(),
                        "table-rows" | "table-header-rows" | "table-row-group"
                    )
            })
    })
}

fn cells<'a, 'i>(row: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    row.children().filter(|n| {
        n.has_tag_name((TABLE, "table-cell")) || n.has_tag_name((TABLE, "covered-table-cell"))
    })
}

fn append(out: &mut String, text: &str, limit: usize) -> Result<()> {
    if text.len() > limit - out.len() {
        return Err(Error::Limit);
    }
    out.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    out.push_str(text);
    Ok(())
}

fn value(cell: Node<'_, '_>, limit: usize) -> Result<Option<String>> {
    if cell.has_tag_name((TABLE, "covered-table-cell")) {
        return Ok(None);
    }
    let ty = cell.attribute((OFFICE, "value-type"));
    let key = match ty {
        None | Some("string") => "string-value",
        Some("float" | "percentage" | "currency") => "value",
        Some("boolean") => "boolean-value",
        Some("date") => "date-value",
        Some("time") => "time-value",
        Some("error") => "error",
        Some("void") => return Ok(None),
        _ => return Err(Error::Unrepresentable),
    };
    if let Some(raw) = cell.attribute((OFFICE, key)) {
        if raw.len() > limit {
            return Err(Error::Limit);
        }
        return Ok(Some(raw.into()));
    }
    let mut text = String::new();
    for (index, p) in cell
        .children()
        .filter(|n| n.has_tag_name((TEXT, "p")))
        .enumerate()
    {
        if index > 0 {
            append(&mut text, "\n", limit)?;
        }
        let line = odf::read_text(p, limit - text.len())?;
        append(&mut text, &line, limit)?;
    }
    Ok((ty == Some("string") || !text.is_empty()).then_some(text))
}

fn field(out: &mut String, text: &str, limit: usize) -> Result<()> {
    if !text.contains(['\t', '\n', '\r', '"']) {
        return append(out, text, limit);
    }
    append(out, "\"", limit)?;
    for piece in text.split_inclusive('"') {
        append(out, piece, limit)?;
        if piece.ends_with('"') {
            append(out, "\"", limit)?;
        }
    }
    append(out, "\"", limit)
}

// Keep leading and interior blank cells, without expanding unused sheet tails.
fn line(row: Node<'_, '_>, cols: &Range<u32>, fixed: bool, limit: usize) -> Result<Option<String>> {
    let mut text = String::new();
    let mut col = 0u32;
    let mut last = cols.start;
    let mut populated = false;
    for cell in cells(row) {
        let span = extent(cell, COLUMN_REPEAT, &mut col, COLUMNS)?;
        let overlap = intersection(&span, cols);
        if !overlap.is_empty()
            && let Some(raw) = value(cell, limit - text.len())?
        {
            for index in overlap {
                for _ in last..index {
                    append(&mut text, "\t", limit)?;
                }
                field(&mut text, &raw, limit)?;
                last = index;
            }
            populated = true;
        }
        if col >= cols.end {
            break;
        }
    }
    if fixed {
        if col < cols.end {
            return Err(Error::Unrepresentable);
        }
        if populated {
            for _ in last + 1..cols.end {
                append(&mut text, "\t", limit)?;
            }
        }
    }
    Ok(populated.then_some(text))
}

pub(super) fn read(source: Node<'_, '_>, limit: usize) -> Result<Option<Arc<[u8]>>> {
    let mut text = String::new();
    let fixed = source.has_tag_name((TABLE, "cell-range-source"));
    if fixed && bounds(source, &(0..1), &(0..1))? == (0..1, 0..1) {
        let Some(raw) = value(range_cell(source)?, limit)? else {
            return Ok(None);
        };
        field(&mut text, &raw, limit)?;
        return Ok(Some(text.into_bytes().into()));
    }
    let (sheet, (vertical, horizontal)) = if fixed {
        locate(source)?
    } else {
        (table(source)?, (0..ROWS, 0..COLUMNS))
    };
    let blank = if fixed {
        "\t".repeat(horizontal.len() - 1)
    } else {
        String::new()
    };
    let mut at = 0;
    let mut next = vertical.start;
    let mut emit = |out: &mut String, raw: &str| -> Result<()> {
        if next > vertical.start {
            append(out, "\n", limit)?;
        }
        append(out, raw, limit)?;
        next += 1;
        Ok(())
    };
    let mut emitted = vertical.start;
    for row in rows(sheet) {
        let span = extent(row, ROW_REPEAT, &mut at, ROWS)?;
        let overlap = intersection(&span, &vertical);
        if !overlap.is_empty()
            && let Some(raw) = line(row, &horizontal, fixed, limit - text.len())?
        {
            // Even a blank rectangle needs one separator between each pair of fields.
            if fixed
                && emitted == vertical.start
                && vertical
                    .len()
                    .checked_mul(horizontal.len())
                    .is_none_or(|fields| fields - 1 > limit)
            {
                return Err(Error::Limit);
            }
            for _ in emitted..overlap.start {
                emit(&mut text, &blank)?;
            }
            emitted = overlap.end;
            for _ in overlap {
                emit(&mut text, &raw)?;
            }
        }
        if at >= vertical.end {
            break;
        }
    }
    if fixed && at < vertical.end {
        return Err(Error::Unrepresentable);
    }
    if emitted == vertical.start {
        return Ok(None);
    }
    if fixed {
        for _ in emitted..vertical.end {
            emit(&mut text, &blank)?;
        }
    }
    Ok(Some(text.into_bytes().into()))
}

fn take<'a>(input: &mut &'a str) -> Result<(Cow<'a, str>, Option<u8>)> {
    let text = if let Some(mut rest) = input.strip_prefix('"') {
        let mut decoded = String::new();
        loop {
            let (piece, tail) = rest.split_once('"').ok_or(Error::Unrepresentable)?;
            decoded.push_str(piece);
            if let Some(next) = tail.strip_prefix('"') {
                decoded.push('"');
                rest = next;
            } else {
                *input = tail;
                break;
            }
        }
        Cow::Owned(decoded)
    } else {
        let end = input.find(['\t', '\n']).unwrap_or(input.len());
        let (piece, tail) = input.split_at(end);
        if piece.contains('"') {
            return Err(Error::Unrepresentable);
        }
        *input = tail;
        Cow::Borrowed(piece)
    };
    let separator = input.as_bytes().first().copied();
    if let Some(byte) = separator {
        if !matches!(byte, b'\t' | b'\n') {
            return Err(Error::Unrepresentable);
        }
        *input = &input[1..];
    }
    Ok((text, separator))
}

fn set(cell: Node<'_, '_>, source: Node<'_, '_>, text: &str, edits: &mut Edits) -> Result<()> {
    if !cell.has_tag_name((TABLE, "table-cell")) {
        return Err(Error::Unrepresentable);
    }
    if protected(cell)
        || cell
            .attributes()
            .any(|a| a.name() == "formula" || a.name().ends_with("-spanned"))
    {
        return Err(Error::Unrepresentable);
    }
    let ty = cell.attribute((OFFICE, "value-type"));
    if matches!(ty, None | Some("string")) && Some(cell) != source.parent_element() {
        return odf::sheet::edit_cell(cell, Some(text), edits);
    }
    let (key, display) = match ty {
        Some("float" | "percentage" | "currency")
            if text.parse::<f64>().is_ok_and(f64::is_finite) =>
        {
            ("value", text)
        }
        Some("boolean") => (
            "boolean-value",
            match text {
                "1" | "true" => "TRUE",
                "0" | "false" => "FALSE",
                _ => return Err(Error::Unrepresentable),
            },
        ),
        Some("string") | None => ("string-value", text),
        _ => return Err(Error::Unrepresentable),
    };
    if cell.attributes().any(|a| {
        a.namespace() == Some(OFFICE)
            && !(a.name() == key
                || a.name() == "value-type"
                || ty == Some("currency") && a.name() == "currency")
    }) {
        return Err(Error::Unrepresentable);
    }
    if let Some(attr) = cell.attribute_node((OFFICE, key)) {
        edits.replace(
            attr.range_value(),
            escape(text)?.replace('\t', "&#9;").replace('\n', "&#10;"),
        );
    } else if key != "string-value" {
        return Err(Error::Unrepresentable);
    }
    let explicit_empty = text.is_empty() && !cell.has_attribute((OFFICE, key));
    if ty.is_none() || explicit_empty {
        let prefix = cell.lookup_prefix(OFFICE).ok_or(Error::Unrepresentable)?;
        let span = cell.range();
        let xml = &cell.document().input_text()[span.clone()];
        let pos = span.start
            + xml
                .find([' ', '\t', '\r', '\n', '>'])
                .ok_or(Error::InvalidXml)?;
        let mut extra = String::new();
        if ty.is_none() {
            extra.push_str(&format!(r#" {prefix}:value-type="string""#));
        }
        if explicit_empty {
            extra.push_str(&format!(r#" {prefix}:string-value="""#));
        }
        edits.replace(pos..pos, extra);
    }
    let mut p = None;
    for child in cell
        .children()
        .filter(Node::is_element)
        .filter(|n| *n != source)
    {
        if !child.has_tag_name((TEXT, "p")) || p.replace(child).is_some() {
            return Err(Error::Unrepresentable);
        }
    }
    if let Some(p) = p {
        odf::set_text(p, display, edits)
    } else {
        edits.append(cell, odf::paragraph(display)?)
    }
}

fn write_range(source: Node<'_, '_>, mut input: &str, edits: &mut Edits) -> Result<()> {
    let (sheet, (vertical, horizontal)) = locate(source)?;
    let fields = vertical
        .len()
        .checked_mul(horizontal.len())
        .ok_or(Error::Limit)?;
    if fields - 1 > input.len()
        || sheet.children().any(|n| {
            n.has_tag_name((TABLE, "table-source")) || n.has_tag_name((OFFICE, "dde-source"))
        })
    {
        return Err(Error::Unrepresentable);
    }
    let clear = |v: Range<u32>, h: Range<u32>| {
        if intersection(&v, &vertical).is_empty() || intersection(&h, &horizontal).is_empty() {
            Ok(())
        } else {
            Err(Error::Unrepresentable)
        }
    };
    let blank = input.bytes().all(|b| matches!(b, b'\t' | b'\n'));
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut y = 0;
    for row in rows(sheet) {
        let row_span = extent(row, ROW_REPEAT, &mut y, ROWS)?;
        let active = intersection(&row_span, &vertical);
        let mut selected = Vec::new();
        let mut x = 0;
        for cell in cells(row) {
            let col_span = extent(cell, COLUMN_REPEAT, &mut x, COLUMNS)?;
            if col_span.start >= horizontal.end {
                break;
            }
            spans(cell, &row_span, &col_span, clear)?;
            for other in cell
                .children()
                .filter(|n| *n != source && n.has_tag_name((TABLE, "cell-range-source")))
            {
                let (v, h) = bounds(other, &row_span, &col_span)?;
                clear(v, h)?;
            }
            let cols = intersection(&col_span, &horizontal);
            if !active.is_empty() && !cols.is_empty() {
                if !cell.has_tag_name((TABLE, "table-cell")) {
                    return Err(Error::Unrepresentable);
                }
                let current = value(cell, remaining)?;
                remaining = remaining
                    .checked_sub(current.as_ref().map_or(0, String::len))
                    .ok_or(Error::Limit)?;
                selected.push((cols, current));
            }
        }
        if active.is_empty() {
            continue;
        }
        if x < horizontal.end {
            return Err(Error::Unrepresentable);
        }
        let mut changes = BTreeMap::new();
        for r in active {
            for (cols, old) in &selected {
                for c in cols.clone() {
                    let quoted = input.starts_with('"');
                    let (text, separator) = take(&mut input)?;
                    let expected = if c + 1 < horizontal.end {
                        Some(b'\t')
                    } else if r + 1 < vertical.end {
                        Some(b'\n')
                    } else {
                        None
                    };
                    if separator != expected || quoted && !text.contains(['\t', '\r', '\n', '"']) {
                        return Err(Error::Unrepresentable);
                    }
                    let explicit = blank && r == vertical.start && c == horizontal.start;
                    if old.as_deref() == Some(text.as_ref())
                        || old.is_none() && text.is_empty() && !explicit
                    {
                        continue;
                    }
                    remaining = remaining
                        .checked_sub(size_of::<eoc_model::Cell>() + text.len())
                        .ok_or(Error::Limit)?;
                    changes
                        .entry(r)
                        .or_insert_with(BTreeMap::new)
                        .insert(c, text);
                }
            }
        }
        split(
            row,
            ROW_REPEAT,
            row_span,
            &changes,
            edits,
            |columns, local| {
                let mut next = 0;
                for cell in cells(row) {
                    let span = extent(cell, COLUMN_REPEAT, &mut next, COLUMNS)?;
                    split(cell, COLUMN_REPEAT, span, columns, local, |value, patch| {
                        set(cell, source, value, patch)
                    })?;
                }
                Ok(())
            },
        )?;
        if y >= vertical.end {
            return Ok(());
        }
    }
    Err(Error::Unrepresentable)
}

pub(super) fn write(source: Node<'_, '_>, mut input: &str, edits: &mut Edits) -> Result<()> {
    if source.has_tag_name((TABLE, "cell-range-source")) {
        return write_range(source, input, edits);
    }
    let empty = input.is_empty();
    for row in rows(table(source)?) {
        let mut finished = false;
        for cell in cells(row) {
            if positive(row, ROW_REPEAT)? != 1 || positive(cell, COLUMN_REPEAT)? != 1 {
                return Err(Error::Unrepresentable);
            }
            let (text, end) = take(&mut input)?;
            let previous = value(cell, MAX_EXPANDED_BYTES)?;
            if previous.as_deref().unwrap_or_default() != text.as_ref()
                || empty && previous.is_none()
            {
                set(cell, source, &text, edits)?;
            }
            match end {
                None => return Ok(()),
                Some(b'\n') => {
                    finished = true;
                    break;
                }
                _ => {}
            }
        }
        if !finished {
            return Err(Error::Unrepresentable);
        }
    }
    Err(Error::Unrepresentable)
}
