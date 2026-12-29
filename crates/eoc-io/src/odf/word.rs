use std::collections::BTreeSet;

use eoc_model::{Model, Object, ObjectId};
use roxmltree::Node;

use super::{TEXT, text, units};
use crate::xml::Edits;
use crate::{DocumentApp, Error, Result};

pub(super) fn read(p: Node<'_, '_>, model: &mut Model, remaining: &mut usize) -> Result<()> {
    let limit = remaining
        .checked_sub(size_of::<Object>())
        .ok_or(Error::Limit)?;
    let value = text::read(p, limit)?;
    *remaining = limit - value.len();
    model.insert(Object::Paragraph(value))?;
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
    let mut nodes = units(body, DocumentApp::Doc);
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
