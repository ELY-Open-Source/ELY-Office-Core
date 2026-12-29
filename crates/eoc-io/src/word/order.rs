use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{Model, ObjectId};
use roxmltree::Node;

use crate::odf::{OFFICE, TEXT};
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(crate) struct SourceParagraph<'a, 'i> {
    pub node: Node<'a, 'i>,
    pub fixed: bool,
    pub repeatable: bool,
}

fn ranges(body: Node<'_, '_>) -> Result<Vec<Range<usize>>> {
    let odf = body.has_tag_name((OFFICE, "text"));
    let ns = if odf {
        TEXT
    } else {
        body.tag_name().namespace().ok_or(Error::InvalidPackage)?
    };
    let mut active = BTreeSet::new();
    let mut fields = 0usize;
    let mut start = 0;
    let mut ranges = Vec::new();
    for node in body
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(ns))
    {
        if !odf && !xml::selected(node) {
            continue;
        }
        let was_open = fields != 0 || !active.is_empty();
        let name = node.tag_name().name();
        if !odf && name == "fldChar" {
            match node.attribute((ns, "fldCharType")) {
                Some("begin") => fields += 1,
                Some("end") => fields = fields.checked_sub(1).ok_or(Error::Unrepresentable)?,
                Some("separate") if fields > 0 => continue,
                _ => return Err(Error::Unrepresentable),
            }
        } else {
            let (left, right) = if odf {
                ("-start", "-end")
            } else {
                ("Start", "End")
            };
            let Some(key) = name.strip_suffix(left).or_else(|| name.strip_suffix(right)) else {
                continue;
            };
            let attribute = match (odf, key) {
                (true, "bookmark" | "reference-mark") => "name",
                (true, "change") => "change-id",
                (true, "alphabetical-index-mark" | "toc-mark" | "user-index-mark") => "id",
                (false, "bookmark" | "perm") => "id",
                (false, range) if range.ends_with("Range") => "id",
                _ => continue,
            };
            let id = node
                .attribute((ns, attribute))
                .ok_or(Error::Unrepresentable)?;
            let changed = if name.ends_with(left) {
                active.insert((key, id))
            } else {
                active.remove(&(key, id))
            };
            if !changed {
                return Err(Error::Unrepresentable);
            }
        }
        if !was_open {
            start = node.range().start;
        }
        if active.is_empty() && fields == 0 {
            ranges.push(start..node.range().end);
        }
    }
    if !active.is_empty() || fields != 0 {
        return Err(Error::Unrepresentable);
    }
    Ok(ranges)
}

pub(crate) fn write<'a, 'i>(
    body: Node<'a, 'i>,
    terminal: Option<Node<'a, 'i>>,
    mut nodes: impl Iterator<Item = SourceParagraph<'a, 'i>>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
    mut render: impl FnMut(Option<(ObjectId, Node<'a, 'i>)>, ObjectId) -> Result<String>,
) -> Result<()> {
    let changed = |id| -> Result<bool> {
        Ok(before.object(id)? != after.object(id)?
            || before.text_edits(id) != after.text_edits(id)
            || before.paragraph_format(id)? != after.paragraph_format(id)?
            || before.text_formats(id)? != after.text_formats(id)?)
    };
    let mut remaining = MAX_EXPANDED_BYTES;
    if before.order() == after.order() {
        for &id in before.order() {
            let p = nodes.next().ok_or(Error::InvalidPackage)?.node;
            if changed(id)? {
                let result = render(Some((id, p)), id)?;
                remaining = remaining.checked_sub(result.len()).ok_or(Error::Limit)?;
                edits.replace(p.range(), result);
            }
        }
        if nodes.next().is_some() {
            return Err(Error::InvalidPackage);
        }
        return Ok(());
    }
    let xml = body.document().input_text();
    let ranges = ranges(body)?;
    let mut sources = BTreeMap::new();
    let mut previous_end = None;
    let mut group = 0;
    for &id in before.order() {
        let mut source = nodes.next().ok_or(Error::InvalidPackage)?;
        let span = source.node.range();
        let index = ranges.partition_point(|r| r.end <= span.start);
        source.fixed |= source.node.parent_element() != Some(body)
            || ranges.get(index).is_some_and(|r| r.start < span.end);
        if source.fixed || previous_end.is_none_or(|end| !xml[end..span.start].trim().is_empty()) {
            group += 1;
        }
        previous_end = (!source.fixed).then_some(span.end);
        sources.insert(id, (group, source));
    }
    if nodes.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    let mut fragment = |id| {
        let origin = after.copy_source(id).unwrap_or(id);
        let source = match sources.get(&origin) {
            Some((_, p)) if origin != id && (p.fixed || !p.repeatable) => {
                return Err(Error::Unrepresentable);
            }
            Some((_, p)) => Some((origin, p.node)),
            None => None,
        };
        let result = render(source, id)?;
        remaining = remaining.checked_sub(result.len()).ok_or(Error::Limit)?;
        Ok(result)
    };
    let kept: BTreeSet<_> = after.order().iter().copied().collect();
    let mut next = after.order().iter().copied().peekable();
    for &id in before.order() {
        let (group, slot) = &sources[&id];
        let span = slot.node.range();
        if !kept.contains(&id) {
            if slot.fixed || !slot.repeatable {
                return Err(Error::Unrepresentable);
            }
            edits.replace(span, String::new());
            continue;
        }
        while let Some(new) = next.next_if(|new| !sources.contains_key(new)) {
            if slot.fixed {
                return Err(Error::Unrepresentable);
            }
            edits.replace(span.start..span.start, fragment(new)?);
        }
        let target = next.next().ok_or(Error::Unrepresentable)?;
        if sources[&target].0 != *group {
            return Err(Error::Unrepresentable);
        }
        if target != id || changed(id)? {
            edits.replace(span, fragment(target)?);
        }
    }
    let mut tail = String::new();
    for id in next {
        let piece = fragment(id)?;
        tail.try_reserve(piece.len()).map_err(|_| Error::Limit)?;
        tail.push_str(&piece);
    }
    if !tail.is_empty() {
        if let Some(last) = terminal {
            if last.parent_element() != Some(body) {
                return Err(Error::Unrepresentable);
            }
            let at = last.range().start;
            edits.replace(at..at, tail);
        } else {
            edits.append(body, tail)?;
        }
    }
    Ok(())
}
