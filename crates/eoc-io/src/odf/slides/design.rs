//! OpenDocument 1.2–1.4 §5.3 and Part 3 §§16.43–16.44.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    BoxDesign, BoxFit, BoxFont, BoxOverflow, BoxParagraph, BoxProperties, BoxThemeRun, BoxVertical,
    DiagnosticKind, Fill, Format, Location, Model, ObjectId, PageDesign, Placeholder,
    PlaceholderKind, SlideDesign, SlideLayer, SlideLayout, SlideMaster, SlidePaint, TextFormat,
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

pub(super) mod catalog;
mod encode;
mod paper;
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

fn next_paragraph(mut index: u32, text: &str, breaks: &mut BTreeSet<u32>) -> Result<u32> {
    for _ in text.matches('\n') {
        index = index.checked_add(1).ok_or(Error::Limit)?;
        breaks.insert(index);
    }
    index.checked_add(1).ok_or(Error::Limit)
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
            "p" => &["style-name", "id"],
            "span" => &["style-name"],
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

pub(super) fn inherited_frame(
    model: &Model,
    page: eoc_model::SlideId,
    frame: Node<'_, '_>,
) -> Result<Option<eoc_model::SlideRect>> {
    let Some(key) = placeholder(frame) else {
        return Ok(None);
    };
    let stored =
        frame.has_attribute((odf::SVG, "width")) && frame.has_attribute((odf::SVG, "height"));
    let inherited = match frame.attribute((PRESENTATION, "user-transformed")) {
        Some("false" | "0") => true,
        Some("true" | "1") => false,
        None => !stored,
        _ => return Err(Error::InvalidXml),
    };
    if !inherited {
        return Ok(None);
    }
    Ok(model.placeholder_frame(page, key)?)
}

pub(super) fn read(
    body: Node<'_, '_>,
    sheet: Option<Node<'_, '_>>,
    model: &mut Model,
    start: usize,
    frames: &[(Node<'_, '_>, ObjectId)],
    styles: &styles::Styles<'_, '_>,
    catalog: &catalog::Catalog<'_, '_>,
) -> Result<()> {
    paper::read(body, sheet, styles, catalog, model, start)?;
    let lists = flow::lists::Lists::new(body, sheet)?;
    for &(frame, id) in frames {
        let container = text_box(frame).ok_or(Error::InvalidPackage)?;
        let page = model.slide_of(id)?.ok_or(Error::InvalidPackage)?;
        let inherited = catalog.inherited(model.page_design(page)?, placeholder(frame));
        let edit_prompt = matches!(
            frame.attribute((PRESENTATION, "placeholder")),
            Some("true" | "1")
        );
        let inherit_frame = inherited_frame(model, page, frame)?.is_some();
        let result = styles.read_box(frame, container, &lists, inherited);
        match result {
            Ok((mut design, formats, protected)) => {
                design.edit_prompt = edit_prompt;
                design.inherit_frame = inherit_frame;
                model.record_box_design(id, design)?;
                model.record_text_formats(id, &formats)?;
                if protected && !matches!(super::editable_paragraph(container), Ok(Some(_))) {
                    report(model, container, id)?;
                }
            }
            Err(Error::Unsupported | Error::Unrepresentable) => {
                let mut design = BoxDesign::default();
                if edit_prompt || inherit_frame {
                    design.edit_prompt = edit_prompt;
                    design.inherit_frame = inherit_frame;
                    design.placeholder = placeholder(frame);
                }
                if eoc_model::EditTarget::Object(id)
                    .text(model)?
                    .contains('\n')
                {
                    let mut index = 0;
                    for p in paragraphs(container) {
                        let line = text::read(p, MAX_EXPANDED_BYTES)?;
                        index = next_paragraph(index, &line, &mut design.soft_breaks)?;
                    }
                }
                if edit_prompt || inherit_frame || !design.soft_breaks.is_empty() {
                    model.record_box_design(id, design)?;
                }
                report(model, container, id)?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
