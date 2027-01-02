use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CellAddress, CellRange, DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use super::dynamic::Metadata;
use super::strings::{Shared, editable_value};
use super::{
    COLUMNS, ROWS, area, cells, child, children, formula, number, own_formula, region, rows_from,
};
use crate::opc::Opc;
use crate::xml::blocks::Place;
use crate::{Error, Result};

pub(super) fn flag(node: Node<'_, '_>, name: &str) -> Result<Option<bool>> {
    boolean(crate::xml::unqualified(node, name).map(|a| a.value()))
}

pub(super) fn boolean(value: Option<&str>) -> Result<Option<bool>> {
    match value.map(str::trim_ascii) {
        Some("1" | "true") => Ok(Some(true)),
        Some("0" | "false") => Ok(Some(false)),
        None => Ok(None),
        _ => Err(Error::InvalidXml),
    }
}

#[derive(Default)]
pub(super) struct Formats<'a> {
    pub(super) numbers: super::styles::Numbers<'a>,
    xfs: Vec<Node<'a, 'a>>,
    parents: Vec<Node<'a, 'a>>,
    fonts: Vec<Node<'a, 'a>>,
    /// The font of cells without a format of their own.
    plain: super::styles::Face,
    plain_of_office: bool,
    font_values: BTreeMap<u32, super::styles::Face>,
    loaded: Vec<bool>,
    pub(super) unlocked: BTreeSet<u32>,
    pub(super) concealed: BTreeSet<u32>,
    pub(super) wrapped: BTreeSet<u32>,
    pub(super) bold: BTreeSet<u32>,
    pub(super) faces: Vec<u32>,
    pub(super) directions: BTreeMap<u32, eoc_model::CellReading>,
    pub(super) looks: super::styles::Looks<'a>,
}

pub(super) fn formats<'a>(styles: Option<Node<'a, '_>>) -> Result<Formats<'a>> {
    let mut result = Formats::default();
    let Some(styles) = styles else {
        return Ok(result);
    };
    result.numbers = super::styles::Numbers::read(styles)?;
    let list = |key, item| -> Result<Vec<Node<'a, 'a>>> {
        Ok(child(styles, key)?
            .into_iter()
            .flat_map(|n| children(n, item))
            .collect())
    };
    result.fonts = list("fonts", "font")?;
    result.parents = list("cellStyleXfs", "xf")?;
    result.xfs = list("cellXfs", "xf")?;
    let len = result.xfs.len();
    result.faces.resize(len, 0);
    result.loaded.resize(len, false);
    result.looks = super::styles::Looks::new(styles, len)?;
    Ok(result)
}

