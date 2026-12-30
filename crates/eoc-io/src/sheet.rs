pub(crate) mod cache;
pub(crate) mod chart;
mod constraints;
pub(crate) mod convert;
pub(crate) mod formula;
pub(crate) mod order;
mod strings;
#[cfg(test)]
mod tests;
mod update;
mod workbook;

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{Cell, CellRange, DiagnosticKind, Location, Model, Object, ObjectId, Table};
use roxmltree::{Document, Node};

use crate::opc::{Builder, Opc};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Parts, Result, xml};
use strings::{cell_text, shared_strings, shared_value};
pub(crate) use strings::{decode as decode_name, encode as encode_name};
pub(crate) use update::reference;

pub(crate) const ROWS: u32 = 1_048_576;
pub(crate) const COLUMNS: u32 = 16_384;
pub(crate) const WORKSHEET: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";

pub(crate) fn blank(b: &mut Builder) -> Result<()> {
    let main = "xl/workbook.xml";
    let sheet = "xl/worksheets/sheet1.xml";
    let ns = b.class.sheet();
    let rel = b.class.rel();
    let class = b.class.as_str();
    b.main(
        main,
        format!(
            r#"<workbook xmlns="{ns}" xmlns:r="{rel}" conformance="{class}"><sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets></workbook>"#
        ),
    )?;
    b.part(
        sheet,
        WORKSHEET,
        format!(r#"<worksheet xmlns="{ns}"><sheetData/></worksheet>"#),
    )?;
    b.rel(main, "rId1", "worksheet", sheet)
}

pub(crate) fn children<'a, 'i>(
    parent: Node<'a, 'i>,
    name: &'static str,
) -> impl Iterator<Item = Node<'a, 'i>> {
    let namespace = parent.tag_name().namespace();
    xml::children(parent)
        .filter(move |child| child.has_tag_name(name) && child.tag_name().namespace() == namespace)
}

pub(crate) fn child<'a, 'i>(
    parent: Node<'a, 'i>,
    name: &'static str,
) -> Result<Option<Node<'a, 'i>>> {
    let mut matching = children(parent, name);
    let node = matching.next();
    if matching.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(node)
}

fn root<'a, 'i>(doc: &'a Document<'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    let node = doc.root_element();
    if !node.has_tag_name((ns, name)) {
        return Err(Error::InvalidXml);
    }
    Ok(node)
}

pub(crate) fn worksheets<'a>(book: &Opc<'a>) -> Result<(Document<'a>, Vec<String>)> {
    let doc = xml::parse(book.xml(book.main)?)?;
    let workbook = root(&doc, book.class.sheet(), "workbook")?;
    let sheets = child(workbook, "sheets")?.ok_or(Error::InvalidXml)?;
    let mut paths = Vec::new();
    let mut ids = BTreeSet::new();
    let mut rels = BTreeSet::new();
    for sheet in children(sheets, "sheet") {
        let id = number(sheet.attribute("sheetId").ok_or(Error::InvalidXml)?)?;
        if id == 0 || !ids.insert(id) || sheet.attribute("name").is_none_or(str::is_empty) {
            return Err(Error::InvalidXml);
        }
        let rel = sheet
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidXml)?;
        if !rels.insert(rel) {
            return Err(Error::InvalidPackage);
        }
        paths.push(book.related(book.main, rel, "worksheet")?);
    }
    if paths.is_empty() || paths.iter().collect::<BTreeSet<_>>().len() != paths.len() {
        return Err(Error::InvalidPackage);
    }
    Ok((doc, paths))
}

fn number(value: &str) -> Result<u32> {
    if !value.as_bytes().iter().all(u8::is_ascii_digit) {
        return Err(Error::InvalidXml);
    }
    value.parse().map_err(|_| Error::InvalidXml)
}

fn row_index(value: &str) -> Result<u32> {
    let row = number(value)?;
    if !(1..=ROWS).contains(&row) {
        return Err(Error::InvalidXml);
    }
    Ok(row - 1)
}

fn address(value: &str) -> Result<(u32, u32)> {
    let n = value.bytes().take_while(u8::is_ascii_uppercase).count();
    if !(1..=3).contains(&n) {
        return Err(Error::InvalidXml);
    }
    let column = value[..n]
        .bytes()
        .fold(0, |v, b| v * 26 + u32::from(b - b'A' + 1));
    if column > COLUMNS {
        return Err(Error::InvalidXml);
    }
    Ok((row_index(&value[n..])?, column - 1))
}

