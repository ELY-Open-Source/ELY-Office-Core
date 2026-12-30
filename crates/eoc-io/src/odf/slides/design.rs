//! OpenDocument 1.2–1.4 §5.3 and Part 3 §§16.43–16.44.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BoxDesign, BoxFit, BoxParagraph, BoxProperties, BoxVertical, DiagnosticKind, Fill, Format,
    Location, Model, ObjectId, PageDesign, Placeholder, PlaceholderKind, SlideDesign, SlideLayer,
    SlideLayout, SlideMaster, SlidePaint, TextFormat,
};
use roxmltree::Node;

use super::{PRESENTATION, cm, emu, objects, paragraph, text_box};
use crate::odf::{
    self, CONTENT, DRAW, OFFICE, STYLE, STYLES, TEXT,
    text::{self, FO},
    units,
    word::{flow, properties},
};
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

mod catalog;
mod encode;
mod patch;
mod save;
pub(super) mod styles;
#[cfg(test)]
mod tests;

pub(crate) use save::write;

pub(super) fn paragraphs<'a, 'i>(container: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    container
        .descendants()
        .filter(|p| {
            paragraph(*p)
                && p.ancestors()
                    .skip(1)
                    .take_while(|n| *n != container)
                    .all(|n| {
                        n.tag_name().namespace() == Some(TEXT)
                            && matches!(
                                n.tag_name().name(),
                                "list" | "list-header" | "list-item" | "numbered-paragraph"
                            )
                    })
        })
        .collect()
}

pub(super) fn editable(container: Node<'_, '_>) -> bool {
    container.descendants().skip(1).all(|n| {
        if text::plain(n) {
            return true;
        }
        if n.tag_name().namespace() != Some(TEXT) {
            return false;
        }
        let attrs: &[&str] = match n.tag_name().name() {
            "p" | "span" => &["style-name"],
            "list" => &["style-name", "continue-list", "continue-numbering"],
            "list-item" => &["start-value", "style-override"],
            "numbered-paragraph" => &["list-id", "level", "style-name", "start-value"],
            _ => return false,
        };
        n.attributes().all(|a| {
            (a.namespace() == Some(TEXT) && attrs.contains(&a.name()))
                || (matches!(n.tag_name().name(), "p" | "list")
                    && a.namespace() == Some(super::animation::XML)
                    && a.name() == "id"
                    && !a.value().is_empty())
        })
    })
}

fn role(name: &str) -> Option<Placeholder> {
    use PlaceholderKind::*;
    let kind = match name {
        "title" => Title,
        "subtitle" => Subtitle,
        "outline" => Body,
        "graphic" => Picture,
        "object" => Object,
        "chart" => Chart,
        "table" => Table,
        "orgchart" => Diagram,
        "page" => SlideImage,
        "header" => Header,
        "footer" => Footer,
        "date-time" => Date,
        "page-number" => SlideNumber,
        _ => return None,
    };
    Some(Placeholder { kind, index: None })
}

pub(super) fn placeholder(frame: Node<'_, '_>) -> Option<Placeholder> {
    role(frame.attribute((PRESENTATION, "class"))?)
}

fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::Unrepresentable)
    }
}

fn report(model: &mut Model, container: Node<'_, '_>, id: ObjectId) -> Result<()> {
    if !model.diagnostics().any(|d| {
        d.location.object() == Some(id)
            && matches!(
                d.kind,
                DiagnosticKind::UnsupportedObject | DiagnosticKind::UnresolvedDependency
            )
    }) {
        model.report(
            DiagnosticKind::UnsupportedObject,
            Location::Source {
                part: CONTENT.into(),
                bytes: container.range(),
                object: Some(id),
            },
        )?;
    }
    Ok(())
}

pub(super) fn read(
    body: Node<'_, '_>,
    sheet: Option<Node<'_, '_>>,
    model: &mut Model,
    start: usize,
    frames: &[(Node<'_, '_>, ObjectId)],
) -> Result<()> {
    let root = body.document().root_element();
    let styles = styles::Styles::new(root, sheet);
    let catalog = catalog::Catalog::read(body, sheet, &styles)?;
    let pages: Vec<_> = model.slides().to_vec();
    model.set_slide_design(catalog.design.clone())?;
    for (page, id) in units(body, DocumentApp::Show).skip(start).zip(pages) {
        model.set_page_design(id, catalog.page(page, &styles)?)?;
    }
    let lists = flow::lists::Lists::new(body, sheet)?;
    for &(frame, id) in frames {
        let container = text_box(frame).ok_or(Error::InvalidPackage)?;
        let page = model.slide_of(id)?.ok_or(Error::InvalidPackage)?;
        let inherited = catalog.inherited(model.page_design(page)?, placeholder(frame));
        let result = styles.read_box(frame, container, &lists, inherited);
        match result {
            Ok((design, formats, protected)) => {
                model.record_box_design(id, design)?;
                model.record_text_formats(id, &formats)?;
                if protected && !matches!(super::editable_paragraph(container), Ok(Some(_))) {
                    report(model, container, id)?;
                }
            }
            Err(Error::Unsupported | Error::Unrepresentable) => report(model, container, id)?,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
