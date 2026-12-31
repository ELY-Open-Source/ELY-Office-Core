//! MS-PPTX §§2.2.1, 2.6.1.1 and 5.4.
use eoc_model::{MorphMode, SlideTransition, TransitionEffect};
use roxmltree::Node;

use super::{MC, P14, Slot, effect_node, patch, slot};
use crate::opc::picture::set_attribute;
use crate::xml::{Edits, parse};
use crate::{Error, Result};

pub(super) const P159: &str = "http://schemas.microsoft.com/office/powerpoint/2015/09/main";

fn token(mode: MorphMode) -> &'static str {
    match mode {
        MorphMode::Object => "byObject",
        MorphMode::Word => "byWord",
        MorphMode::Character => "byChar",
    }
}

pub(super) fn read(node: Node<'_, '_>) -> Option<MorphMode> {
    if !node.has_tag_name((P159, "morph")) || node.first_element_child().is_some() {
        return None;
    }
    match node.attribute("option")?.trim() {
        "byObject" => Some(MorphMode::Object),
        "byWord" => Some(MorphMode::Word),
        "byChar" => Some(MorphMode::Character),
        _ => None,
    }
}

/// A morph element is only meaningful in a choice that requires its namespace.
pub(super) fn guarded(transition: Node<'_, '_>) -> bool {
    transition
        .parent_element()
        .filter(|n| n.has_tag_name((MC, "Choice")))
        .is_some_and(|choice| {
            choice.attribute("Requires").is_some_and(|list| {
                list.split_ascii_whitespace()
                    .any(|prefix| choice.lookup_namespace_uri(Some(prefix)) == Some(P159))
            })
        })
}

fn choice<'a, 'i>(primary: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    primary
        .parent_element()
        .filter(|n| n.has_tag_name((MC, "Choice")))
        .ok_or(Error::Unrepresentable)
}

fn with_slot(
    xml: &str,
    p: &str,
    edit: impl FnOnce(&Slot<'_, '_>, &mut Edits) -> Result<()>,
) -> Result<String> {
    let doc = parse(xml)?;
    let entry = slot(doc.root_element(), p)?;
    if !entry.writable {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    edit(&entry, &mut edits)?;
    edits.apply(xml)
}

fn select(xml: &str, p: &str, mode: MorphMode) -> Result<String> {
    with_slot(xml, p, |entry, edits| {
        let primary = *entry.branches.first().ok_or(Error::Unrepresentable)?;
        let morph = effect_node(primary, p)?.ok_or(Error::Unrepresentable)?;
        set_attribute(morph, "option", token(mode), edits)
    })
}

/// Turns a plain fade into a morph and keeps the fade for consumers without the extension.
fn promote(xml: &str, p: &str, mode: MorphMode) -> Result<String> {
    let morph = format!(
        r#"<p159:morph xmlns:p159="{P159}" option="{}"/>"#,
        token(mode)
    );
    with_slot(xml, p, |entry, edits| {
        let container = entry.container.ok_or(Error::Unrepresentable)?;
        let primary = *entry.branches.first().ok_or(Error::Unrepresentable)?;
        let fade = effect_node(primary, p)?.ok_or(Error::Unrepresentable)?;
        if container == primary {
            let mut inner = Edits::default();
            inner.replace(fade.range(), morph);
            let chosen = inner.apply_node(primary)?;
            let plain = &xml[primary.range()];
            edits.replace(
                primary.range(),
                format!(
                    r#"<mc:AlternateContent xmlns:mc="{MC}"><mc:Choice xmlns:p159="{P159}" Requires="p159">{chosen}</mc:Choice><mc:Fallback>{plain}</mc:Fallback></mc:AlternateContent>"#
                ),
            );
            return Ok(());
        }
        if entry.branches.len() < 2 {
            return Err(Error::Unrepresentable);
        }
        edits.replace(fade.range(), morph);
        let choice = choice(primary)?;
        let prefix = patch::prefix(choice, P159, "p159", edits)?;
        set_attribute(choice, "Requires", &prefix, edits)
    })
}

/// Turns a morph into a plain fade in every branch.
fn demote(xml: &str, p: &str) -> Result<String> {
    with_slot(xml, p, |entry, edits| {
        let (&primary, others) = entry.branches.split_first().ok_or(Error::Unrepresentable)?;
        let morph = effect_node(primary, p)?.ok_or(Error::Unrepresentable)?;
        edits.replace(morph.range(), format!(r#"<p:fade xmlns:p="{p}"/>"#));
        for &other in others {
            patch::change_effect(other, p, TransitionEffect::FadeSmoothly, edits)?;
        }
        let choice = choice(primary)?;
        let prefix = patch::prefix(choice, P14, "p14", edits)?;
        set_attribute(choice, "Requires", &prefix, edits)
    })
}

pub(super) fn update(
    root: Node<'_, '_>,
    p: &str,
    entry: &Slot<'_, '_>,
    next: SlideTransition,
) -> Result<String> {
    use TransitionEffect::{FadeSmoothly, Morph};
    let current = entry.value.effect;
    match (current, next.effect) {
        (Morph(old), Morph(mode)) => {
            let timed = SlideTransition {
                effect: current,
                ..next
            };
            let xml = patch::update(root, p, entry, timed)?;
            if old == mode {
                Ok(xml)
            } else {
                select(&xml, p, mode)
            }
        }
        (_, Morph(mode)) => {
            let plain = SlideTransition {
                effect: FadeSmoothly,
                ..next
            };
            promote(&patch::update(root, p, entry, plain)?, p, mode)
        }
        (Morph(_), _) => {
            let xml = demote(root.document().input_text(), p)?;
            let doc = parse(&xml)?;
            let entry = slot(doc.root_element(), p)?;
            patch::update(doc.root_element(), p, &entry, next)
        }
        _ => patch::update(root, p, entry, next),
    }
}

#[cfg(test)]
mod tests;