pub(crate) fn area(value: &str) -> Result<(Range<u32>, Range<u32>)> {
    let (first, last) = value.split_once(':').unwrap_or((value, value));
    let start = address(first)?;
    let end = address(last)?;
    if end.0 < start.0 || end.1 < start.1 {
        return Err(Error::InvalidXml);
    }
    Ok((start.0..end.0 + 1, start.1..end.1 + 1))
}

pub(crate) fn region(table: ObjectId, rows: Range<u32>, columns: Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

fn rows<'a, 'i>(data: Node<'a, 'i>) -> impl Iterator<Item = Result<(u32, Node<'a, 'i>)>> {
    let mut next = 0;
    children(data, "row").map(move |row| {
        let index = if let Some(value) = row.attribute("r") {
            row_index(value)?
        } else if let Some(value) = children(row, "c").find_map(|c| c.attribute("r")) {
            address(value)?.0
        } else {
            next
        };
        if index < next || index >= ROWS {
            return Err(Error::InvalidXml);
        }
        next = index + 1;
        Ok((index, row))
    })
}

fn cells<'a, 'i>(
    row: Node<'a, 'i>,
    index: u32,
) -> impl Iterator<Item = Result<(u32, Node<'a, 'i>)>> {
    let mut next = 0;
    children(row, "c").map(move |cell| {
        let (r, col) = cell
            .attribute("r")
            .map(address)
            .transpose()?
            .unwrap_or((index, next));
        if r != index || col < next || col >= COLUMNS {
            return Err(Error::InvalidXml);
        }
        next = col + 1;
        Ok((col, cell))
    })
}

pub(crate) fn merge_table(book: &Opc<'_>, index: usize) -> Result<Table> {
    let (_, paths) = worksheets(book)?;
    let ns = book.class.sheet();
    let path = paths.get(index).ok_or(Error::InvalidRange)?;
    let doc = xml::parse(book.xml(path)?)?;
    let sheet = root(&doc, ns, "worksheet")?;
    if child(sheet, "mergeCells")?.is_some_and(|node| children(node, "mergeCell").next().is_some())
    {
        return Err(Error::Unrepresentable);
    }
    let strings = book
        .single_related(book.main, "sharedStrings")?
        .map(|path| xml::parse(book.xml(&path)?))
        .transpose()?;
    let mut entries = shared_strings(strings.as_ref(), ns)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    read_table(
        sheet,
        |index, limit| shared_value(&mut entries, index, limit),
        &mut remaining,
        true,
    )
}

fn read_table(
    sheet: Node<'_, '_>,
    mut shared: impl FnMut(usize, usize) -> Result<String>,
    remaining: &mut usize,
    merge: bool,
) -> Result<Table> {
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut table = Table::new(ROWS, COLUMNS)?;
    for row in rows(data) {
        let (r, row) = row?;
        for cell in cells(row, r) {
            let (c, node) = cell?;
            *remaining = remaining
                .checked_sub(size_of::<Cell>())
                .ok_or(Error::Limit)?;
            let mut text = cell_text(node, &mut shared, *remaining)?;
            if merge {
                let kind = node.attribute("t").unwrap_or("n");
                if kind == "e"
                    || (child(node, "f")?.is_some()
                        && (child(node, "v")?.is_none() || (kind != "str" && text.is_empty())))
                {
                    return Err(Error::Unrepresentable);
                }
                if kind == "b" {
                    text = crate::merge::boolean(text.trim())?;
                } else if kind == "n" && !text.is_empty() {
                    crate::xml::finite_number(&text)?;
                }
            }
            *remaining = remaining.checked_sub(text.len()).ok_or(Error::Limit)?;
            table.set(
                r,
                c,
                Cell {
                    text,
                    ..Cell::default()
                },
            )?;
        }
    }
    Ok(table)
}

fn load_graphics(book: &Opc<'_>, path: &str, sheet: Node<'_, '_>) -> Result<()> {
    book.load_images(path, sheet)?;
    if let Some(drawing) = child(sheet, "drawing")? {
        let id = drawing
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidXml)?;
        let path = book.related(path, id, "drawing")?;
        let doc = xml::parse(book.xml(&path)?)?;
        let ns = match book.class {
            Conformance::Strict => "http://purl.oclc.org/ooxml/drawingml/spreadsheetDrawing",
            Conformance::Transitional => {
                "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing"
            }
        };
        book.load_images(&path, root(&doc, ns, "wsDr")?)?;
    }
    Ok(())
}