impl Formats<'_> {
    pub(super) fn set_colors(&mut self, colors: super::styles::Colors) -> Result<()> {
        self.looks.set_colors(colors);
        let id = self
            .xfs
            .first()
            .map(|&xf| self.font_id(xf))
            .transpose()?
            .unwrap_or(0);
        self.plain = self.face(id)?;
        if let Some(&font) = self.fonts.get(id as usize) {
            self.plain_of_office = super::styles::of_new_workbook(font)?;
        }
        Ok(())
    }

    pub(super) fn plain_of_office(&self) -> bool {
        self.plain_of_office
    }

    pub(super) fn plain(&self) -> &super::styles::Face {
        &self.plain
    }

    // A font named by the cell format applies even when its apply flag is off, as in Excel.
    fn font_id(&self, format: Node<'_, '_>) -> Result<u32> {
        let id = match format.attribute("fontId") {
            Some(id) => Some(id),
            None => {
                let parent = format.attribute("xfId").map(number).transpose()?;
                self.parents
                    .get(parent.unwrap_or(0) as usize)
                    .and_then(|n| n.attribute("fontId"))
            }
        };
        id.map_or(Ok(0), number)
    }

    fn face(&mut self, id: u32) -> Result<super::styles::Face> {
        if let Some(face) = self.font_values.get(&id) {
            return Ok(face.clone());
        }
        let face = match self.fonts.get(id as usize) {
            Some(&font) => {
                super::styles::Face::read(font, "name", &self.looks.colors(), &self.plain)?
            }
            None => self.plain.clone(),
        };
        self.font_values.insert(id, face.clone());
        Ok(face)
    }

    pub(super) fn load_columns(&mut self, sheet: Node<'_, '_>) -> Result<()> {
        self.decode(0)?;
        for cols in children(sheet, "cols") {
            for col in children(cols, "col") {
                if let Some(style) = col.attribute("style") {
                    self.decode(number(style)?)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn load_rows(&mut self, sheet: Node<'_, '_>, first: u32) -> Result<()> {
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        for row in rows_from(data, first) {
            let (r, node) = row?;
            if let Some(style) = super::tracks::row_style(node)? {
                self.decode(style)?;
            }
            for item in cells(node, r) {
                if let Some(style) = item?.1.attribute("s") {
                    self.decode(number(style)?)?;
                }
            }
        }
        Ok(())
    }

    fn decode(&mut self, key: u32) -> Result<()> {
        let index = key as usize;
        let Some(&format) = self.xfs.get(index) else {
            return Ok(());
        };
        if self.loaded[index] {
            return Ok(());
        }
        self.numbers.load(key)?;
        // Excel reads the element whatever applyProtection says and ignores that of the parent style.
        if let Some(protection) = child(format, "protection")? {
            if flag(protection, "locked")? == Some(false) {
                self.unlocked.insert(key);
            }
            if flag(protection, "hidden")? == Some(true) {
                self.concealed.insert(key);
            }
        }
        let parent = format
            .attribute("xfId")
            .map(number)
            .transpose()?
            .unwrap_or(0);
        let parent = self.parents.get(parent as usize).copied();
        let aligned = if flag(format, "applyAlignment")? != Some(false) {
            child(format, "alignment")?
        } else {
            None
        };
        let id = self.font_id(format)?;
        self.faces[index] = id;
        let face = self.face(id)?;
        if face.bold {
            self.bold.insert(key);
        }
        self.looks
            .load(key, format, parent, aligned, face.against(&self.plain))?;
        if let Some(alignment) = aligned {
            if flag(alignment, "wrapText")? == Some(true) {
                self.wrapped.insert(key);
            }
            use eoc_model::CellDirection::*;
            let turn = match alignment.attribute("textRotation") {
                Some("90") => Some(BottomToTop),
                Some("180") => Some(TopToBottom),
                _ => None,
            };
            let leftward = match alignment.attribute("readingOrder") {
                Some("2") => Some(true),
                Some("1") => Some(false),
                _ => None,
            };
            if let Some(direction) = eoc_model::CellReading::new(turn, leftward) {
                self.directions.insert(key, direction);
            }
        }
        self.loaded[index] = true;
        Ok(())
    }
}

type OpenRanges = BTreeMap<u32, Vec<(Range<u32>, bool)>>;

fn allow(ranges: &mut OpenRanges, rows: Range<u32>, columns: Range<u32>) {
    ranges
        .entry(rows.start)
        .or_default()
        .push((columns.clone(), true));
    ranges.entry(rows.end).or_default().push((columns, false));
}

pub(super) fn public_range(item: Node<'_, '_>) -> bool {
    item.attributes()
        .all(|a| a.namespace().is_none() && matches!(a.name(), "name" | "sqref"))
        && !item.children().any(|n| {
            n.is_element() || (n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty()))
        })
}

pub(super) fn public_ranges(
    sheet: Node<'_, '_>,
    mut emit: impl FnMut(Range<u32>, Range<u32>) -> Result<()>,
) -> Result<()> {
    if let Some(list) = child(sheet, "protectedRanges")? {
        for item in children(list, "protectedRange") {
            if !public_range(item) {
                continue;
            }
            for value in item
                .attribute("sqref")
                .ok_or(Error::InvalidXml)?
                .split_ascii_whitespace()
            {
                let (rows, columns) = area(value)?;
                emit(rows, columns)?;
            }
        }
    }
    Ok(())
}

struct LockedBand {
    rows: Range<u32>,
    columns: Vec<Range<u32>>,
}

fn report_locked(
    model: &mut Model,
    id: ObjectId,
    mut ranges: OpenRanges,
    has_merges: bool,
) -> Result<Vec<LockedBand>> {
    let mut locked = Vec::new();
    if ranges.is_empty() {
        model.report(DiagnosticKind::ProtectedRegion, Location::Object(id))?;
        return Ok(locked);
    }
    let mut active = BTreeMap::<(u32, u32), usize>::new();
    let mut first = 0;
    ranges.entry(ROWS).or_default();
    for (stop, changes) in ranges {
        if first < stop {
            let mut column = 0;
            let mut columns = Vec::new();
            for &(start, end) in active.keys().chain(std::iter::once(&(COLUMNS, COLUMNS))) {
                if column < start {
                    let cells = region(id, first..stop, column..start);
                    model.report(DiagnosticKind::ProtectedRegion, Location::Cells(cells))?;
                    if has_merges {
                        columns.push(column..start);
                    }
                }
                column = column.max(end);
            }
            if !columns.is_empty() {
                locked.push(LockedBand {
                    rows: first..stop,
                    columns,
                });
            }
        }
        first = stop;
        for (span, opening) in changes {
            let bounds = (span.start, span.end);
            if opening {
                *active.entry(bounds).or_default() += 1;
            } else {
                let count = active.get_mut(&bounds).ok_or(Error::InvalidXml)?;
                *count -= 1;
                if *count == 0 {
                    active.remove(&bounds);
                }
            }
        }
    }
    Ok(locked)
}

fn report_merges(
    model: &mut Model,
    id: ObjectId,
    merged: Node<'_, '_>,
    locked: &[LockedBand],
) -> Result<()> {
    for entry in children(merged, "mergeCell") {
        let (rows, columns) = area(entry.attribute("ref").ok_or(Error::InvalidXml)?)?;
        let first = locked.partition_point(|band| band.rows.end <= rows.start);
        let protected = locked[first..]
            .iter()
            .take_while(|band| band.rows.start < rows.end)
            .any(|band| {
                let i = band
                    .columns
                    .partition_point(|span| span.end <= columns.start);
                band.columns
                    .get(i)
                    .is_some_and(|span| span.start < columns.end)
            });
        if protected {
            let cells = region(id, rows, columns);
            model.report(DiagnosticKind::ProtectedRegion, Location::Cells(cells))?;
        }
    }
    Ok(())
}

fn report_cell(
    model: &mut Model,
    cell: CellRange,
    place: Place<'_>,
    node: Node<'_, '_>,
    (shared, metadata): (&[Shared], &Metadata),
) -> Result<bool> {
    let eoc_model::Object::Table(table) = model.object(cell.table)? else {
        return Err(Error::InvalidPackage);
    };
    if table
        .formula_region(cell.first_row, cell.first_column)
        .is_some()
    {
        let expression = table
            .formula(cell.first_row, cell.first_column)
            .map(str::to_owned);
        let system = model.calculation_settings().date_system;
        model.record_formula_cache(cell, super::cache::cached(node, metadata, system)?)?;
        if let Some(f) = own_formula(node)? {
            formula::report(model, place, f, cell, expression.as_deref(), false, true)?;
            return Ok(flag(f, "ca")? == Some(true));
        }
        return Ok(false);
    }
    if let Some(f) = own_formula(node)? {
        let output = if let Some(reference) = f.attribute("ref") {
            let (rows, columns) = area(reference)?;
            if !rows.contains(&cell.first_row) || !columns.contains(&cell.first_column) {
                return Err(Error::InvalidXml);
            }
            region(cell.table, rows, columns)
        } else {
            cell
        };
        let editable = super::cache::ordinary(node)? && metadata.plain(node)?;
        if editable {
            let system = model.calculation_settings().date_system;
            model.record_formula_cache(output, super::cache::cached(node, metadata, system)?)?;
        } else {
            model.report(DiagnosticKind::UnsupportedObject, Location::Cells(output))?;
        }
        let mut content = crate::xml::children(f);
        let value = match (f.attribute("t"), content.next(), content.next()) {
            (None | Some("normal" | "array"), Some(text), None) if text.is_text() => text.text(),
            _ => None,
        };
        formula::report(model, place, f, cell, value, false, editable)?;
        return Ok(flag(f, "ca")? == Some(true) && editable);
    }
    let unsupported = match editable_value(node, shared) {
        Ok(_) => false,
        Err(Error::Unrepresentable) => true,
        Err(error) => return Err(error),
    };
    if unsupported {
        model.report(DiagnosticKind::UnsupportedObject, Location::Cells(cell))?;
    }
    Ok(false)
}

/// Cell diagnostics, fonts and caches, gathered over the blocks of one worksheet.
pub(super) struct Report {
    id: ObjectId,
    marked: Vec<CellAddress>,
    ranges: Option<OpenRanges>,
}

impl Report {
    pub(super) fn new(model: &Model, id: ObjectId, sheet: Node<'_, '_>) -> Result<Self> {
        let protected = child(sheet, "sheetProtection")?
            .map(|node| flag(node, "sheet"))
            .transpose()?
            .flatten()
            == Some(true)
            && !model
                .sheet(id)
                .is_some_and(|s| s.protection == eoc_model::SheetProtection::Locked);
        let mut ranges = protected.then(OpenRanges::new);
        if let Some(ranges) = &mut ranges {
            public_ranges(sheet, |rows, columns| {
                allow(ranges, rows, columns);
                Ok(())
            })?;
        }
        Ok(Self {
            id,
            marked: Vec::new(),
            ranges,
        })
    }

    /// Returns the row after this block.
    pub(super) fn rows(
        &mut self,
        model: &mut Model,
        (sheet, first, place): (Node<'_, '_>, u32, Place<'_>),
        (shared, metadata): (&[Shared], &Metadata),
        formats: &Formats<'_>,
    ) -> Result<u32> {
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut next = first;
        for row in rows_from(data, first) {
            let (r, row) = row?;
            next = r + 1;
            for item in cells(row, r) {
                let (c, node) = item?;
                let style = node.attribute("s").map(number).transpose()?;
                if let Some(ranges) = &mut self.ranges
                    && style.is_some_and(|s| formats.unlocked.contains(&s))
                {
                    allow(ranges, r..r + 1, c..c + 1);
                }
                let at = CellAddress {
                    table: self.id,
                    row: r,
                    column: c,
                };
                let cell = region(self.id, r..r + 1, c..c + 1);
                if report_cell(model, cell, place, node, (shared, metadata))? {
                    self.marked.push(at);
                }
            }
        }
        Ok(next)
    }

    pub(super) fn finish(self, model: &mut Model, sheet: Node<'_, '_>) -> Result<Vec<CellAddress>> {
        if let Some(ranges) = self.ranges {
            let merges = child(sheet, "mergeCells")?;
            let locked = report_locked(model, self.id, ranges, merges.is_some())?;
            if let Some(merged) = merges {
                report_merges(model, self.id, merged, &locked)?;
            }
        }
        Ok(self.marked)
    }
}

pub(super) struct Targets {
    sheets: BTreeMap<String, usize>,
    names: BTreeMap<String, BTreeSet<Option<usize>>>,
}

impl Targets {
    pub(super) fn new(workbook: Node<'_, '_>) -> Result<Self> {
        let list = child(workbook, "sheets")?.ok_or(Error::InvalidXml)?;
        let mut sheets = BTreeMap::new();
        for (index, node) in children(list, "sheet").enumerate() {
            let name = super::strings::decode(node.attribute("name").ok_or(Error::InvalidXml)?)?;
            if sheets.insert(name.to_uppercase(), index).is_some() {
                return Err(Error::InvalidXml);
            }
        }
        let mut names = BTreeMap::<_, BTreeSet<_>>::new();
        if let Some(list) = child(workbook, "definedNames")? {
            for node in children(list, "definedName") {
                let name = node.attribute("name").ok_or(Error::InvalidXml)?;
                let scope = node
                    .attribute("localSheetId")
                    .map(number)
                    .transpose()?
                    .map(|id| id as usize);
                names.entry(name.to_uppercase()).or_default().insert(scope);
            }
        }
        Ok(Self { sheets, names })
    }

    fn contains(&self, index: usize, location: &str) -> bool {
        let location = location.trim().to_uppercase();
        let (sheet, target) = match location.rsplit_once('!') {
            None => (index, location.as_str()),
            Some((sheet, target)) => {
                let name = sheet
                    .strip_prefix('\'')
                    .and_then(|s| s.strip_suffix('\''))
                    .map(|s| s.replace("''", "'"));
                let Some(&id) = self.sheets.get(name.as_deref().unwrap_or(sheet)) else {
                    return false;
                };
                (id, target)
            }
        };
        !target.is_empty()
            && (area(&target.replace('$', "")).is_ok()
                || self
                    .names
                    .get(target)
                    .is_some_and(|scopes| scopes.contains(&None) || scopes.contains(&Some(sheet))))
    }

    pub(super) fn report(
        &self,
        model: &mut Model,
        id: ObjectId,
        book: &Opc<'_>,
        index: usize,
        path: &str,
        links: Node<'_, '_>,
    ) -> Result<()> {
        for link in children(links, "hyperlink") {
            let broken = match link.attribute((book.class.rel(), "id")) {
                Some(key) => {
                    book.broken_link(path, key)
                        || book.hyperlink_fragment(path, key).is_some_and(|fragment| {
                            let mut bytes = Vec::with_capacity(fragment.len());
                            crate::xml::decode_uri(fragment, &mut bytes).is_err()
                                || !std::str::from_utf8(&bytes)
                                    .is_ok_and(|name| self.contains(index, name))
                        })
                }
                None => {
                    let location =
                        super::strings::decode(link.attribute("location").unwrap_or(""))?;
                    !self.contains(index, &location)
                }
            };
            if broken {
                let (rows, columns) = area(link.attribute("ref").ok_or(Error::InvalidXml)?)?;
                model.report(
                    DiagnosticKind::BrokenLink,
                    Location::Cells(region(id, rows, columns)),
                )?;
            }
        }
        Ok(())
    }
}
