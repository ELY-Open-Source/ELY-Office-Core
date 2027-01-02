//! ISO/IEC 29500-1 §18.10. Each worksheet owns its reports, the workbook owns their caches.
mod cache;
mod counted;
pub(super) use cache::items;
mod extension;
mod fields;
mod filters;
mod harvest;
mod layout;
mod limits;
mod look;
mod painted;
mod records;
mod show;
mod write;

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    CellAddress, CellRange, DiagnosticKind, KeptPivot, Location, Model, Object, ObjectId,
    PivotCache, PivotFormula, PivotGroup, PivotItem, PivotLost, PivotTable, PivotTexts,
};
use eoc_table::format::DateSystem;
use roxmltree::Node;

use super::{area, child, children, constraints::flag, decode_name, number, region, root};
use crate::opc::{Opc, pivot::PartsRef};
use crate::{Error, Result, xml};
pub(super) use write::{convert, detached, write};

struct Bound {
    source: CellRange,
    source_name: Option<String>,
    /// Set when this workbook has no worksheet for the source.
    lost: Option<PivotLost>,
    cache: Arc<PivotCache>,
    fields: Vec<Field>,
}

#[derive(Default)]
struct Field {
    source: u32,
    raw: Vec<PivotItem>,
    labels: Vec<PivotItem>,
    group: Option<PivotGroup>,
    texts: Option<PivotTexts>,
    members: Vec<Vec<PivotItem>>,
    formula: Option<PivotFormula>,
}

impl Field {
    /// Nothing but a formula. It has no items.
    fn made(&self) -> bool {
        self.formula.is_some()
    }

    fn items(&self) -> &[PivotItem] {
        if self.group.is_some() {
            &self.labels
        } else {
            &self.raw
        }
    }
}

/// The cache part of the report with this anchor on a worksheet of the file.
pub(super) fn definition_at(
    book: &Opc<'_>,
    path: &str,
    anchor: CellAddress,
) -> Result<Option<String>> {
    for parts in crate::opc::pivot::list(book, path)? {
        let doc = xml::parse(book.xml(&parts.table)?)?;
        if origin(output(anchor.table, doc.root_element())?) == anchor {
            return Ok(Some(parts.definition));
        }
    }
    Ok(None)
}

/// The code of a number format in the styles of the workbook.
pub(super) fn format_code(book: &Opc<'_>, system: DateSystem, id: u32) -> Result<Option<String>> {
    show::Formats::read(book, system)?.code(id)
}

fn attr<'a>(node: Node<'a, '_>, name: &str) -> Result<&'a str> {
    node.attribute(name).ok_or(Error::InvalidXml)
}

fn index(node: Node<'_, '_>, name: &str) -> Result<usize> {
    Ok(number(attr(node, name)?)? as usize)
}

fn count(node: Node<'_, '_>, n: usize) -> Result<()> {
    if let Some(s) = node.attribute("count")
        && number(s)? as usize != n
    {
        return Err(Error::InvalidXml);
    }
    Ok(())
}

fn spend(remaining: &mut usize, cost: usize) -> Result<()> {
    *remaining = remaining.checked_sub(cost).ok_or(Error::Limit)?;
    Ok(())
}

