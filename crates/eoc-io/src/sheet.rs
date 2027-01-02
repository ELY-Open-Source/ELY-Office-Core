mod annotations;
pub(crate) mod cache;
pub(crate) mod chart;
mod constraints;
mod controls;
pub(crate) mod convert;
mod copies;
pub(crate) mod drawings;
mod dynamic;
mod filters;
pub(crate) mod formula;
mod group_write;
mod groups;
mod guard;
mod hyperlinks;
pub(crate) mod iso;
mod pivot;
mod print;
pub(crate) mod settings;
pub(crate) mod signs;
mod slicers;
pub(crate) use print::names as print_names;
pub(crate) use slicers::shows_slicer;
mod structured;
pub(crate) use metadata::{Names, record as record_sheet};
pub(crate) mod links;
mod metadata;
pub(crate) mod notes;
pub(crate) mod order;
pub(crate) mod strings;
pub(crate) mod styles;
#[cfg(test)]
mod tests;
mod tracks;
mod typed;
mod update;
pub(crate) mod workbook;

use std::cell::OnceCell;
use std::collections::BTreeSet;
use std::ops::Range;
pub(crate) use styles::Face;

use eoc_model::memory::{self, Category, Charge};
use eoc_model::quota::{self, Quota};
use eoc_model::{
    Cell, CellRange, DiagnosticKind, Location, Model, Object, ObjectId, Settlement, TabKind, Table,
};
use roxmltree::{Document, Node};

use crate::opc::{Builder, Opc};
use crate::settle::Waiting;
use crate::xml::blocks::{Blocks, List, in_frame};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, MAX_PACKAGE_BYTES, Parts, Result, xml};
pub(crate) use annotations::holds_sparklines;
use strings::{Strings, cell_text, shared_strings, shared_value};
pub(crate) use strings::{decode as decode_name, encode as encode_name};
pub(crate) use update::reference;

pub(crate) const ROWS: u32 = 1_048_576;
pub(crate) const COLUMNS: u32 = 16_384;
pub(crate) const WORKSHEET: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml";

/// Size of one stored indent level.
pub(crate) fn indent() -> u32 {
    styles::INDENT
}

/// The width of a column in digits, kept to 1/256 as Excel writes it.
pub(crate) fn column_emu(width: f64) -> Result<u64> {
    if !width.is_finite() || width <= 0.0 || width > 256.0 {
        return Err(Error::InvalidXml);
    }
    eoc_model::width_from_digits((width * 256.0).round() as u64).ok_or(Error::InvalidXml)
}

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
        format!("{}<sheetData/></worksheet>", start(ns)),
    )?;
    b.rel(main, "rId1", "worksheet", sheet)
}

