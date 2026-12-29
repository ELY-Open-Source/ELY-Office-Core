use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{CellAddress, CellRange, DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use super::strings::{Shared, editable_value, record_fonts};
use super::{COLUMNS, ROWS, area, cells, child, children, formula, number, region, rows};
use crate::opc::Opc;
use crate::{Error, Result};

fn flag(node: Node<'_, '_>, name: &str) -> Result<Option<bool>> {
    match node.attribute(name).map(str::trim) {
        Some("1" | "true") => Ok(Some(true)),
        Some("0" | "false") => Ok(Some(false)),
        None => Ok(None),
        _ => Err(Error::InvalidXml),
    }
}

#[derive(Default)]
pub(super) struct Formats<'a> {
    unlocked: BTreeSet<u32>,
    families: Vec<Option<&'a str>>,
}

pub(super) fn formats<'a>(styles: Option<Node<'a, '_>>) -> Result<Formats<'a>> {
    let mut result = Formats::default();
    let Some(styles) = styles else {
        return Ok(result);
    };
    let mut fonts = Vec::new();
    if let Some(list) = child(styles, "fonts")? {
        for font in children(list, "font") {
            fonts.push(super::strings::font_name(font, "name")?);
        }
    }
    if let Some(formats) = child(styles, "cellXfs")? {
        for (index, format) in children(formats, "xf").enumerate() {
            if flag(format, "applyProtection")? == Some(true)
                && let Some(protection) = child(format, "protection")?
                && flag(protection, "locked")? == Some(false)
            {
                result.unlocked.insert(index as u32);
            }
            let face = format
                .attribute("fontId")
                .map(number)
                .transpose()?
                .and_then(|id| fonts.get(id as usize))
                .copied()
                .flatten();
            result.families.push(face);
        }
    }
    Ok(result)
}

type OpenRanges = BTreeMap<u32, Vec<(Range<u32>, bool)>>;

fn allow(ranges: &mut OpenRanges, rows: Range<u32>, columns: Range<u32>) {
    ranges
        .entry(rows.start)
        .or_default()
        .push((columns.clone(), true));
    ranges.entry(rows.end).or_default().push((columns, false));
}

fn public_ranges(sheet: Node<'_, '_>, ranges: &mut OpenRanges) -> Result<()> {
    if let Some(list) = child(sheet, "protectedRanges")? {
        for item in children(list, "protectedRange") {
            if [
                "password",
                "hashValue",
                "algorithmName",
                "saltValue",
                "spinCount",
            ]
            .iter()
            .any(|key| item.has_attribute(*key))
            {
                continue;
            }
            for value in item
                .attribute("sqref")
                .ok_or(Error::InvalidXml)?
                .split_ascii_whitespace()
            {
                let (rows, columns) = area(value)?;
                allow(ranges, rows, columns);
            }
        }
    }
    Ok(())
}

fn report_locked(model: &mut Model, id: ObjectId, mut ranges: OpenRanges) -> Result<()> {
    if ranges.is_empty() {
        model.report(DiagnosticKind::ProtectedRegion, Location::Object(id))?;
        return Ok(());
    }
    let mut active = BTreeMap::<(u32, u32), usize>::new();
    let mut first = 0;
    ranges.entry(ROWS).or_default();
    for (stop, changes) in ranges {
        if first < stop {
            let mut column = 0;
            for &(start, end) in active.keys().chain(std::iter::once(&(COLUMNS, COLUMNS))) {
                if column < start {
                    let cells = region(id, first..stop, column..start);
                    model.report(DiagnosticKind::ProtectedRegion, Location::Cells(cells))?;
                }
                column = column.max(end);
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
    Ok(())
}

fn report_merges(model: &mut Model, id: ObjectId, sheet: Node<'_, '_>) -> Result<()> {
    if let Some(merged) = child(sheet, "mergeCells")? {
        for entry in children(merged, "mergeCell") {
            let (rows, columns) = area(entry.attribute("ref").ok_or(Error::InvalidXml)?)?;
            if columns.len() > 1 {
                let top = region(
                    id,
                    rows.start..rows.start + 1,
                    columns.start + 1..columns.end,
                );
                model.report(DiagnosticKind::UnsupportedObject, Location::Cells(top))?;
            }
            if rows.len() > 1 {
                let lower = region(id, rows.start + 1..rows.end, columns);
                model.report(DiagnosticKind::UnsupportedObject, Location::Cells(lower))?;
            }
        }
    }
    Ok(())
}

fn report_cell(
    model: &mut Model,
    cell: CellRange,
    path: &str,
    node: Node<'_, '_>,
    shared: &[Shared<'_, '_>],
) -> Result<()> {
    if let Some(f) = child(node, "f")? {
        let output = if let Some(reference) = f.attribute("ref") {
            let (rows, columns) = area(reference)?;
            if !rows.contains(&cell.first_row) || !columns.contains(&cell.first_column) {
                return Err(Error::InvalidXml);
            }
            region(cell.table, rows, columns)
        } else {
            cell
        };
        model.report(DiagnosticKind::UnsupportedObject, Location::Cells(output))?;
        let value = match f.attribute("t") {
            None | Some("normal" | "array")
                if f.first_child()
                    .is_some_and(|n| n.is_text() && n.next_sibling().is_none()) =>
            {
                f.text()
            }
            _ => None,
        };
        formula::report(model, path, f, cell, value, false)?;
        return Ok(());
    }
    let unsupported = match editable_value(node, shared) {
        Ok(_) => node.children().filter(Node::is_element).any(|child| {
            child.tag_name().namespace() != node.tag_name().namespace()
                || !matches!(child.tag_name().name(), "v" | "is")
        }),
        Err(Error::Unrepresentable) => true,
        Err(error) => return Err(error),
    };
    if unsupported {
        model.report(DiagnosticKind::UnsupportedObject, Location::Cells(cell))?;
    }
    Ok(())
}

pub(super) fn report(
    model: &mut Model,
    id: ObjectId,
    remaining: &mut usize,
    path: &str,
    sheet: Node<'_, '_>,
    shared: &[Shared<'_, '_>],
    formats: &Formats<'_>,
) -> Result<()> {
    let protected = child(sheet, "sheetProtection")?
        .map(|node| flag(node, "sheet"))
        .transpose()?
        .flatten()
        == Some(true);
    let mut ranges = OpenRanges::new();
    if protected {
        public_ranges(sheet, &mut ranges)?;
    }
    let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    for row in rows(data) {
        let (r, row) = row?;
        for item in cells(row, r) {
            let (c, node) = item?;
            let style = node.attribute("s").map(number).transpose()?;
            if protected && style.is_some_and(|s| formats.unlocked.contains(&s)) {
                allow(&mut ranges, r..r + 1, c..c + 1);
            }
            let family = formats
                .families
                .get(style.unwrap_or(0) as usize)
                .copied()
                .flatten();
            record_fonts(
                model,
                CellAddress {
                    table: id,
                    row: r,
                    column: c,
                },
                node,
                shared,
                family,
                remaining,
            )?;
            report_cell(model, region(id, r..r + 1, c..c + 1), path, node, shared)?;
        }
    }
    if protected {
        report_locked(model, id, ranges)?;
    }
    report_merges(model, id, sheet)?;
    Ok(())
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
