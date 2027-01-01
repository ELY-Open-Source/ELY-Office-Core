use std::collections::BTreeSet;

use eoc_model::{CellRange, ObjectId};
use eoc_table::formula::from_open_formula;
use roxmltree::Node;

use super::scope::area;
use crate::odf::{self, CONTENT, DRAW, XLINK};
use crate::opc::Opc;
use crate::xml::blocks::{Blocks, List};
use crate::{Conformance, DocumentApp, Error, FileFormat, Input, Package, Result, sheet, xml};

/// A drawing the worksheet model does not hold. The rebuilt copy never contains it.
#[derive(Clone, Debug)]
pub(super) struct Graphic {
    pub sheet: ObjectId,
    pub part: String,
    pub place: Option<CellRange>,
    pub chart: bool,
    pub sources: Vec<String>,
}

pub(super) fn read(package: &Package) -> Result<Vec<Graphic>> {
    match package.input {
        Input::Document(FileFormat::Xlsx(class)) | Input::Template(FileFormat::Xlsx(class)) => {
            xlsx(package, class)
        }
        Input::Document(FileFormat::Ods(_)) | Input::Template(FileFormat::Ods(_)) => ods(package),
        _ => Ok(Vec::new()),
    }
}

fn corner(node: Option<Node<'_, '_>>) -> Result<Option<(u32, u32)>> {
    let Some(node) = node else { return Ok(None) };
    let value = |name: &str| -> Result<u32> {
        node.children()
            .find(|n| n.tag_name().name() == name)
            .and_then(|n| n.text())
            .and_then(|s| s.trim().parse().ok())
            .ok_or(Error::InvalidXml)
    };
    Ok(Some((value("row")?, value("col")?)))
}

fn formulas(source: &str) -> Result<Vec<String>> {
    let doc = xml::parse(source)?;
    let found: BTreeSet<_> = doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "f")
        .filter_map(|n| n.text())
        .map(|s| format!("={}", s.trim()))
        .collect();
    Ok(found.into_iter().collect())
}

fn xlsx(package: &Package, class: Conformance) -> Result<Vec<Graphic>> {
    let book = Opc::open(&package.parts)?;
    let (_, paths) = sheet::worksheets(&book)?;
    let mut out = Vec::new();
    for (&sheet, path) in package.base.model().order().iter().zip(&paths) {
        let frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        let doc = xml::parse(&frame)?;
        let Some(link) = sheet::child(doc.root_element(), "drawing")? else {
            continue;
        };
        let id = link
            .attribute((class.rel(), "id"))
            .ok_or(Error::InvalidXml)?;
        let drawing = book.related(path, id, "drawing")?;
        let doc = xml::parse(book.xml(&drawing)?)?;
        for anchor in doc.root_element().children().filter(|n| {
            matches!(
                n.tag_name().name(),
                "twoCellAnchor" | "oneCellAnchor" | "absoluteAnchor"
            )
        }) {
            let side = |name: &str| anchor.children().find(|n| n.tag_name().name() == name);
            let from = corner(side("from"))?;
            let to = corner(side("to"))?;
            // Without an end cell the extent is unknown, so treat the drawing as reaching the sheet edge.
            let place = from.map(|(row, column)| {
                let (bottom, right) = to.unwrap_or((sheet::ROWS - 1, sheet::COLUMNS - 1));
                area(
                    sheet,
                    row..bottom.max(row).saturating_add(1),
                    column..right.max(column).saturating_add(1),
                )
            });
            let mut charts = 0;
            for node in anchor
                .descendants()
                .filter(|n| n.is_element() && n.tag_name().name() == "chart")
            {
                let Some(link) = node.attribute((class.rel(), "id")) else {
                    continue;
                };
                let part = book
                    .links
                    .get(drawing.as_str())
                    .and_then(|links| links.get(link))
                    .ok_or(Error::InvalidPackage)?
                    .internal(&drawing, &package.parts)?;
                out.push(Graphic {
                    sheet,
                    sources: formulas(book.xml(&part)?)?,
                    part,
                    place,
                    chart: true,
                });
                charts += 1;
            }
            if charts == 0 {
                out.push(Graphic {
                    sheet,
                    part: drawing.clone(),
                    place,
                    chart: false,
                    sources: Vec::new(),
                });
            }
        }
    }
    Ok(out)
}

fn ods(package: &Package) -> Result<Vec<Graphic>> {
    let doc = xml::parse(package.parts.text(CONTENT)?)?;
    let body = odf::body(doc.root_element(), DocumentApp::Table)?;
    let mut out = Vec::new();
    for (&sheet, tab) in package
        .base
        .model()
        .order()
        .iter()
        .zip(odf::units(body, DocumentApp::Table))
    {
        for node in tab.descendants().filter(|n| {
            n.tag_name().namespace() == Some(DRAW)
                && n.parent_element()
                    .is_none_or(|p| p.tag_name().namespace() != Some(DRAW))
        }) {
            let part = node
                .descendants()
                .filter(|n| n.has_tag_name((DRAW, "object")))
                .find_map(|n| n.attribute((XLINK, "href")))
                .map(|s| format!("{}/content.xml", s.trim_start_matches("./")))
                .filter(|path| package.parts.contains(path));
            let mut sources = BTreeSet::new();
            if let Some(path) = &part {
                let doc = xml::parse(package.parts.text(path)?)?;
                for list in doc.descendants().flat_map(|n| n.attributes()).filter(|a| {
                    a.name().ends_with("cell-range-address") || a.name() == "label-cell-address"
                }) {
                    for item in list.value().split_ascii_whitespace() {
                        // An unreadable address stays an empty formula, which counts as unresolved.
                        sources.insert(
                            from_open_formula(&format!("of:=[{item}]")).unwrap_or_default(),
                        );
                    }
                }
            }
            out.push(Graphic {
                sheet,
                chart: part.is_some(),
                part: part.unwrap_or_else(|| node.tag_name().name().to_owned()),
                place: None,
                sources: sources.into_iter().collect(),
            });
        }
    }
    Ok(out)
}
