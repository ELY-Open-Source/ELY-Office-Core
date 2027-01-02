//! Drawings of a workbook in a package of the other conformance class.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Model, Object};
use roxmltree::Document;

use super::*;
use crate::opc::relationship::{self, Relation};
use crate::opc::{self, class};
use crate::sheet::holds_sparklines;
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, escape};
use crate::{MAX_EXPANDED_BYTES, Parts};

const MAIN: &str = "xl/workbook.xml";

/// What a conversion takes along: drawings and sparklines of each worksheet, and all parts that
/// they need.
#[derive(Default)]
pub(crate) struct Carried {
    pub drawings: Vec<Option<String>>,
    pub sparklines: Vec<Option<String>>,
    pub theme: Option<String>,
    /// The parts with their content types.
    pub parts: BTreeMap<String, String>,
}

/// Chart styles and newer charts have relationship types outside the standard.
fn follows(link: &Relation, class: Conformance) -> bool {
    ["chart", "image", "themeOverride", "chartUserShapes"]
        .iter()
        .any(|kind| link.matches(class, kind))
        || [
            CHARTEX_LINK,
            "http://schemas.microsoft.com/office/2011/relationships/chartStyle",
            "http://schemas.microsoft.com/office/2011/relationships/chartColorStyle",
        ]
        .contains(&link.kind.as_str())
}

/// Every part behind `start`. None when one of them belongs to something that stays behind.
fn behind(book: &Opc<'_>, start: &str) -> Result<Option<BTreeSet<String>>> {
    let mut found = BTreeSet::from([start.to_owned()]);
    let mut pending = vec![start.to_owned()];
    while let Some(path) = pending.pop() {
        for link in book.links.get(&path).into_iter().flat_map(|l| l.values()) {
            if link.external {
                if ["hyperlink", "image"]
                    .iter()
                    .any(|kind| link.matches(book.class, kind))
                {
                    continue;
                }
                return Ok(None);
            }
            if link.target.starts_with('#') && link.matches(book.class, "hyperlink") {
                continue;
            }
            if !follows(link, book.class) {
                return Ok(None);
            }
            let Ok(target) = link.internal(&path, book.parts) else {
                return Ok(None);
            };
            if found.insert(target.clone()) {
                pending.push(target);
            }
        }
    }
    Ok(Some(found))
}

/// Slicers, form controls and ink name parts of the workbook that a conversion does not write.
fn stands_alone(doc: &Document<'_>, class: Conformance) -> bool {
    doc.descendants()
        .filter(Node::is_element)
        .all(|node| match node.tag_name().name() {
            "graphicData" => node
                .attribute("uri")
                .is_some_and(|uri| uri == chart::namespace(class) || uri == chart::CHARTEX),
            "compatExt" | "contentPart" => false,
            _ => true,
        })
}

impl Carried {
    pub fn is_empty(&self) -> bool {
        let places = self.drawings.iter().chain(&self.sparklines);
        places.flatten().next().is_none()
    }
}