// A report with unsupported semantics remains an opaque source, including all extension payloads.
fn known(node: Node<'_, '_>, attrs: &[&str], elements: &[&str]) -> Result<()> {
    if node
        .attributes()
        .any(|a| !revision(a) && (a.namespace().is_some() || !attrs.contains(&a.name())))
        || node.children().any(|n| {
            if n.is_element() {
                n.tag_name().namespace() != node.tag_name().namespace()
                    || !elements.contains(&n.tag_name().name())
            } else {
                !n.is_text() || n.text().is_none_or(|s| !s.trim().is_empty())
            }
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(())
}

// Co-authoring marks of one saved revision. Excel writes new ones.
pub(super) fn revision(attribute: roxmltree::Attribute<'_, '_>) -> bool {
    match attribute.namespace() {
        Some("http://schemas.openxmlformats.org/markup-compatibility/2006") => {
            attribute.name() == "Ignorable"
        }
        Some(ns) => {
            let own = ns.strip_prefix("http://schemas.microsoft.com/office/spreadsheetml/");
            own.is_some_and(|ns| ns.contains("/revision")) && attribute.name() == "uid"
        }
        None => false,
    }
}

fn date_system(book: &Opc<'_>) -> Result<DateSystem> {
    let doc = xml::parse(book.xml(book.main)?)?;
    let first = child(doc.root_element(), "workbookPr")?;
    let date1904 = first
        .map(|p| flag(p, "date1904"))
        .transpose()?
        .flatten()
        .unwrap_or(false);
    Ok(if date1904 {
        DateSystem::Excel1904
    } else {
        DateSystem::Excel1900
    })
}

fn range(table: ObjectId, node: Node<'_, '_>) -> Result<CellRange> {
    let (rows, cols) = area(attr(node, "ref")?)?;
    Ok(region(table, rows, cols))
}

// Every Excel version stamps its reports. Without the stamp each label is repeated on every row.
fn excel(node: Node<'_, '_>) -> bool {
    node.has_attribute("createdVersion")
}

// Older plain reports have no empty row below their filters. Newer ones name the wrap of the filters.
fn spaced(node: Node<'_, '_>) -> bool {
    excel(node) || node.has_attribute("pageWrap")
}

/// The columns of the table without its filters.
fn table_width(node: Node<'_, '_>) -> Result<u32> {
    let location = child(node, "location")?.ok_or(Error::InvalidXml)?;
    let (_, columns) = area(attr(location, "ref")?)?;
    Ok(columns.end - columns.start)
}

fn output(table: ObjectId, node: Node<'_, '_>) -> Result<CellRange> {
    let location = child(node, "location")?.ok_or(Error::InvalidXml)?;
    let mut output = range(table, location)?;
    let filters = location
        .attribute("rowPageCount")
        .map(number)
        .transpose()?
        .unwrap_or(0);
    // Excel leaves an empty row below its report filters.
    let filters = filters + u32::from(filters > 0 && spaced(node));
    if filters <= output.first_row {
        output.first_row -= filters;
        output.row_count += filters;
    }
    if spaced(node) {
        let columns = location.attribute("colPageCount").map(number).transpose()?;
        let width = columns.unwrap_or(0).saturating_mul(3).saturating_sub(1);
        output.column_count = output.column_count.max(width);
    }
    Ok(output)
}

fn origin(range: CellRange) -> CellAddress {
    CellAddress {
        table: range.table,
        row: range.first_row,
        column: range.first_column,
    }
}

struct Reader<'a, 's> {
    book: &'a Opc<'s>,
    system: DateSystem,
    remaining: &'a mut usize,
    /// Every sheet is loaded, so a name that is not there now will not come.
    complete: bool,
    formats: show::Formats,
    caches: BTreeMap<String, Bound>,
    /// The records of reports that an earlier part of the load has read, by their cache part.
    loaded: BTreeMap<String, Arc<PivotCache>>,
}

fn loaded(
    book: &Opc<'_>,
    model: &Model,
    paths: &[String],
) -> Result<BTreeMap<String, Arc<PivotCache>>> {
    let mut found = BTreeMap::new();
    for (&id, path) in model.order().iter().zip(paths) {
        let Object::Table(sheet) = model.object(id)? else {
            continue;
        };
        if sheet.pivots().is_empty() {
            continue;
        }
        for parts in crate::opc::pivot::list(book, path)? {
            let doc = xml::parse(book.xml(&parts.table)?)?;
            let area = output(id, doc.root_element())?;
            if let Some(pivot) = sheet.pivots().iter().find(|pivot| pivot.output == area) {
                found.insert(parts.definition, Arc::clone(&pivot.cache));
            }
        }
    }
    Ok(found)
}

impl Reader<'_, '_> {
    fn open(
        &mut self,
        model: &Model,
        parts: &PartsRef,
        node: Node<'_, '_>,
        output: CellRange,
    ) -> Result<PivotTable> {
        if self.book.parts.absent(&parts.definition) {
            return Err(Error::Unsupported);
        }
        if !self.caches.contains_key(&parts.definition) {
            let mut bound = cache::read(self, model, parts)?;
            // Reports on one part share their records, whichever sheet was loaded first.
            if let Some(known) = self.loaded.get(&parts.definition)
                && **known == *bound.cache
            {
                bound.cache = Arc::clone(known);
            }
            self.caches.insert(parts.definition.clone(), bound);
        }
        let bound = &self.caches[&parts.definition];
        let Object::Table(sheet) = model.object(output.table)? else {
            return Err(Error::InvalidRange);
        };
        let layout = layout::read(node, output, bound, sheet, &self.formats, self.remaining)?;
        Ok(PivotTable {
            layout,
            output,
            body_columns: table_width(node)?,
            cache: Arc::clone(&bound.cache),
        })
    }

    /// What is known of a report that is only kept. None when its source is not in this workbook.
    fn kept(&self, model: &Model, parts: &PartsRef, output: CellRange) -> Option<KeptPivot> {
        let part = parts.definition.as_str();
        let (mut source, source_name, lost, cache) = if let Some(bound) = self.caches.get(part) {
            let cache = bound.cache.available().then(|| Arc::clone(&bound.cache));
            let lost = bound.lost.is_some();
            (bound.source, bound.source_name.clone(), lost, cache)
        } else {
            let doc = xml::parse(self.book.xml(part).ok()?).ok()?;
            let place = cache::place(self, model, doc.root_element()).ok()?;
            (place.source, place.name, place.lost.is_some(), None)
        };
        if lost {
            source.table = output.table;
        }
        Some(KeptPivot {
            output,
            source,
            source_name,
            lost,
            part: part.into(),
            cache,
        })
    }
}

pub(super) fn read(
    book: &Opc<'_>,
    model: &mut Model,
    sheets: &[(ObjectId, &String)],
    paths: &[String],
    remaining: &mut usize,
) -> Result<()> {
    let mut reader = Reader {
        book,
        system: date_system(book)?,
        remaining,
        complete: paths.len() == model.order().len(),
        formats: show::Formats::default(),
        caches: BTreeMap::new(),
        loaded: BTreeMap::new(),
    };
    let mut formatted = false;
    let mut held = super::slicers::Held::new();
    for &(id, path) in sheets {
        let entries = crate::opc::pivot::list(book, path)?;
        if entries.is_empty() {
            continue;
        }
        if !formatted {
            formatted = true;
            reader.formats = show::Formats::read(book, reader.system)?;
            reader.loaded = loaded(book, model, paths)?;
            held = super::slicers::held(book)?;
        }
        let mut reports = Vec::new();
        let (mut looks, mut counts) = (Vec::new(), Vec::new());
        for parts in entries {
            let xml = xml::parse(book.xml(&parts.table)?)?;
            let node = root(&xml, book.class.sheet(), "pivotTableDefinition")?;
            let area = output(id, node)?;
            looks.extend(look::read(node, reader.remaining)?);
            counts.extend(counted::read(node, reader.remaining)?);
            match reader.open(model, &parts, node, area) {
                Ok(mut pivot) => {
                    filters::rest(&mut pivot, |name, field, timed| {
                        let [name, field] = [name, field].map(str::to_lowercase);
                        held.contains(&(path.clone(), name, field, timed))
                    });
                    reports.push(pivot);
                }
                Err(Error::Unsupported) => {
                    model.report(DiagnosticKind::UnsupportedObject, Location::Cells(area))?;
                    if let Some(pivot) = reader.kept(model, &parts, area) {
                        let mut kept = model.kept_pivots().to_vec();
                        kept.push(pivot);
                        model.set_kept_pivots(kept);
                    }
                }
                Err(Error::Incomplete) => {
                    model.report(DiagnosticKind::UnresolvedDependency, Location::Cells(area))?
                }
                Err(e) => return Err(e),
            }
        }
        if !reports.is_empty() || !looks.is_empty() || !counts.is_empty() {
            let Object::Table(sheet) = model.object(id)? else {
                return Err(Error::InvalidRange);
            };
            let mut next = sheet.clone();
            next.set_pivots(reports)?;
            next.set_pivot_looks(looks)?;
            next.set_pivot_counts(counts);
            model.replace(id, Object::Table(next))?;
        }
    }
    Ok(())
}
