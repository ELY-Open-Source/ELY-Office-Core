//! ODF 1.2–1.4, Part 3 §15 and the corresponding animation/SMIL attributes.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    AnimationBuild as Build, AnimationDirection as Direction, AnimationEffect as Effect,
    AnimationEnd as End, AnimationStart as Start, Model, ObjectId, SlideAnimation as EffectNode,
    SlideId,
};
use roxmltree::Node;

use super::{ANIM, PRESENTATION, design, objects, text_box};
use crate::odf::{self, CONTENT, DRAW, STYLES, SVG, units};
use crate::slides::animation::common;
use crate::xml::{Edits, escape, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

mod decode;
mod encode;
mod save;
#[cfg(test)]
mod tests;

pub(crate) use save::{equivalent, prepare, write};

const SMIL: &str = "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0";
pub(super) const XML: &str = "http://www.w3.org/XML/1998/namespace";

type Frame<'a, 'i> = (Node<'a, 'i>, ObjectId);

fn path(value: &str) -> &str {
    let value = value.trim_end();
    value.strip_suffix(['E', 'e']).unwrap_or(value).trim_end()
}

pub(crate) fn frames<'a, 'i>(
    parts: &Parts,
    page: Node<'a, 'i>,
    model: &Model,
    ids: &[ObjectId],
) -> Result<Vec<Frame<'a, 'i>>> {
    let styles = parts
        .contains(STYLES)
        .then(|| parse(parts.text(STYLES)?))
        .transpose()?;
    let mut reader = odf::picture::Reader::new(
        parts,
        page.document().root_element(),
        styles.as_ref().map(|d| d.root_element()),
    )?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let items = objects::Items::collect(page, parts, |frame| reader.read(frame, &mut remaining))?;
    let ids = objects::layer_ids(model, ids)?;
    if ids.len() != items.entries.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(items
        .entries
        .into_iter()
        .map(|item| item.frame)
        .zip(ids)
        .collect())
}

fn key<'a>(node: Node<'a, '_>) -> Result<Option<&'a str>> {
    let xml = node.attribute((XML, "id"));
    let drawing = node.attribute((DRAW, "id"));
    if xml.zip(drawing).is_some_and(|(a, b)| a != b) {
        return Err(Error::Unrepresentable);
    }
    Ok(xml.or(drawing))
}

fn paragraphs<'a, 'i>(node: Node<'a, 'i>) -> Vec<Node<'a, 'i>> {
    text_box(node).map(design::paragraphs).unwrap_or_default()
}

pub(super) fn anchored_paragraphs<'a, 'i>(
    container: Node<'a, 'i>,
) -> Result<Option<Vec<Node<'a, 'i>>>> {
    let paragraphs = design::paragraphs(container);
    if !paragraphs.iter().any(|p| p.has_attribute((XML, "id"))) {
        return Ok(None);
    }
    let mut seen = BTreeSet::new();
    for p in &paragraphs {
        if let Some(id) = p.attribute((XML, "id")) {
            common::check(!id.is_empty() && seen.insert(id))?;
        }
        common::check(
            !p.descendants()
                .any(|n| n.has_tag_name((odf::TEXT, "line-break"))),
        )?;
    }
    Ok(Some(paragraphs))
}

fn animated(page: Node<'_, '_>) -> bool {
    page.children().any(|n| {
        n.tag_name().namespace() == Some(ANIM) || n.has_tag_name((PRESENTATION, "animations"))
    })
}

pub(crate) fn read(parts: &Parts, model: &mut Model, start: usize) -> Result<()> {
    let content = parts.text(CONTENT)?;
    if !content.contains(ANIM) && !content.contains("animations") {
        return Ok(());
    }
    let doc = parse(content)?;
    let body = odf::body(doc.root_element(), DocumentApp::Show)?;
    let pages = model.page_objects()?;
    let mut nodes = units(body, DocumentApp::Show).skip(start);
    for index in 0..model.slides().len() {
        let page = nodes.next().ok_or(Error::InvalidSlideIndex)?;
        if !animated(page) {
            continue;
        }
        let slide = model.slides()[index];
        let parsed = match frames(parts, page, model, &pages[&slide])
            .and_then(|data| decode::scan(page, &data, model, slide))
        {
            Ok(value) => value,
            Err(Error::Unsupported | Error::Unrepresentable) => {
                common::report(model, slide, CONTENT, page)?;
                continue;
            }
            Err(e) => return Err(e),
        };
        for issue in parsed.unsupported {
            common::report(model, slide, CONTENT, issue)?;
        }
        if !parsed.effects.is_empty() {
            model.set_slide_animations(
                slide,
                parsed.effects.into_iter().map(|(_, value)| value).collect(),
            )?;
        }
    }
    Ok(())
}
