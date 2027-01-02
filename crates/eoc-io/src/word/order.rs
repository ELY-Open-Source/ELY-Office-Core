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
    /// Its whole content may go with it, also marks that begin and end inside it.
    pub removable: bool,
    /// Set for the entries that follow the first one of a contents list.
    pub entry: Option<Entry>,
}

/// Entries come and go inside their list even though other paragraphs there are tied down.
pub(crate) struct Entry {
    pub removable: bool,
    /// Markup at the end of this entry that must outlive it.
    pub closing: Option<String>,
}

/// Holds the latest paragraph back, since it may have to take over the end of its list.
#[derive(Default)]
struct Emitter(Option<(Range<usize>, Option<String>)>);

impl Emitter {
    fn push(&mut self, range: Range<usize>, text: Option<String>, edits: &mut Edits) {
        if let Some((range, Some(text))) = self.0.replace((range, text)) {
            edits.replace(range, text);
        }
    }

    fn close(&mut self, xml: &str, closing: &str) -> Result<()> {
        let (range, text) = self.0.as_mut().ok_or(Error::Unrepresentable)?;
        let text = text.get_or_insert_with(|| xml[range.clone()].to_owned());
        let at = text.rfind("</").ok_or(Error::Unrepresentable)?;
        text.insert_str(at, closing);
        Ok(())
    }

    fn finish(self, edits: &mut Edits) {
        if let Some((range, Some(text))) = self.0 {
            edits.replace(range, text);
        }
    }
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
    for id in after.walk() {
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

/// Whether a block that both models know has another content or look of its own.
pub(crate) fn differs(before: &Model, after: &Model, id: ObjectId) -> Result<bool> {
    Ok(before.object(id)? != after.object(id)?
        || before.text_edits(id) != after.text_edits(id)
        || before.picture_layout(id)? != after.picture_layout(id)?
        || before.picture_layer(id)? != after.picture_layer(id)?
        || before.drawing_style(id)? != after.drawing_style(id)?
        || before.picture_anchor(id)? != after.picture_anchor(id)?
        || (matches!(before.object(id)?, Object::Paragraph(_))
            && (before.paragraph_format(id)? != after.paragraph_format(id)?
                || before.object_style(id)? != after.object_style(id)?
                || before.paragraph_properties(id)?.mark != after.paragraph_properties(id)?.mark
                || before.paragraph_properties(id)?.characters
                    != after.paragraph_properties(id)?.characters))
        || before.text_formats(id)? != after.text_formats(id)?)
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
        Ok(target.changed.is_some_and(|set| set.contains(&id)) || differs(before, after, id)?)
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
    let odf = body.has_tag_name((OFFICE, "text"));
    let kept: BTreeSet<_> = target.units.iter().copied().collect();
    let mut nodes = nodes.collect::<Vec<_>>().into_iter();
    let spans: Vec<_> = (original.units.iter().zip(nodes.as_slice()))
        .map(|(id, source)| (source.node.range(), kept.contains(id)))
        .collect();
    // A range that loses every block it touches goes with them.
    let goes = |range: &Range<usize>| {
        let first = spans.partition_point(|(span, _)| span.end <= range.start);
        let inside = || (spans[first..].iter()).take_while(|(span, _)| span.start < range.end);
        inside().all(|(_, kept)| !kept)
            && (inside().next()).is_some_and(|(span, _)| span.start <= range.start)
            && (inside().last()).is_some_and(|(span, _)| span.end >= range.end)
    };
    let mut sources = BTreeMap::new();
    let mut previous_end = None;
    let mut group = 0;
    for &id in original.units {
        let mut source = nodes.next().ok_or(Error::InvalidPackage)?;
        let span = source.node.range();
        let index = ranges.partition_point(|r| r.end <= span.start);
        let crossed = ranges[index..]
            .iter()
            .take_while(|r| r.start < span.end)
            .any(|r| (r.start < span.start || r.end > span.end) && !goes(r));
        // New text may stand before a paragraph unless a range that began earlier goes on there.
        let open = !odf
            && source.node.parent_element() == Some(body)
            && ranges[index..]
                .first()
                .is_none_or(|r| r.start >= span.start);
        source.removable &= source.node.parent_element() == Some(body) && !crossed;
        source.fixed |= source.node.parent_element() != Some(body)
            || ranges.get(index).is_some_and(|r| r.start < span.end);
        if source.fixed || previous_end.is_none_or(|end| !xml[end..span.start].trim().is_empty()) {
            group += 1;
        }
        previous_end = (!source.fixed).then_some(span.end);
        sources.insert(id, (group, source, open));
    }
    if nodes.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    let mut fragment = |id| {
        let origin = after.copy_source(id).unwrap_or(id);
        let source = match sources.get(&origin) {
            Some((_, p, _)) if origin != id && (p.fixed || !p.repeatable) => {
                return Err(Error::Unrepresentable);
            }
            Some((_, p, _)) => Some((origin, p.node)),
            None => None,
        };
        let result = render(source, id)?;
        remaining = remaining.checked_sub(result.len()).ok_or(Error::Limit)?;
        Ok(result)
    };
    let mut next = target.units.iter().copied().peekable();
    let mut emitter = Emitter::default();
    for &id in original.units {
        let (group, slot, open) = &sources[&id];
        let span = slot.node.range();
        if !kept.contains(&id) {
            if let Some(entry) = slot.entry.as_ref().filter(|entry| entry.removable) {
                if let Some(closing) = &entry.closing {
                    emitter.close(xml, closing)?;
                }
            } else if !slot.removable && (slot.fixed || !slot.repeatable) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(span, String::new());
            continue;
        }
        while let Some(new) = next.next_if(|new| !sources.contains_key(new)) {
            // Word also lets a table stand between two entries of a contents list.
            let listed = slot.entry.is_some()
                && match after.object(new)? {
                    Object::Table(_) => true,
                    Object::Paragraph(_) => after.paragraph_properties(new)?.continues_contents,
                    _ => false,
                };
            if slot.fixed && !listed && !open {
                return Err(Error::Unrepresentable);
            }
            emitter.push(span.start..span.start, Some(fragment(new)?), edits);
        }
        let target = next.next().ok_or(Error::Unrepresentable)?;
        if sources[&target].0 != *group {
            return Err(Error::Unrepresentable);
        }
        let text = if target != id || changed(id)? {
            Some(fragment(target)?)
        } else {
            None
        };
        emitter.push(span, text, edits);
    }
    emitter.finish(edits);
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