/// A new worksheet up to its columns. Without a view Excel scales the heights of its rows by the
/// resolution of the screen.
fn start(ns: &str) -> String {
    format!(r#"<worksheet xmlns="{ns}"><sheetViews><sheetView workbookViewId="0"/></sheetViews>"#)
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

// Excel writes an empty f with ca into every cell that a volatile array fills.
fn spill_mark(node: Node<'_, '_>) -> bool {
    node.has_tag_name("f")
        && node.has_attribute("ca")
        && node.attributes().len() == 1
        && node.first_element_child().is_none()
        && node.text().is_none_or(|text| text.trim().is_empty())
}

/// The formula element of a cell, without the mark of a volatile array above it.
fn own_formula<'a, 'i>(cell: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    Ok(child(cell, "f")?.filter(|f| !spill_mark(*f)))
}

fn root<'a, 'i>(doc: &'a Document<'i>, ns: &str, name: &str) -> Result<Node<'a, 'i>> {
    let node = doc.root_element();
    if !node.has_tag_name((ns, name)) {
        return Err(Error::InvalidXml);
    }
    Ok(node)
}

/// The `sheet` elements of a workbook with their parts. Only worksheets have no kind.
pub(crate) struct Tabs<'a, 'i> {
    pub all: Vec<(Node<'a, 'i>, Option<TabKind>, String)>,
}

impl<'a, 'i> Tabs<'a, 'i> {
    pub fn read(book: &Opc<'_>, workbook: Node<'a, 'i>) -> Result<Self> {
        let sheets = child(workbook, "sheets")?.ok_or(Error::InvalidXml)?;
        let all = children(sheets, "sheet")
            .map(|sheet| {
                let id = sheet
                    .attribute((book.class.rel(), "id"))
                    .ok_or(Error::InvalidXml)?;
                let (kind, path) = book.tab(id)?;
                Ok((sheet, kind, path))
            })
            .collect::<Result<_>>()?;
        Ok(Self { all })
    }

    pub fn worksheets(&self) -> impl Iterator<Item = Node<'a, 'i>> + '_ {
        self.all
            .iter()
            .filter(|(_, kind, _)| kind.is_none())
            .map(|(node, ..)| *node)
    }

    /// The tab index of each worksheet.
    pub fn positions(&self) -> Vec<usize> {
        (0..self.all.len())
            .filter(|&at| self.all[at].1.is_none())
            .collect()
    }
}

/// The workbook and the parts of its worksheets. Other tabs are left out.
pub(crate) fn worksheets<'a>(book: &Opc<'a>) -> Result<(Document<'a>, Vec<String>)> {
    let doc = xml::parse(book.xml(book.main)?)?;
    let workbook = root(&doc, book.class.sheet(), "workbook")?;
    let tabs = Tabs::read(book, workbook)?;
    let mut paths = Vec::new();
    let mut parts = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut rels = BTreeSet::new();
    for (sheet, kind, path) in tabs.all {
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
        if !parts.insert(path.clone()) {
            return Err(Error::InvalidPackage);
        }
        if kind.is_none() {
            paths.push(path);
        }
    }
    if parts.is_empty() {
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

pub(crate) fn address(value: &str) -> Result<(u32, u32)> {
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

pub(crate) fn rows<'a, 'i>(
    data: Node<'a, 'i>,
) -> impl Iterator<Item = Result<(u32, Node<'a, 'i>)>> {
    rows_from(data, 0)
}

/// Rows of one block. First is the row an unnumbered leading row would take.
fn rows_from<'a, 'i>(
    data: Node<'a, 'i>,
    first: u32,
) -> impl Iterator<Item = Result<(u32, Node<'a, 'i>)>> {
    let mut next = first;
    children(data, "row").enumerate().map(move |(step, row)| {
        if step % 128 == 127 {
            crate::stream::checkpoint()?;
        }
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

/// Whether any of the ascending rows lies in a block.
fn touches(rows: &[u32]) -> impl Fn(Range<u32>) -> bool + '_ {
    move |block| {
        let index = rows.partition_point(|&row| row < block.start);
        rows.get(index).is_some_and(|&row| row < block.end)
    }
}

/// Visits every formula that names the cells it fills, with its shared group.
fn filled(
    body: &Blocks<'_>,
    frame: Node<'_, '_>,
    ns: &str,
    mut visit: impl FnMut(&str, Option<u32>) -> Result<()>,
) -> Result<()> {
    if let Some(list) = body.filled() {
        return list.iter().try_for_each(|f| visit(&f.cells, f.shared));
    }
    body.visit("", frame, |sheet, first, _| {
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        for f in data
            .descendants()
            .filter(|n| n.has_tag_name((ns, "f")) && xml::selected(*n))
        {
            if let Some(cells) = f.attribute("ref") {
                let shared = (f.attribute("t") == Some("shared"))
                    .then(|| f.attribute("si")?.parse::<u32>().ok())
                    .flatten();
                visit(cells, shared)?;
            }
        }
        Ok(first)
    })
}

pub(crate) fn cells<'a, 'i>(
    row: Node<'a, 'i>,
    index: u32,
) -> impl Iterator<Item = Result<(u32, Node<'a, 'i>)>> {
    let mut next = 0;
    children(row, "c").enumerate().map(move |(step, cell)| {
        if step % 512 == 511 {
            crate::stream::checkpoint()?;
        }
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
    let (workbook, paths) = worksheets(book)?;
    let ns = book.class.sheet();
    let path = paths.get(index).ok_or(Error::InvalidRange)?;
    let source = book.xml(path)?;
    let blocks = Blocks::split(source, List::Rows)?;
    let frame = blocks.frame();
    let doc = blocks.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let visible = crate::merge::Projection::new(&tracks::geometry(source, ns)?);
    if let Some(list) = child(sheet, "mergeCells")? {
        for node in children(list, "mergeCell") {
            let (rows, columns) = area(node.attribute("ref").ok_or(Error::InvalidXml)?)?;
            if visible.intersects(rows, columns) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    let mut pending = false;
    if let Some(calc) = child(workbook.root_element(), "calcPr")? {
        pending = constraints::flag(calc, "fullCalcOnLoad")? == Some(true)
            || constraints::flag(calc, "calcCompleted")? == Some(false);
    }
    if let Some(calc) = child(sheet, "sheetCalcPr")? {
        pending |= constraints::flag(calc, "fullCalcOnLoad")? == Some(true);
    }
    let strings = book
        .single_related(book.main, "sharedStrings")?
        .map(|path| book.xml(&path))
        .transpose()?;
    let entries = shared_strings(strings, ns, None)?;
    let system = settings::read(book)?.date_system;
    let mut remaining = quota::limit(Quota::MemoryBytes) as usize;
    let mut lookup = |index, limit| shared_value(&entries, index, limit);
    let mut table = Table::new(ROWS, COLUMNS)?;
    let mut held = Held::new(remaining);
    blocks.visit(path, sheet, |rows, first, _| {
        let (block, merge) = ((rows, first), Some((&visible, pending)));
        let next = read_rows(
            block,
            &mut table,
            &mut lookup,
            &mut remaining,
            merge,
            system,
        )?;
        held.charge(remaining)?;
        Ok(next)
    })?;
    Ok(table)
}

/// Names the memory quota when decoded cells or strings have used it up.
fn over_memory(error: Error) -> Error {
    if error != Error::Limit {
        return error;
    }
    let past = quota::limit(Quota::MemoryBytes).saturating_add(1);
    quota::admit(Quota::MemoryBytes, past).map_or_else(Error::from, |()| error)
}

/// Charges the ledger for what a budget of decoded bytes has spent so far.
struct Held {
    charged: usize,
    room: Charge,
}

impl Held {
    fn new(budget: usize) -> Self {
        Self {
            charged: budget,
            room: Charge::default(),
        }
    }

    fn charge(&mut self, left: usize) -> Result<()> {
        let spent = self.charged.saturating_sub(left) as u64;
        self.room.merge(memory::reserve(Category::Model, spent)?);
        self.charged = left;
        Ok(())
    }
}

#[cfg(test)]
fn read_table(
    sheet: Node<'_, '_>,
    mut shared: impl FnMut(usize, usize) -> Result<String>,
    remaining: &mut usize,
    merge: Option<(&crate::merge::Projection, bool)>,
    system: eoc_model::DateSystem,
) -> Result<Table> {
    let mut table = Table::new(ROWS, COLUMNS)?;
    let block = (sheet, 0);
    read_rows(block, &mut table, &mut shared, remaining, merge, system)?;
    Ok(table)
}

/// Reads one block and returns the row after it.
fn read_rows(
    (sheet, first): (Node<'_, '_>, u32),
    table: &mut Table,
    shared: &mut impl FnMut(usize, usize) -> Result<String>,
    remaining: &mut usize,
    merge: Option<(&crate::merge::Projection, bool)>,
    system: eoc_model::DateSystem,
) -> Result<u32> {
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    let mut next = first;
    for row in rows_from(data, first) {
        let (r, row) = row?;
        next = r + 1;
        let target = match merge {
            Some((visible, _)) => visible.rows.index(r),
            None => Some(r),
        };
        for cell in cells(row, r) {
            let (c, node) = cell?;
            let Some(r) = target else { continue };
            let c = if let Some((visible, _)) = merge {
                let Some(index) = visible.columns.index(c) else {
                    continue;
                };
                index
            } else {
                c
            };
            *remaining = remaining
                .checked_sub(Table::CELL_BYTES)
                .ok_or(Error::Limit)?;
            let mut text = cell_text(node, shared, *remaining)?;
            if let Some((_, pending)) = merge {
                let kind = strings::kind(node);
                if kind == "e" {
                    return Err(Error::Unrepresentable);
                }
                if let Some(f) = child(node, "f")?
                    && (pending
                        || constraints::flag(f, "ca")? == Some(true)
                        || child(node, "v")?.is_none()
                        || !matches!(kind, "n" | "b" | "str" | "d")
                        || (kind != "str" && text.is_empty())
                        || (f.text().is_none_or(|s| s.trim().is_empty())
                            && f.attribute("t") != Some("shared")))
                {
                    return Err(Error::Unrepresentable);
                }
                if kind == "b" {
                    text = crate::merge::boolean(text.trim())?;
                } else if kind == "n" && !text.is_empty() {
                    crate::xml::finite_number(&text)?;
                } else if kind == "d" && !text.is_empty() {
                    iso::date(&text, system)?;
                }
            }
            *remaining = remaining.checked_sub(text.len()).ok_or(Error::Limit)?;
            let value = if merge.is_some() {
                eoc_model::CellValue::Text(text.clone())
            } else {
                typed::read(node, &text, system)?
            };
            if let eoc_model::CellValue::Boolean(on) = value {
                text = eoc_model::logical_text(on).into();
            }
            table.set_typed(
                r,
                c,
                Cell {
                    text,
                    ..Cell::default()
                },
                value,
            )?;
        }
    }
    Ok(next)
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

/// `loaded` begins at the worksheet `start` of the file. A chart binds to worksheets of its own batch.
/// `settle_drawings` completes one that shows cells of another batch.
pub(crate) fn load_drawings(
    model: &mut Model,
    start: usize,
    loaded: &[ObjectId],
    mut read: impl FnMut(usize, &[(ObjectId, &str)], &mut usize) -> Result<Vec<eoc_model::SheetDrawing>>,
    remaining: &mut usize,
) -> Result<()> {
    // A worksheet without a usable name or visibility has no record, so no chart can name it.
    let names: Vec<_> = loaded
        .iter()
        .filter_map(|&id| Some((id, model.sheet(id)?.name.clone())))
        .collect();
    let sheets: Vec<_> = names
        .iter()
        .map(|(id, name)| (*id, name.as_str()))
        .collect();
    for (index, &id) in loaded.iter().enumerate() {
        let drawings = read(start + index, &sheets, remaining)?;
        if drawings.is_empty() {
            continue;
        }
        let Object::Table(table) = model.object(id)? else {
            return Err(Error::InvalidPackage);
        };
        let mut table = table.clone();
        controls::report(model, id, &drawings)?;
        table.set_drawings(drawings)?;
        model.replace(id, Object::Table(table))?;
    }
    Ok(())
}

pub(crate) type SettledDrawings = Vec<(ObjectId, Vec<eoc_model::SheetDrawing>)>;

/// Reads the charts again that named a worksheet loaded later, now with every name.
pub(crate) fn settle_drawings(
    model: &Model,
    mut read: impl FnMut(usize, &[(ObjectId, &str)], &mut usize) -> Result<Vec<eoc_model::SheetDrawing>>,
    remaining: &mut usize,
) -> Result<SettledDrawings> {
    let waits = |id| match model.object(id) {
        Ok(Object::Table(table)) => table.drawings().iter().any(|d| d.untracked),
        _ => false,
    };
    let mut settled = Vec::new();
    if !model.order().iter().any(|&id| waits(id)) {
        return Ok(settled);
    }
    let order = model.order().iter();
    let sheets: Vec<_> = order
        .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect();
    for (index, &id) in model.order().iter().enumerate() {
        if waits(id) {
            settled.push((id, read(index, &sheets, remaining)?));
        }
    }
    Ok(settled)
}

pub(crate) fn late_drawings(
    book: &Opc<'_>,
    model: &Model,
    remaining: &mut usize,
) -> Result<SettledDrawings> {
    let (_, paths) = worksheets(book)?;
    let mut pictures = std::collections::BTreeMap::new();
    let read = |index: usize, sheets: &[(ObjectId, &str)], remaining: &mut usize| {
        let path = paths.get(index).ok_or(Error::SourceChanged)?;
        let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        let sheet = root(&doc, book.class.sheet(), "worksheet")?;
        drawings::read(book, path, sheet, sheets, &mut pictures, remaining)
    };
    settle_drawings(model, read, remaining)
}

/// The charts of chart sheets, once every worksheet has its name.
pub(crate) fn tab_drawings(
    book: &Opc<'_>,
    model: &Model,
    remaining: &mut usize,
) -> Result<Vec<(String, Vec<eoc_model::SheetDrawing>)>> {
    let sheets: Vec<_> = model
        .order()
        .iter()
        .filter_map(|&id| Some((id, model.sheet(id)?.name.as_str())))
        .collect();
    let mut pictures = std::collections::BTreeMap::new();
    let mut found = Vec::new();
    for tab in model.other_tabs() {
        if tab.kind != TabKind::Chart || !tab.drawings.is_empty() {
            continue;
        }
        let doc = xml::parse(book.xml(&tab.part)?)?;
        let sheet = root(&doc, book.class.sheet(), "chartsheet")?;
        let drawings = drawings::read(book, &tab.part, sheet, &sheets, &mut pictures, remaining)?;
        found.push((tab.part.clone(), drawings));
    }
    Ok(found)
}

/// `frame` is the worksheet without its rows. Places count in the whole part.
fn annotate(
    book: &Opc<'_>,
    model: &mut Model,
    (id, path, frame): (ObjectId, &str, &str),
    remaining: &mut usize,
    dxfs: &annotations::Differentials,
    complete: bool,
) -> Result<()> {
    let doc = xml::parse(frame)?;
    let sheet = root(&doc, book.class.sheet(), "worksheet")?;
    let start = sheet.range().start;
    let end = book.xml(path)?.len() - (frame.len() - sheet.range().end);
    let place = (path, start..end);
    annotations::read(model, id, place, sheet, remaining, dxfs, complete).map_err(over_memory)
}

pub(crate) fn read_range(
    book: &Opc<'_>,
    range: Range<usize>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<usize> {
    let (workbook, paths) = worksheets(book)?;
    model.set_calculation_settings(settings::read(book)?)?;
    let (structure, key) = guard::structure(workbook.root_element())?;
    model.set_structure_protection(structure)?;
    model.set_protection_key(None, key)?;
    let ns = book.class.sheet();
    let mut targets = None;
    let root_node = workbook.root_element();
    let every = Tabs::read(book, root_node)?;
    let tabs = every.worksheets().collect::<Vec<_>>();
    let positions = every.positions();
    let start = range.start;
    links::read(book, model)?;
    if start == 0 {
        for (cache, items) in slicers::gaps(book)? {
            model.set_slicer_gaps(&cache, items);
        }
    }
    let mut names = metadata::Names::default();
    for &tab in tabs.iter().take(start) {
        names.skip(&crate::conversion::sheets::xlsx_sheet(tab));
    }
    let mut loaded = Vec::new();
    let mut unsigned = Vec::new();
    let mut annotated = Vec::new();
    let mut drawn = std::collections::BTreeMap::new();
    model.allow_cell_threads();
    let mut notes = notes::Reader::default();
    let mut deferred = cache::deferred::Reader::new(root_node)?;
    let styles = book.styles()?;
    let root_style = styles.as_ref().map(Document::root_element);
    let mut formats = constraints::formats(root_style)?;
    formats.set_colors(styles::Colors::read(book, root_style)?)?;
    if start == 0 {
        let looks = slicers::looks(root_style, &formats.looks.colors())?;
        model.set_slicer_looks(looks.slicers);
        model.set_timeline_looks(looks.timelines);
    }
    model.set_character_widths(true);
    model.set_plain_bold(formats.plain().bold);
    model.set_plain_of_office(formats.plain_of_office());
    if let Some(palette) = formats.looks.colors().palette() {
        model.set_sheet_palette(palette);
    }
    model.set_table_styles(styles::table_styles(root_style, &formats.looks.colors())?);
    let text = formats.plain().defaults();
    if text != eoc_model::Format::default() {
        model.set_document_format(Some(text))?;
    }
    let plain = formats.plain().clone();
    let fonts = strings::Fonts {
        colors: formats.looks.colors(),
        plain: &plain,
    };
    let dxfs = annotations::Differentials::read(styles.as_ref().map(Document::root_element))?;
    let metadata = dynamic::Metadata::read(book)?;
    let strings = OnceCell::new();
    let mut held = Held::new(*remaining);
    for (index, path) in paths.iter().enumerate().take(range.end).skip(range.start) {
        let body = Blocks::split(book.xml(path)?, List::Rows)?;
        let frame = body.frame();
        let doc = body.parse(&frame)?;
        let sheet = root(&doc, ns, "worksheet")?;
        child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut available = *remaining;
        let mut table = Table::new(ROWS, COLUMNS)?;
        let mut lookup = |index, available| {
            if strings.get().is_none() {
                let path = book
                    .single_related(book.main, "sharedStrings")?
                    .ok_or(Error::InvalidPackage)?;
                let _ = strings.set(shared_strings(Some(book.xml(&path)?), ns, Some(&fonts))?);
            }
            shared_value(strings.get().map_or(&[], |s: &Strings| s), index, available)
        };
        let system = model.calculation_settings().date_system;
        formats.load_columns(sheet)?;
        let mut geometry = tracks::Reader::new(sheet, &formats)?;
        let mut groups = groups::Reader::new(available);
        body.visit(path, sheet, |rows, first, _| {
            let block = (rows, first);
            let next = read_rows(block, &mut table, &mut lookup, &mut available, None, system)
                .map_err(over_memory)?;
            if body.is_split() {
                book.load_images(path, rows)?;
            }
            let entries = strings.get().map_or(&[][..], |s: &Strings| s);
            strings::record_runs(block, &mut table, entries, &fonts, &mut available)
                .map_err(over_memory)?;
            formats.load_rows(rows, first)?;
            geometry.rows(rows, first, &mut table, &formats)?;
            groups.rows(rows, first, &metadata).map_err(over_memory)?;
            held.charge(available)?;
            Ok(next)
        })?;
        load_graphics(book, path, sheet)?;
        geometry.finish(sheet, &mut table, &formats)?;
        typed::merges(sheet, &mut table)?;
        filters::worksheet(sheet, &mut table, system)?;
        structured::read(book, path, sheet, &mut table, system, &mut available)
            .map_err(over_memory)?;
        let arrays = groups
            .finish(&mut table, &mut available)
            .map_err(over_memory)?;
        let colors = formats.looks.colors();
        let (unknown_print, printer) =
            print::read(book, path, sheet, &mut table, &colors, &mut available)
                .map_err(over_memory)?;
        let id = model.insert(Object::Table(table))?;
        let links = hyperlinks::read(book, path, sheet, id, &mut available).map_err(over_memory)?;
        if !links.is_empty() {
            let Object::Table(table) = model.object(id)? else {
                return Err(Error::InvalidPackage);
            };
            let mut table = table.clone();
            table.set_links(links)?;
            model.replace(id, Object::Table(table))?;
        }
        if unknown_print {
            model.report(DiagnosticKind::UnknownLayoutOption, Location::Object(id))?;
        }
        // The file keeps them. They change nothing that a page shows. An empty part holds no settings.
        if let Some((part, size)) = printer.filter(|(_, size)| *size > 0) {
            let place = Location::Source {
                part: part.into(),
                bytes: 0..size,
                object: Some(id),
            };
            model.report(DiagnosticKind::UnknownLayoutOption, place)?;
        }
        loaded.push(id);
        unsigned.push((id, arrays));
        if !body.rewritable() {
            model.report(DiagnosticKind::UnsupportedObject, Location::Object(id))?;
        }
        if annotations::present(sheet) {
            annotated.push((id, path, body.frame()));
        }
        if child(sheet, "drawing")?.is_some() || child(sheet, "legacyDrawing")?.is_some() {
            drawn.insert(index, body.frame());
        }
        metadata::record(
            &mut names,
            model,
            id,
            book.main,
            tabs[index],
            crate::conversion::sheets::xlsx_sheet(tabs[index]),
            tracks::protection(sheet)?,
        )?;
        if model.sheet(id).is_some() {
            model.set_sheet_permissions(id, tracks::permissions(sheet)?)?;
            model.set_protection_key(Some(id), tracks::key(sheet)?)?;
        }
        let mut report = constraints::Report::new(model, id, sheet)?;
        let entries = strings.get().map_or(&[][..], |s| s);
        body.visit(path, sheet, |rows, first, place| {
            let block = (rows, first, place);
            report
                .rows(model, block, (entries, &metadata), &formats)
                .map_err(over_memory)
        })?;
        let marked = report.finish(model, sheet)?;
        deferred.sheet(id, sheet, marked)?;
        notes
            .read(book, path, sheet, id, model, &mut available)
            .map_err(over_memory)?;
        if let Some(links) = child(sheet, "hyperlinks")? {
            let known = match &targets {
                Some(known) => known,
                None => targets.insert(constraints::Targets::new(workbook.root_element())?),
            };
            known.report(model, id, book, positions[index], path, links)?;
        }
        *remaining = available;
        held.charge(available)?;
    }
    deferred.finish(book, &paths, start, &loaded, model)?;
    if start == 0 {
        metadata::other_tabs(book, model, &every)?;
    }
    let scopes = (positions.as_slice(), every.all.len());
    metadata::defined_names(root_node, model, start, &loaded, scopes, remaining)
        .map_err(over_memory)?;
    structured::validate(model)?;
    signs::read(model, &unsigned)?;
    // Sparklines and reports may point at a later sheet in this batch.
    let complete = start == 0 && loaded.len() == tabs.len();
    for (id, path, frame) in annotated {
        annotate(book, model, (id, path, &frame), remaining, &dxfs, complete)?;
    }
    let mut pictures = std::collections::BTreeMap::new();
    load_drawings(
        model,
        start,
        &loaded,
        |index, sheets, remaining| {
            let Some(frame) = drawn.get(&index) else {
                return Ok(Vec::new());
            };
            let doc = xml::parse(frame)?;
            let sheet = root(&doc, ns, "worksheet")?;
            let own = loaded[index - start];
            let path = &paths[index];
            let mut all = drawings::read(book, path, sheet, sheets, &mut pictures, remaining)
                .map_err(over_memory)?;
            let controls = controls::read(book, path, sheet, own, sheets, remaining);
            all.extend(controls.map_err(over_memory)?);
            Ok(all)
        },
        remaining,
    )?;
    if complete {
        for (part, drawings) in tab_drawings(book, model, remaining).map_err(over_memory)? {
            model.set_tab_drawings(&part, drawings)?;
        }
    }
    let sheets = loaded.iter().copied().zip(paths.iter().skip(start));
    let sheets: Vec<_> = sheets.collect();
    pivot::read(book, model, &sheets, &paths, remaining).map_err(over_memory)?;
    if complete {
        eoc_table::slicers::drop_sorted_orders(model)?;
    }
    if complete {
        let hints = crate::opc::chain::hints(book, &tabs, &loaded, model)?;
        *remaining = remaining
            .checked_sub(
                hints
                    .len()
                    .checked_mul(size_of::<eoc_model::CellAddress>())
                    .ok_or(Error::Limit)?,
            )
            .ok_or_else(|| over_memory(Error::Limit))?;
        model.record_calculation_chain(hints)?;
    }
    Ok(paths.len())
}

/// Reads again, now against every sheet, what waited for a sheet that was loaded later.
pub(crate) fn settle(
    book: &Opc<'_>,
    model: &mut Model,
    remaining: &mut usize,
) -> Result<Settlement> {
    let waiting = Waiting::take(model)?;
    if waiting.tables.is_empty() {
        return Ok(Settlement::default());
    }
    let (_, paths) = worksheets(book)?;
    let order = model.order().to_vec();
    let styles = book.styles()?;
    let dxfs = annotations::Differentials::read(styles.as_ref().map(Document::root_element))?;
    for (id, path) in order.iter().zip(&paths) {
        if !waiting.lacks_annotations(*id) {
            continue;
        }
        let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        annotate(book, model, (*id, path, &frame), remaining, &dxfs, true)?;
    }
    let sheets = order.iter().copied().zip(&paths);
    let sheets: Vec<_> = sheets
        .filter(|(id, _)| waiting.tables.contains(id))
        .collect();
    pivot::read(book, model, &sheets, &paths, remaining).map_err(over_memory)?;
    eoc_table::slicers::drop_sorted_orders(model)?;
    waiting.finish(model)
}

pub(crate) fn metadata_changed(before: &Model, after: &Model) -> bool {
    after.order().iter().any(|&id| {
        let title = |model: &Model| {
            model
                .sheet(id)
                .map(|tab| (tab.name.clone(), tab.visibility))
        };
        title(before) != title(after)
    })
}

pub(crate) fn write(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    write_sheets(book, before, after, out, before.order(), after.order())
}

pub(crate) fn write_tables(
    book: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    pivot::write(book, before, after, out)?;
    write_structured(book, before, after, out)?;
    slicers::sources(book, before, after, out)?;
    slicers::times(book, before, after, out)?;
    slicers::lists(book, out)?;
    notes::write(Some(book), before, after, out)
}

fn write_structured(book: &Opc<'_>, before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    if !after.order().iter().chain(before.order()).any(|&id| {
        [before, after].iter().any(
            |m| matches!(m.object(id),Ok(Object::Table(t)) if !t.structured_tables().is_empty()),
        )
    }) {
        return Ok(());
    }
    let current = Opc::open(out)?;
    let (_, paths) = worksheets(&current)?;
    if paths.len() != after.order().len() {
        return Err(Error::Unrepresentable);
    }
    let queried = structured::queried(book, &paths)? || structured::queried(&current, &paths)?;
    let mut changed = Vec::new();
    for (&id, path) in after.order().iter().zip(&paths) {
        let old = match before.object(id) {
            Ok(Object::Table(t)) => Some(signs::lowered(before, id, t)?),
            Err(eoc_model::ModelError::MissingObject(_)) => None,
            _ => return Err(Error::Unrepresentable),
        };
        let Object::Table(t) = after.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let t = signs::lowered(after, id, t)?;
        if old.as_ref().is_some_and(|a| {
            a.structured_tables() == t.structured_tables() && a.filters() == t.filters()
        }) || old.is_none() && t.structured_tables().is_empty()
        {
            continue;
        }
        let source = out.text(path)?.to_owned();
        let xml = structured::write(book, out, path, old.as_deref(), &t, source)?;
        out.set(path, xml)?;
        changed.push((path, t));
    }
    if !changed.is_empty() {
        let next = Opc::open(out)?;
        let mut remaining = MAX_EXPANDED_BYTES;
        let system = after.calculation_settings().date_system;
        for (path, t) in changed {
            let frame = Blocks::split(next.xml(path)?, List::Rows)?.frame();
            let doc = xml::parse(&frame)?;
            let sheet = root(&doc, next.class.sheet(), "worksheet")?;
            let mut saved = t.as_ref().clone();
            saved.set_filters(Vec::new())?;
            saved.set_structured_tables(Vec::new())?;
            structured::read(&next, path, sheet, &mut saved, system, &mut remaining)?;
            if !structured::stored(saved.structured_tables())?
                .eq(&structured::stored(t.structured_tables())?)
            {
                return Err(Error::Unrepresentable);
            }
            let written = saved.filters().iter().filter(|f| f.table_id.is_some());
            let expected = t.filters().iter().filter(|f| f.table_id.is_some());
            if written
                .map(|f| (&f.table_id, &f.criteria))
                .ne(expected.map(|f| (&f.table_id, &f.criteria)))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if queried {
        let places = after.order().iter().zip(&paths);
        let places = places.filter_map(|(&id, path)| Some((after.tab_index(id)?, path.as_str())));
        let places: Vec<_> = places.collect();
        if let Some(workbook) = structured::names(book, &Opc::open(out)?, &places)? {
            out.set(book.main, workbook)?;
        }
    }
    Ok(())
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
    let strings = source.as_deref().map(|path| book.xml(path)).transpose()?;
    let shared = shared_strings(strings, ns, None)?;
    let text = update::Text {
        system: after.calculation_settings().date_system,
        default: after.default_format().clone(),
    };
    let mut counts_changed = false;
    let sheet_styles = book.styles()?;
    let dxfs = annotations::Differentials::output(
        sheet_styles.as_ref().map(Document::root_element),
        ns,
        after,
    )?;
    let colors = styles::Colors::read(book, sheet_styles.as_ref().map(Document::root_element))?;
    let structural = original != current || metadata_changed(before, after);
    let destinations = if structural {
        annotations::bindings(before, after)?;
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
    let mut bytes_left = MAX_PACKAGE_BYTES;
    let mut copied = Vec::new();
    let mut inserted = Vec::new();
    metadata::write_names(before, after, out, book.main)?;
    guard::write_structure(before, after, book.main, ns, out)?;
    let original_xml = |owner| {
        let i = original
            .iter()
            .position(|&id| id == owner)
            .ok_or(Error::Unrepresentable)?;
        book.xml(&paths[i])
    };
    let sheets: Vec<_> = original
        .iter()
        .filter_map(|&id| Some((id, before.sheet(id)?.name.as_str())))
        .collect();
    let renamed: Vec<_> = current
        .iter()
        .filter_map(|&id| Some((id, after.sheet(id)?.name.as_str())))
        .collect();
    for ((index, path), &id) in destinations.iter().zip(current) {
        let Object::Table(own) = after.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        let new = signs::lowered(after, id, own)?;
        let new = new.as_ref();
        if after.object_style(id)?.is_some() {
            return Err(Error::Unrepresentable);
        }
        let protection = after.sheet(id).map(|s| s.protection).unwrap_or_default();
        let permissions = after.sheet_permissions(id);
        let key = after.protection_key(Some(id));
        let xml = if *index == usize::MAX {
            let empty = Table::new(ROWS, COLUMNS)?;
            let base = format!("{}<sheetData/></worksheet>", start(ns));
            let (xml, changed) = update::table(&base, ns, &empty, new, &shared, &text)?;
            counts_changed |= changed;
            let xml = tracks::write(&empty, new, Default::default(), protection, ns, &xml)?;
            let xml = tracks::permit(xml, ns, protection, permissions)?;
            match key {
                Some(_) => guard::sheet_key(xml, ns, key)?,
                None => xml,
            }
        } else {
            let source_id = *original.get(*index).ok_or(Error::InvalidPackage)?;
            let Object::Table(old) = before.object(source_id)? else {
                return Err(Error::Unrepresentable);
            };
            let old = signs::lowered(before, source_id, old)?;
            let old = old.as_ref();
            let old_protection = before
                .sheet(source_id)
                .map(|s| s.protection)
                .unwrap_or_default();
            let clear = source_id != id
                || (before
                    .sheet(source_id)
                    .is_some_and(|s| s.visibility == eoc_model::SheetVisibility::Visible)
                    && after
                        .sheet(id)
                        .is_some_and(|s| s.visibility != eoc_model::SheetVisibility::Visible));
            let source_system = before.calculation_settings().date_system;
            let change_dates = source_system != after.calculation_settings().date_system;
            let unchanged = old == new
                && !clear
                && old_protection == protection
                && before.sheet_permissions(source_id) == permissions
                && before.protection_key(Some(source_id)) == key
                && !annotations::renamed(before, after, new)
                && !controls::renamed(new, id, [&sheets, &renamed]);
            if unchanged && !change_dates {
                continue;
            }
            let original = book.xml(&paths[*index])?;
            let mut xml = if old != new {
                let (changed, strings_changed) =
                    update::table(original, ns, old, new, &shared, &text)?;
                counts_changed |= strings_changed;
                changed
            } else {
                original.to_owned()
            };
            if change_dates {
                xml = iso::rebase(xml, ns, source_system, after, id)?;
                if unchanged && xml == original {
                    continue;
                }
            }
            if clear {
                xml = workbook::clear_selection(xml, ns)?;
            }
            if source_id != id {
                xml = workbook::clear_code_name(xml, ns)?;
            }
            let xml = tracks::write(old, new, old_protection, protection, ns, &xml)?;
            let xml = tracks::permit(xml, ns, protection, permissions)?;
            if before.protection_key(Some(source_id)) == key {
                xml
            } else {
                guard::sheet_key(xml, ns, key)?
            }
        };
        let xml = annotations::write(
            before,
            after,
            original.get(*index).copied(),
            id,
            xml,
            original_xml,
            &dxfs,
        )?;
        let old = original
            .get(*index)
            .map(|&key| before.object(key))
            .transpose()?;
        let previous = match old {
            Some(Object::Table(table)) => Some(table),
            None => None,
            _ => return Err(Error::Unrepresentable),
        };
        let system = after.calculation_settings().date_system;
        let xml = filters::save(previous, new, ns, xml, system)?;
        let xml = print::write(previous, new, ns, &colors, xml)?;
        // The text of a copy still holds the links of its source, by the same indexes.
        let known = previous.map(Table::links).unwrap_or_default();
        // A relationship needs the part that it belongs to.
        if !new.links().is_empty() && !out.contains(path) {
            out.add(path, xml.clone())?;
        }
        let xml = hyperlinks::write(book, (id, path), [known, new.links()], xml, out)?;
        bytes_left = bytes_left.checked_sub(xml.len()).ok_or(Error::Limit)?;
        if *index != usize::MAX && original[*index] == id {
            let old = previous.map(Table::drawings).unwrap_or_default();
            // Pictures that were added follow when every worksheet has its text.
            let (kept, added) = drawings::split(old, own.drawings())?;
            drawings::write(book, path, old, &kept, out)?;
            let both = [old, &kept[..]];
            let xml = in_frame(xml, |text| {
                let text = slicers::detach(book, path, text, both, out)?;
                let text = slicers::attach(book, path, text, both, after, out)?;
                controls::write(book, path, text, both, id, [&sheets, &renamed], out)
            })?;
            out.set(path, xml)?;
            if !added.is_empty() {
                inserted.push((path, added));
            }
        } else {
            if out.contains(path) {
                out.set(path, xml)?;
            } else {
                out.add(path, xml)?;
            }
            let old = previous.map(Table::drawings).unwrap_or_default();
            let (kept, added) = drawings::split(old, own.drawings())?;
            if !kept.is_empty() {
                copied.push((id, path, old, kept));
            }
            if !added.is_empty() {
                inserted.push((path, added));
            }
        }
    }
    if !copied.is_empty() {
        let stage = out.clone();
        let book = Opc::open(&stage)?;
        for (id, path, old, new) in copied {
            drawings::write(&book, path, old, &new, out)?;
            let both = [old, &new[..]];
            let xml = in_frame(out.text(path)?.to_owned(), |text| {
                let text = slicers::detach(&book, path, text, both, out)?;
                let text = slicers::attach(&book, path, text, both, after, out)?;
                controls::write(&book, path, text, both, id, [&sheets, &renamed], out)
            })?;
            out.set(path, xml)?;
        }
    }
    for (path, added) in inserted {
        drawings::insert(path, &added, out)?;
    }
    if counts_changed && let (Some(path), Some(strings)) = (source, strings) {
        let blocks = Blocks::split(strings, List::Root)?;
        let frame = blocks.frame();
        let doc = blocks.parse(&frame)?;
        let mut edits = xml::Edits::default();
        for name in ["count", "uniqueCount"] {
            if let Some(attr) = doc.root_element().attribute_node(name) {
                edits.replace(attr.range(), String::new());
            }
        }
        out.set(&path, blocks.frame_edits(edits).apply(strings)?)?;
    }
    Ok(())
}
