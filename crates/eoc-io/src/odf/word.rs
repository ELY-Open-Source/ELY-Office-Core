use std::collections::BTreeSet;

use eoc_model::{Model, Object, ObjectId};
use roxmltree::Node;

use super::{TEXT, text};
use crate::xml::Edits;
use crate::{Error, MAX_EXPANDED_BYTES, Result};

fn paragraphs<'a, 's>(body: Node<'a, 's>) -> impl Iterator<Item = Node<'a, 's>> {
    body.children()
        .filter(|node| node.has_tag_name((TEXT, "p")) || node.has_tag_name((TEXT, "h")))
}

pub(super) fn read(body: Node<'_, '_>, model: &mut Model) -> Result<()> {
    let mut remaining = MAX_EXPANDED_BYTES;
    for p in paragraphs(body) {
        let value = text::read(p)?;
        remaining = remaining
            .checked_sub(value.len() + size_of::<Object>())
            .ok_or(Error::Limit)?;
        model.insert(Object::Paragraph(value))?;
    }
    Ok(())
}

fn paragraph(model: &Model, id: ObjectId) -> Result<&str> {
    match model.object(id)? {
        Object::Paragraph(s) => Ok(s),
        _ => Err(Error::Unrepresentable),
    }
}

pub(super) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
) -> Result<()> {
    let old: BTreeSet<_> = before.order().iter().copied().collect();
    let kept: BTreeSet<_> = after.order().iter().copied().collect();
    let mut next = after.order().iter().copied().peekable();
    let mut nodes = paragraphs(body);
    for &id in before.order() {
        let p = nodes.next().ok_or(Error::InvalidPackage)?;
        if !kept.contains(&id) {
            if !p.has_tag_name((TEXT, "p"))
                || p.attributes().len() > 0
                || !p.children().all(text::plain)
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(p.range(), String::new());
            continue;
        }
        while let Some(new_id) = next.next_if(|n| !old.contains(n)) {
            let pos = p.range().start;
            edits.replace(pos..pos, text::paragraph(paragraph(after, new_id)?)?);
        }
        if next.next() != Some(id) {
            return Err(Error::Unrepresentable);
        }
        let value = paragraph(after, id)?;
        if paragraph(before, id)? != value {
            text::set(p, value, edits)?;
        }
    }
    if nodes.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    let mut tail = String::new();
    for id in next {
        tail.push_str(&text::paragraph(paragraph(after, id)?)?);
    }
    if !tail.is_empty() {
        edits.append(body, tail)?;
    }
    Ok(())
}
