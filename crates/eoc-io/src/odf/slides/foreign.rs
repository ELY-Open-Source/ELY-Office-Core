//! Finds frame styles that the model does not describe.
use eoc_model::SlideId;

use super::*;
use crate::Parts;
use crate::slides::Unmodelled;
use crate::xml::parse;

const KNOWN: [&str; 34] = [
    "fill",
    "fill-color",
    "opacity",
    "stroke",
    "stroke-width",
    "stroke-color",
    "stroke-opacity",
    "shadow",
    "shadow-color",
    "shadow-offset-x",
    "shadow-offset-y",
    "shadow-opacity",
    "padding",
    "padding-top",
    "padding-right",
    "padding-bottom",
    "padding-left",
    "textarea-vertical-align",
    "textarea-horizontal-align",
    "auto-grow-height",
    "auto-grow-width",
    "fit-to-size",
    "shrink-to-fit",
    "wrap-option",
    "writing-mode",
    "min-height",
    "min-width",
    "protect",
    "clip",
    "mirror",
    "rel-width",
    "rel-height",
    "wrap",
    "flow-with-text",
];

pub(crate) fn unmodelled(parts: &Parts, model: &Model, page: SlideId) -> Result<Vec<Unmodelled>> {
    let doc = parse(parts.text(CONTENT)?)?;
    let root = doc.root_element();
    let styles = parse(parts.text(super::super::STYLES)?)?;
    let body = super::super::body(root, DocumentApp::Show)?;
    let index = model
        .slides()
        .iter()
        .position(|id| *id == page)
        .ok_or(Error::InvalidSlideIndex)?;
    let node = units(body, DocumentApp::Show)
        .nth(index)
        .ok_or(Error::InvalidSlideIndex)?;
    let pages = model.page_objects()?;
    let ids = objects::layer_ids(model, &pages[&page])?;
    let mut reader = picture::Reader::new(parts, root, Some(styles.root_element()))?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let items = objects::Items::collect(node, parts, |f| reader.read(f, &mut remaining))?;
    if items.entries.len() != ids.len() {
        return Err(Error::Unrepresentable);
    }
    let mut result = Vec::new();
    for (item, object) in items.entries.iter().zip(ids) {
        let name = item
            .frame
            .attribute((PRESENTATION, "style-name"))
            .or_else(|| item.frame.attribute((DRAW, "style-name")));
        let style = root
            .descendants()
            .find(|n| n.has_tag_name((STYLE, "style")) && n.attribute((STYLE, "name")) == name);
        for props in style
            .into_iter()
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name((STYLE, "graphic-properties")))
        {
            for attr in props.attributes().filter(|a| !KNOWN.contains(&a.name())) {
                result.push(Unmodelled {
                    object,
                    bytes: attr.range(),
                    name: attr.name().to_owned(),
                });
            }
        }
        for child in item
            .frame
            .children()
            .filter(|n| n.has_tag_name((SVG, "title")) || n.has_tag_name((SVG, "desc")))
            .filter(|_| item.kind != objects::Kind::Image)
        {
            result.push(Unmodelled {
                object,
                bytes: child.range(),
                name: child.tag_name().name().to_owned(),
            });
        }
    }
    Ok(result)
}

/// Whether the master of a page draws shapes besides its placeholders.
pub(crate) fn decorated(parts: &Parts, model: &Model, page: SlideId) -> Result<bool> {
    let doc = parse(parts.text(CONTENT)?)?;
    let styles = parse(parts.text(super::super::STYLES)?)?;
    let body = super::super::body(doc.root_element(), DocumentApp::Show)?;
    let index = model.slides().iter().position(|id| *id == page);
    let name = index
        .and_then(|index| units(body, DocumentApp::Show).nth(index))
        .and_then(|node| node.attribute((DRAW, "master-page-name")));
    Ok(styles
        .root_element()
        .descendants()
        .filter(|n| n.has_tag_name((STYLE, "master-page")) && n.attribute((STYLE, "name")) == name)
        .flat_map(|n| n.children())
        .any(|n| {
            n.tag_name().namespace() == Some(DRAW)
                && !n.has_tag_name((DRAW, "layer-set"))
                && !n.has_attribute((PRESENTATION, "class"))
        }))
}
