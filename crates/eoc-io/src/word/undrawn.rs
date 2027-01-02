//! Layout that Word shows and our pages do not show yet. It is kept and named, and never refused.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use crate::{Result, xml};

/// Whether the property changes what Word shows.
fn shows(node: Node<'_, '_>, w: &str) -> bool {
    let value = |name| node.attribute((w, name));
    let on = || !matches!(value("val"), Some("0" | "false" | "off"));
    let plain = |value: Option<&str>| matches!(value, None | Some("nil" | "none" | "auto"));
    match node.tag_name().name() {
        "framePr" => true,
        "pBdr" | "pgBorders" => xml::children(node)
            .filter(Node::is_element)
            .any(|edge| !matches!(edge.attribute((w, "val")), None | Some("nil" | "none"))),
        "shd" => {
            !plain(value("fill"))
                || node.has_attribute((w, "themeFill"))
                || !matches!(value("val"), None | Some("clear" | "nil"))
        }
        "textDirection" => !matches!(value("val"), None | Some("lrTb" | "lr" | "tb")),
        "textAlignment" => !matches!(value("val"), None | Some("auto" | "baseline")),
        "lnNumType" => value("countBy").is_some_and(|n| n != "0"),
        "mirrorIndents" | "rtlGutter" => on(),
        _ => false,
    }
}

fn properties<'a, 'i>(holder: Node<'a, 'i>, w: &str) -> impl Iterator<Item = Node<'a, 'i>> {
    let w = w.to_owned();
    xml::children(holder)
        .filter(move |n| n.is_element() && n.tag_name().namespace() == Some(&*w) && shows(*n, &w))
}

fn name(
    model: &mut Model,
    part: &Arc<str>,
    bytes: Range<usize>,
    object: Option<ObjectId>,
) -> Result<()> {
    Ok(model.report(
        DiagnosticKind::UnknownLayoutOption,
        Location::Source {
            part: Arc::clone(part),
            bytes,
            object,
        },
    )?)
}

fn paragraph_properties<'a, 'i>(p: Node<'a, 'i>, w: &str) -> Option<Node<'a, 'i>> {
    xml::children(p).find(|n| n.has_tag_name((w, "pPr")))
}

pub(super) fn paragraph(
    model: &mut Model,
    part: &Arc<str>,
    p: Node<'_, '_>,
    w: &str,
    (id, in_cell): (ObjectId, bool),
) -> Result<()> {
    let Some(pr) = paragraph_properties(p, w) else {
        return Ok(());
    };
    // Table cells show neither borders nor shading nor frames of their paragraphs yet.
    for node in properties(pr, w).filter(|node| in_cell || !super::flow::drawn(*node, w)) {
        name(model, part, node.range(), Some(id))?;
    }
    Ok(())
}

/// Page borders, line numbers and the text direction of a section.
pub(super) fn section(
    model: &mut Model,
    part: &Arc<str>,
    node: Node<'_, '_>,
    w: &str,
    owner: ObjectId,
) -> Result<()> {
    for node in properties(node, w) {
        name(model, part, node.range(), Some(owner))?;
    }
    Ok(())
}

/// The same for every paragraph of a header or footer part.
pub(super) fn running(root: Node<'_, '_>, w: &str) -> Vec<Range<usize>> {
    root.descendants()
        .filter(|n| n.has_tag_name((w, "pPr")) && xml::selected(*n))
        .flat_map(|pr| properties(pr, w))
        .map(|node| node.range())
        .collect()
}

pub(super) fn name_all(model: &mut Model, part: &str, found: &[Range<usize>]) -> Result<()> {
    let part: Arc<str> = part.into();
    for bytes in found {
        name(model, &part, bytes.clone(), None)?;
    }
    Ok(())
}

/// Properties of the paragraph styles that the body uses, each at the style that states it.
pub(super) fn styles(
    model: &mut Model,
    part: &str,
    root: Node<'_, '_>,
    body: Node<'_, '_>,
    w: &str,
) -> Result<()> {
    let part: Arc<str> = part.into();
    let mut known = BTreeMap::new();
    let mut default = None;
    for style in xml::children(root).filter(|n| {
        n.has_tag_name((w, "style")) && matches!(n.attribute((w, "type")), None | Some("paragraph"))
    }) {
        let Some(key) = style.attribute((w, "styleId")) else {
            continue;
        };
        if matches!(style.attribute((w, "default")), Some("1" | "true" | "on")) {
            default = Some(key);
        }
        known.insert(key, style);
    }
    let named = body
        .descendants()
        .filter(|n| n.has_tag_name((w, "pStyle")) && xml::selected(*n))
        .filter_map(|n| n.attribute((w, "val")));
    let used: BTreeSet<_> = named.chain(default).collect();
    let mut found = BTreeMap::new();
    for key in used {
        let (mut next, mut chain, mut set) = (Some(key), BTreeSet::new(), BTreeSet::new());
        while let Some(style) = next
            .filter(|key| chain.insert(*key))
            .and_then(|key| known.get(key))
        {
            let pr = paragraph_properties(*style, w);
            for node in pr.into_iter().flat_map(xml::children) {
                // A style hides what the one below it states.
                if node.is_element()
                    && set.insert(node.tag_name().name())
                    && node.tag_name().namespace() == Some(w)
                    && shows(node, w)
                    && !super::flow::drawn(node, w)
                {
                    found.insert(node.range().start, node.range());
                }
            }
            next = xml::children(*style)
                .find(|n| n.has_tag_name((w, "basedOn")))
                .and_then(|n| n.attribute((w, "val")));
        }
    }
    for bytes in found.into_values() {
        name(model, &part, bytes, None)?;
    }
    Ok(())
}
