use std::collections::BTreeSet;

use roxmltree::Node;

use super::{MC, order::Page, required};
use crate::xml::{Edits, selected};
use crate::{Conformance, Error, Result};

pub(super) fn properties<'a, 'i>(shape: Node<'a, 'i>, class: Conformance) -> Result<Node<'a, 'i>> {
    let p = class.presentation();
    let name = super::art::names(shape).0;
    required(required(shape, p, name)?, p, "cNvPr")
}

fn number(value: &str) -> Result<u32> {
    value.trim().parse().map_err(|_| Error::Unrepresentable)
}

pub(super) fn id(node: Node<'_, '_>) -> Result<u32> {
    number(node.attribute("id").ok_or(Error::Unrepresentable)?)
}

pub(super) fn crosses_choice(slide: Node<'_, '_>) -> bool {
    slide
        .ancestors()
        .chain(slide.children())
        .any(|n| n.has_tag_name((MC, "AlternateContent")))
}

fn verify_anchor(shape: Node<'_, '_>, class: Conformance, deleting: bool) -> Result<()> {
    let props = properties(shape, class)?;
    let p = class.presentation();
    let a = class.drawing();
    let group = shape.has_tag_name((p, "grpSp"));
    for node in shape.descendants().filter(Node::is_element) {
        if group
            && node.ancestors().take_while(|n| *n != shape).any(|n| {
                n.parent_element() == Some(shape)
                    && n.tag_name().namespace() == Some(p)
                    && matches!(
                        n.tag_name().name(),
                        "sp" | "pic" | "graphicFrame" | "grpSp" | "cxnSp"
                    )
            })
        {
            continue;
        }
        if node.has_tag_name((MC, "AlternateContent"))
            || (!deleting && node.has_tag_name((p, "ph")))
            || (deleting && ![Some(p), Some(a)].contains(&node.tag_name().namespace()))
        {
            return Err(Error::Unrepresentable);
        }
        for attr in node.attributes() {
            if attr.namespace() == Some(class.rel())
                || (node == props && attr.namespace().is_none() && attr.name() == "id")
                || (!deleting
                    && attr.namespace().is_none()
                    && attr.name() == "id"
                    && super::media::track(shape, node, class))
                || (attr.namespace().is_none()
                    && attr.name() == "id"
                    && (node.has_tag_name((a, "stCxn")) || node.has_tag_name((a, "endCxn"))))
            {
                continue;
            }
            if attr.name().eq_ignore_ascii_case("id")
                || attr.name().eq_ignore_ascii_case("creationId")
                || (deleting
                    && attr.namespace().is_some_and(|s| {
                        ![p, a, "http://www.w3.org/XML/1998/namespace"].contains(&s)
                    }))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

pub(super) fn check(
    slide: Node<'_, '_>,
    slots: &[(Node<'_, '_>, Node<'_, '_>)],
    order: &Page<'_>,
    class: Conformance,
) -> Result<BTreeSet<u32>> {
    check_slots(slide, slots, &order.deleted, order.structural, class)
}

pub(super) fn check_slots(
    slide: Node<'_, '_>,
    slots: &[(Node<'_, '_>, Node<'_, '_>)],
    removed: &BTreeSet<usize>,
    structural: bool,
    class: Conformance,
) -> Result<BTreeSet<u32>> {
    let mut reserved = BTreeSet::new();
    if !structural {
        return Ok(reserved);
    }
    if crosses_choice(slide) {
        return Err(Error::Unrepresentable);
    }
    let p = class.presentation();
    let mut active = BTreeSet::new();
    let root = slide.document().root_element();
    for node in root.descendants().filter(|n| n.has_tag_name((p, "cNvPr"))) {
        let value = id(node)?;
        reserved.insert(value);
        if selected(node) && !active.insert(value) {
            return Err(Error::Unrepresentable);
        }
    }
    let mut deleted = BTreeSet::new();
    for (i, &(shape, _)) in slots.iter().enumerate() {
        let value = id(properties(shape, class)?)?;
        if removed.contains(&i) {
            verify_anchor(shape, class, true)?;
            deleted.insert(value);
        }
    }
    for node in root.descendants().filter(Node::is_element) {
        let connector = node.has_tag_name((class.drawing(), "stCxn"))
            || node.has_tag_name((class.drawing(), "endCxn"));
        for attr in node.attributes() {
            let name = attr.name();
            if (connector && name == "id")
                || name.eq_ignore_ascii_case("spid")
                || name.eq_ignore_ascii_case("shapeId")
            {
                let target = number(attr.value())?;
                if deleted.contains(&target) || (selected(node) && !active.contains(&target)) {
                    return Err(Error::Unrepresentable);
                }
                reserved.insert(target);
            } else if matches!(name, "ref" | "idref" | "target" | "shape-id")
                && let Ok(target) = attr.value().trim().trim_start_matches('#').parse::<u32>()
            {
                if deleted.contains(&target) {
                    return Err(Error::Unrepresentable);
                }
                reserved.insert(target);
            }
        }
    }
    Ok(reserved)
}

pub(super) fn links<'a>(
    node: Node<'a, '_>,
    class: Conformance,
) -> impl Iterator<Item = (roxmltree::ExpandedName<'a, 'a>, &'a str, &'a str)> {
    node.descendants().flat_map(move |element| {
        element
            .attributes()
            .filter(move |a| {
                a.namespace() == Some(class.rel())
                    && !(a.name() == "id"
                        && a.value().is_empty()
                        && super::media::action(node, element, class))
            })
            .map(move |a| (element.tag_name(), a.name(), a.value()))
    })
}

pub(super) fn copy(
    shape: Node<'_, '_>,
    class: Conformance,
    next_id: u32,
    edits: &mut Edits,
) -> Result<()> {
    verify_anchor(shape, class, false)?;
    let id = properties(shape, class)?
        .attribute_node("id")
        .ok_or(Error::Unrepresentable)?;
    edits.replace(id.range_value(), next_id.to_string());
    Ok(())
}