pub(crate) fn read_range(
    book: &Opc<'_>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let (workbook, paths) = worksheets(book)?;
    if workbook::structure_locked(workbook.root_element())? {
        model.report(DiagnosticKind::ProtectedStructure, Location::Document)?;
    }
    let ns = book.class.sheet();
    let mut targets = None;
    let styles = book.styles()?;
    let formats = constraints::formats(styles.as_ref().map(Document::root_element))?;
    let strings = OnceCell::new();
    let mut entries = Vec::new();
    for (index, path) in paths.iter().enumerate().take(range.end).skip(range.start) {
        let doc = xml::parse(book.xml(path)?)?;
        let sheet = root(&doc, ns, "worksheet")?;
        let mut available = *remaining;
        let table = read_table(
            sheet,
            |index, available| {
                if strings.get().is_none() {
                    let path = book
                        .single_related(book.main, "sharedStrings")?
                        .ok_or(Error::InvalidPackage)?;
                    let doc = xml::parse(book.xml(&path)?)?;
                    entries = shared_strings(Some(strings.get_or_init(|| doc)), ns)?;
                }
                shared_value(&mut entries, index, available)
            },
            &mut available,
            false,
        )?;
        load_graphics(book, path, sheet)?;
        let id = model.insert(Object::Table(table))?;
        constraints::report(model, id, &mut available, path, sheet, &entries, &formats)?;
        if let Some(links) = child(sheet, "hyperlinks")? {
            let names = match &targets {
                Some(names) => names,
                None => targets.insert(constraints::Targets::new(workbook.root_element())?),
            };
            names.report(model, id, book, index, path, links)?;
        }
        *remaining = available;
    }
    Ok(paths.len())
}

pub(crate) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    write_sheets(book, before, after, out, before.order(), after.order())
}

pub(crate) fn write_sheets(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
    original: &[ObjectId],
    current: &[ObjectId],
) -> Result<()> {
    let (main, paths) = worksheets(book)?;
    if paths.len() != original.len() {
        return Err(Error::Unrepresentable);
    }
    let ns = book.class.sheet();
    let source = book.single_related(book.main, "sharedStrings")?;
    let strings = source
        .as_deref()
        .map(|path| xml::parse(book.xml(path)?))
        .transpose()?;
    let shared = shared_strings(strings.as_ref(), ns)?;
    let mut counts_changed = false;
    let structural = original != current;
    let destinations = if structural {
        workbook::rewrite(
            book,
            main.root_element(),
            &paths,
            before,
            after,
            out,
            &mut counts_changed,
        )?
    } else {
        paths.iter().cloned().enumerate().collect()
    };
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut bytes_left = MAX_EXPANDED_BYTES;
    for ((index, path), &id) in destinations.iter().zip(current) {
        let source_id = original[*index];
        let (Object::Table(old), Object::Table(new)) =
            (before.object(source_id)?, after.object(id)?)
        else {
            return Err(Error::Unrepresentable);
        };
        if after.object_style(id)?.is_some() {
            return Err(Error::Unrepresentable);
        }
        for (_, cell) in new.cells() {
            remaining = remaining
                .checked_sub(size_of::<Cell>())
                .and_then(|v| v.checked_sub(cell.text.len()))
                .ok_or(Error::Limit)?;
        }
        if old != new || source_id != id {
            let original = book.xml(&paths[*index])?;
            let mut xml = if old != new {
                let (changed, strings_changed) = update::table(original, ns, old, new, &shared)?;
                counts_changed |= strings_changed;
                changed
            } else {
                original.to_owned()
            };
            if source_id != id {
                xml = workbook::clear_selection(xml, ns)?;
            }
            bytes_left = bytes_left.checked_sub(xml.len()).ok_or(Error::Limit)?;
            if source_id == id {
                out.set(path, xml)?;
            } else {
                out.add(path, xml)?;
            }
        }
    }
    if counts_changed && let (Some(path), Some(strings)) = (source, strings) {
        let mut edits = xml::Edits::default();
        for name in ["count", "uniqueCount"] {
            if let Some(attr) = strings.root_element().attribute_node(name) {
                edits.replace(attr.range(), String::new());
            }
        }
        out.set(&path, edits.apply(strings.input_text())?)?;
    }
    Ok(())
}