/// The groups of sparklines with the namespaces that they use, without their revision marks.
fn groups(sheet: Node<'_, '_>) -> Result<Option<String>> {
    let list = child(sheet, "extLst")?;
    let Some(ext) = list.and_then(|list| elements(list).find(|n| holds_sparklines(*n))) else {
        return Ok(None);
    };
    let mut edits = Edits::default();
    for node in ext.descendants().filter(Node::is_element) {
        for mark in node.attributes().filter(|a| a.name() == "uid") {
            edits.replace(mark.range(), String::new());
        }
    }
    let text = edits.apply_node(ext)?;
    let own = text.find('>').ok_or(Error::InvalidXml)?;
    let mut spaces = String::new();
    for space in ext.namespaces() {
        let key = space
            .name()
            .map_or("xmlns".to_owned(), |name| format!("xmlns:{name}"));
        if space.name() == Some("xml") || text[..own].contains(&format!(" {key}=")) {
            continue;
        }
        spaces.push_str(&format!(r#" {key}="{}""#, escape(space.uri())?));
    }
    let name = text.find([' ', '>', '/']).ok_or(Error::InvalidXml)?;
    Ok(Some(format!("{}{spaces}{}", &text[..name], &text[name..])))
}

/// Adds the groups at the end of the worksheet, where its extensions stand.
fn append(groups: &str, path: &str, to: Conformance, out: &mut Parts) -> Result<()> {
    let source = out.text(path)?;
    let blocks = Blocks::split(source, List::Rows)?;
    let frame = blocks.frame();
    let doc = xml::parse(&frame)?;
    let ns = to.sheet();
    let sheet = root(&doc, ns, "worksheet")?;
    let groups = class::translate(groups, to)?;
    let mut edits = Edits::default();
    match child(sheet, "extLst")? {
        Some(list) => edits.append(list, groups)?,
        None => edits.append(sheet, format!(r#"<extLst xmlns="{ns}">{groups}</extLst>"#))?,
    }
    let updated = blocks.frame_edits(edits).apply(source)?;
    out.set(path, updated)
}

pub(crate) fn carried(parts: &Parts) -> Result<Carried> {
    let book = Opc::open(parts)?;
    let types = xml::parse(parts.text(opc::TYPES)?)?;
    let mut result = Carried::default();
    let mut needed = BTreeSet::new();
    let paths = crate::sheet::worksheets(&book)?.1;
    for path in paths {
        let frame = Blocks::split(book.xml(&path)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        let sheet = root(&doc, book.class.sheet(), "worksheet")?;
        let mut drawing = part(&book, &path, sheet)?;
        if let Some(path) = &drawing {
            let alone = stands_alone(&xml::parse(book.xml(path)?)?, book.class);
            match behind(&book, path)?.filter(|_| alone) {
                Some(found) => needed.extend(found),
                None => drawing = None,
            }
        }
        result.drawings.push(drawing);
        result.sparklines.push(groups(sheet)?);
    }
    if result.is_empty() {
        return Ok(Carried::default());
    }
    // The colors and fonts come from the theme.
    if let Some(theme) = book.single_related(book.main, "theme")?
        && let Some(found) = behind(&book, &theme)?
    {
        needed.extend(found);
        result.theme = Some(theme);
    }
    for path in needed {
        let node = opc::declaration(types.root_element(), &path)?;
        let kind = node.attribute("ContentType").ok_or(Error::InvalidPackage)?;
        result.parts.insert(path, kind.to_owned());
    }
    Ok(result)
}

/// Excel repeats the box of a note here for readers without VML. Notes are written on their own.
fn without_notes(source: &str) -> Result<String> {
    let doc = xml::parse(source)?;
    let mut edits = Edits::default();
    for node in doc.root_element().children().filter(|n| is_note_box(*n)) {
        edits.replace(node.range(), String::new());
    }
    edits.apply(source)
}

fn links(all: &BTreeMap<String, Relation>, from: &str, to: Conformance) -> Result<String> {
    let mut text = format!(r#"<Relationships xmlns="{}">"#, relationship::NS);
    for (id, link) in all {
        let kind = class::address(&link.kind, to);
        let kind = escape(kind.as_deref().unwrap_or(&link.kind))?;
        let id = escape(id)?;
        let (target, mode) = if link.external {
            (escape(&link.target)?, r#" TargetMode="External""#)
        } else if link.target.starts_with('#') {
            (escape(&link.target)?, "")
        } else {
            let path = relationship::resolve(from, &link.target)?;
            (format!("/{}", escape(&path)?), "")
        };
        text.push_str(&format!(
            r#"<Relationship Id="{id}" Type="{kind}" Target="{target}"{mode}/>"#
        ));
    }
    text.push_str("</Relationships>");
    Ok(text)
}

fn is_markup(content: &str) -> bool {
    content.ends_with("+xml") && content != "image/svg+xml"
}

/// Adds the drawings and sparklines of `source` to the worksheets of `out`, which stand in the same order.
pub(crate) fn carry(
    source: &Parts,
    carried: &Carried,
    to: Conformance,
    out: &mut Parts,
) -> Result<()> {
    if carried.is_empty() {
        return Ok(());
    }
    let book = Opc::open(source)?;
    let starts: BTreeSet<_> = carried.drawings.iter().flatten().collect();
    let translated = |path: &str| -> Result<String> {
        let text = class::translate(book.xml(path)?, to)?;
        if text.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        Ok(text)
    };
    let mut types = String::new();
    for (path, content) in &carried.parts {
        crate::stream::checkpoint()?;
        if starts.contains(path) || carried.theme.as_ref() == Some(path) {
            continue;
        }
        let bytes = if is_markup(content) {
            translated(path)?.into_bytes()
        } else {
            source.bytes(path)?.to_vec()
        };
        out.add_bytes(path, bytes)?;
        types.push_str(&opc::override_xml(path, content)?);
        if let Some(all) = book.links.get(path) {
            out.add(&relationship::path(path), links(all, path, to)?)?;
        }
    }
    let declared = xml::parse(out.text(opc::TYPES)?)?;
    let mut edits = Edits::default();
    edits.append(declared.root_element(), types)?;
    let declared = edits.apply(declared.input_text())?;
    out.set(opc::TYPES, declared)?;
    if let Some(theme) = &carried.theme {
        let base = out.clone();
        let content = &carried.parts[theme];
        let bytes = translated(theme)?.into_bytes();
        let target = Opc::open(&base)?;
        let id = opc::attach_part(&target, out, MAIN, "theme", "xml", content, bytes)?;
        if let Some(all) = book.links.get(theme) {
            let path = Opc::open(out)?.related(MAIN, &id, "theme")?;
            out.add(&relationship::path(&path), links(all, theme, to)?)?;
        }
    }
    let base = out.clone();
    let sheets = crate::sheet::worksheets(&Opc::open(&base)?)?.1;
    if sheets.len() != carried.drawings.len() {
        return Err(Error::Unrepresentable);
    }
    for (sheet, groups) in sheets.iter().zip(&carried.sparklines) {
        if let Some(groups) = groups {
            append(groups, sheet, to, out)?;
        }
    }
    for (sheet, drawing) in sheets.iter().zip(&carried.drawings) {
        let Some(drawing) = drawing else { continue };
        let base = out.clone();
        let text = class::translate(&without_notes(book.xml(drawing)?)?, to)?;
        let path = insert::start(&Opc::open(&base)?, sheet, text, out)?;
        if let Some(all) = book.links.get(drawing) {
            out.add(&relationship::path(&path), links(all, drawing, to)?)?;
        }
    }
    Ok(())
}

/// Checks that the converted workbook holds the same drawings above the same cells.
pub(crate) fn verify(before: &Model, after: &Model, carried: &Carried) -> Result<()> {
    if carried.is_empty() {
        return Ok(());
    }
    let orders = [before.order(), after.order()];
    if orders
        .iter()
        .any(|order| order.len() != carried.drawings.len())
    {
        return Err(Error::Unrepresentable);
    }
    let pairs = orders[0].iter().zip(orders[1]);
    let tables: BTreeMap<ObjectId, ObjectId> = pairs.clone().map(|(&a, &b)| (a, b)).collect();
    for ((&a, &b), drawing) in pairs.zip(&carried.drawings) {
        let (Object::Table(a), Object::Table(b)) = (before.object(a)?, after.object(b)?) else {
            return Err(Error::Unrepresentable);
        };
        if drawing.is_none() {
            continue;
        }
        // Controls are parts of the worksheet, and a conversion names them as a loss.
        let carried = |d: &&SheetDrawing| !matches!(d.graphic, SheetGraphic::Control(_));
        let drawings = a.drawings().iter().filter(carried);
        let expected = drawings.map(|drawing| bound(drawing, &tables));
        if expected.collect::<Result<Vec<_>>>()? != b.drawings() {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

/// The same drawing with its ranges on the tables of the other document.
fn bound(drawing: &SheetDrawing, tables: &BTreeMap<ObjectId, ObjectId>) -> Result<SheetDrawing> {
    let mut drawing = drawing.clone();
    let mut places: Vec<&mut ObjectId> = Vec::new();
    match &mut drawing.graphic {
        SheetGraphic::Chart(chart) => {
            places.extend(
                chart
                    .series
                    .iter_mut()
                    .flat_map(|series| series.tables_mut()),
            );
        }
        SheetGraphic::Extended(chart) => {
            for series in &mut chart.series {
                let ranges = [
                    &mut series.values,
                    &mut series.categories,
                    &mut series.name_cells,
                ];
                places.extend(ranges.into_iter().flatten().map(|range| &mut range.table));
            }
            let axes = chart.axes.iter_mut().filter_map(|axis| axis.title.as_mut());
            let titles = chart.title.iter_mut().chain(axes);
            places.extend(titles.filter_map(|title| Some(&mut title.cell.as_mut()?.table)));
        }
        // A drawing part with one of these is not carried.
        SheetGraphic::Control(_) | SheetGraphic::Slicer(_) | SheetGraphic::Timeline(_) => {
            return Err(Error::Unrepresentable);
        }
        SheetGraphic::Shapes { .. } | SheetGraphic::Unsupported => {}
    }
    let named = drawing.references.iter_mut().flatten();
    places.extend(named.map(|range| &mut range.table));
    for place in places {
        *place = *tables.get(place).ok_or(Error::Unrepresentable)?;
    }
    Ok(drawing)
}
