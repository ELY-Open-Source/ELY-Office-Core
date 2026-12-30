use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{Model, Object, ObjectId};
use roxmltree::Node;

use crate::odf::{OFFICE, TEXT};
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(crate) struct SourceParagraph<'a, 'i> {
    pub node: Node<'a, 'i>,
    pub fixed: bool,
    pub repeatable: bool,
}

pub(crate) fn opaque_blocks(model: &Model, part: &str) -> BTreeSet<usize> {
    model
        .diagnostics()
        .filter_map(|diagnostic| match &diagnostic.location {
            eoc_model::Location::Source {
                part: source,
                bytes,
                object: None,
            } if source.as_ref() == part
                && diagnostic.kind == eoc_model::DiagnosticKind::UnsupportedObject =>
            {
                Some(bytes.start)
            }
            _ => None,
        })
        .collect()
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

// A mixed paragraph and its retained inline objects must travel as one unit.
pub(crate) fn check_anchors(
    before: &Model,
    after: &Model,
    attached: &BTreeMap<ObjectId, Vec<ObjectId>>,
    removed: &mut BTreeSet<ObjectId>,
    changed: &mut BTreeSet<ObjectId>,
) -> Result<()> {
    if attached.is_empty() {
        return Ok(());
    }
    let mut positions = BTreeMap::new();
    for &id in after.order() {
        if after.picture_anchor(id)?.is_some() && before.object(id).is_err() {
            continue;
        }
        positions.insert(id, positions.len());
    }
    for (&owner, objects) in attached {
        let mut at = positions.get(&owner).copied();
        for &id in objects {
            let Some(&index) = positions.get(&id) else {
                removed.insert(id);
                changed.insert(owner);
                continue;
            };
            if at.map(|pos| pos + 1) != Some(index) {
                return Err(Error::Unrepresentable);
            }
            at = Some(index);
            if !matches!(
                (before.object(id)?, after.object(id)?),
                (Object::Equation(_), Object::Equation(_))
                    | (
                        Object::Drawing(_),
                        Object::Drawing(eoc_model::Drawing {
                            shape: eoc_model::Shape::Picture(_),
                            ..
                        })
                    )
            ) || after.object_style(id)?.is_some()
                || !after.text_formats(id)?.is_empty()
            {
                return Err(Error::Unrepresentable);
            }
            if before.object(id)? != after.object(id)?
                || before.picture_layout(id)? != after.picture_layout(id)?
                || before.picture_layer(id)? != after.picture_layer(id)?
                || before.drawing_style(id)? != after.drawing_style(id)?
                || before.picture_anchor(id)? != after.picture_anchor(id)?
            {
                changed.insert(owner);
            }
        }
    }
    Ok(())
}

pub(crate) struct Sequence<'m> {
    pub model: &'m Model,
    pub units: &'m [ObjectId],
    pub changed: Option<&'m BTreeSet<ObjectId>>,
}

impl<'m> From<&'m Model> for Sequence<'m> {
    fn from(model: &'m Model) -> Self {
        Self {
            model,
            units: model.order(),
            changed: None,
        }
    }
}

pub(crate) fn write<'a, 'i, 'm>(
    body: Node<'a, 'i>,
    terminal: Option<Node<'a, 'i>>,
    mut nodes: impl Iterator<Item = SourceParagraph<'a, 'i>>,
    before: impl Into<Sequence<'m>>,
    after: impl Into<Sequence<'m>>,
    edits: &mut Edits,
    mut render: impl FnMut(Option<(ObjectId, Node<'a, 'i>)>, ObjectId) -> Result<String>,
) -> Result<()> {
    let original = before.into();
    let target = after.into();
    let (before, after) = (original.model, target.model);
    let changed = |id| -> Result<bool> {
        Ok(target.changed.is_some_and(|set| set.contains(&id))
            || before.object(id)? != after.object(id)?
            || before.text_edits(id) != after.text_edits(id)
            || before.picture_layout(id)? != after.picture_layout(id)?
            || before.picture_layer(id)? != after.picture_layer(id)?
            || before.drawing_style(id)? != after.drawing_style(id)?
            || before.picture_anchor(id)? != after.picture_anchor(id)?
            || (matches!(before.object(id)?, Object::Paragraph(_))
                && (before.paragraph_format(id)? != after.paragraph_format(id)?
                    || before.object_style(id)? != after.object_style(id)?
                    || before.paragraph_properties(id)?.mark
                        != after.paragraph_properties(id)?.mark
                    || before.paragraph_properties(id)?.characters
                        != after.paragraph_properties(id)?.characters))
            || before.text_formats(id)? != after.text_formats(id)?)
    };
    let mut remaining = MAX_EXPANDED_BYTES;
    if original.units == target.units {
        for &id in original.units {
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
    for &id in original.units {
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
    let kept: BTreeSet<_> = target.units.iter().copied().collect();
    let mut next = target.units.iter().copied().peekable();
    for &id in original.units {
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
