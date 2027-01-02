//! Place pictures in their owning paragraph after text and formatting edits have settled.
use super::*;
use crate::word::{self, Segment};

impl Layout<'_, '_> {
    pub(super) fn plan_anchors(
        &mut self,
        before: &Model,
        after: &Model,
        inline: &mut BTreeSet<ObjectId>,
    ) -> Result<()> {
        let mut owner = None;
        let mut changed = BTreeSet::new();
        for id in after.walk_text() {
            let Some((paragraph, byte)) = after.picture_anchor(id)? else {
                if !inline.contains(&id) {
                    owner = Some(id);
                }
                continue;
            };
            if owner != Some(paragraph) {
                return Err(Error::Unrepresentable);
            }
            let targets = self.anchors.entry(paragraph).or_default();
            if targets.last().is_some_and(|&(_, at)| at > byte) {
                return Err(Error::Unrepresentable);
            }
            if !inline.contains(&id) {
                if before.object(id).is_ok() || after.copy_source(id).is_some() {
                    return Err(Error::Unrepresentable);
                }
                inline.insert(id);
                changed.insert(paragraph);
            } else if before.picture_anchor(id)? != Some((paragraph, byte))
                || targets.is_empty() && before.object(paragraph)? != after.object(paragraph)?
            {
                changed.insert(paragraph);
            }
            targets.push((id, byte));
        }
        self.anchors.retain(|id, _| changed.contains(id));
        Ok(())
    }
}

impl Writer<'_, '_> {
    pub(in crate::word) fn write_anchors(
        &mut self,
        layout: &Layout<'_, '_>,
        source: String,
    ) -> Result<String> {
        if layout.anchors.is_empty() {
            return Ok(source);
        }
        let class = self.book.class;
        let w = class.word();
        let doc = xml::parse(&source)?;
        let body = word::body(doc.root_element(), class)?;
        let fields = word::runs::fields(body, w);
        let model = self.after;
        let mut ids = layout
            .target
            .iter()
            .copied()
            .filter(|&id| !matches!(model.object(id), Ok(Object::Table(_))));
        let mut edits = Edits::default();
        let mut budget = crate::MAX_EXPANDED_BYTES;
        for p in paragraphs(body, w) {
            let id = ids.next().ok_or(Error::Unrepresentable)?;
            let Some(ordered) = layout.anchors.get(&id) else {
                continue;
            };
            let word::Paragraph { text, segments } = word::collect(p, w)?;
            if word::model_text(self.after, id)? != text {
                return Err(Error::Unrepresentable);
            }
            let objects = word::inline(p, class, &fields, &mut budget)?;
            let mut current = objects.iter();
            let mut retained = Vec::new();
            for &(key, byte) in ordered {
                let known = layout.frames.contains_key(&key) || layout.equations.contains_key(&key);
                let frame = if known {
                    let node = current.next().ok_or(Error::Unrepresentable)?.node();
                    Some((node, byte_at(&segments, node)))
                } else {
                    None
                };
                retained.push((key, byte, frame));
            }
            if current.next().is_some() {
                return Err(Error::Unrepresentable);
            }
            if retained
                .iter()
                .all(|&(_, byte, frame)| frame.is_some_and(|(_, at)| at == byte))
            {
                continue;
            }
            let i = fields.partition_point(|r| r.end <= p.range().start);
            if !plain(p, w) || fields.get(i).is_some_and(|r| r.start < p.range().end) {
                return Err(Error::Unrepresentable);
            }
            let mut splits = BTreeMap::<usize, Vec<(usize, String)>>::new();
            for group in retained.chunk_by(|left, right| left.1 == right.1) {
                let byte = group[0].1;
                let mut pending = String::new();
                let mut last = None;
                for &(key, _, frame) in group {
                    if let Some((node, at)) = frame {
                        if at == byte {
                            if !pending.is_empty() {
                                let start = node.range().start;
                                edits.replace(start..start, std::mem::take(&mut pending));
                            }
                            last = Some(node.range().end);
                        } else {
                            let target = segment(&segments, byte).ok_or(Error::Unrepresentable)?;
                            let run = segments[target].node.parent_element();
                            let equation = layout.equations.contains_key(&key);
                            if !equation && node.parent_element() != run || group.len() != 1 {
                                return Err(Error::Unrepresentable);
                            }
                            let moved = &source[node.range()];
                            if equation {
                                let run = run.ok_or(Error::Unrepresentable)?;
                                pending.push_str(&between_runs(moved, Some(run), p, w)?);
                            } else {
                                pending.push_str(moved);
                            }
                            edits.replace(node.range(), String::new());
                        }
                    } else {
                        let picture = if let Object::Equation(value) = model.object(key)? {
                            let run = segment(&segments, byte)
                                .and_then(|index| segments[index].node.parent_element());
                            let math = crate::math::write_omml(value, class)?;
                            between_runs(&math, run, p, w)?
                        } else {
                            self.new_picture(key, layout.layers.get(&key).copied())?
                        };
                        budget = budget.checked_sub(picture.len()).ok_or(Error::Limit)?;
                        pending.push_str(&picture);
                    }
                }
                if pending.is_empty() {
                    continue;
                }
                if let Some(end) = last {
                    edits.replace(end..end, pending);
                } else if let Some(index) = segment(&segments, byte) {
                    let seg = &segments[index];
                    if byte == seg.bytes.start || byte == seg.bytes.end {
                        let at = if byte == seg.bytes.start {
                            seg.node.range().start
                        } else {
                            seg.node.range().end
                        };
                        edits.replace(at..at, pending);
                    } else {
                        splits
                            .entry(index)
                            .or_default()
                            .push((byte - seg.bytes.start, pending));
                    }
                } else if text.is_empty() && byte == 0 {
                    let prefix = word::prefix(p, w)?;
                    let mut value = format!("<{prefix}r>{pending}</{prefix}r>");
                    if ordered.len() == 1
                        && p.attributes().len() == 0
                        && p.children().all(word::whitespace)
                    {
                        value.push_str(&format!("<{prefix}r/>"));
                    }
                    edits.append(p, value)?;
                } else {
                    return Err(Error::Unrepresentable);
                }
            }
            for (index, items) in splits {
                let seg = &segments[index];
                split(seg.node, w, &text[seg.bytes.clone()], items, &mut edits)?;
            }
        }
        if ids.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        edits.apply(&source)
    }
}

fn segment(segments: &[Segment<'_, '_>], byte: usize) -> Option<usize> {
    let index = segments.partition_point(|s| s.bytes.end < byte);
    segments
        .get(index)
        .filter(|s| s.bytes.start <= byte)
        .map(|_| index)
}

fn plain(p: Node<'_, '_>, w: &str) -> bool {
    p.children().all(|run| {
        word::whitespace(run)
            || word::equations::is_math(run)
            || run.has_tag_name((w, "pPr"))
            || run.has_tag_name((w, "r"))
                && run.children().all(|node| {
                    word::simple_content(node, w)
                        || node.has_tag_name((w, "rPr"))
                        || node.has_tag_name((w, "drawing"))
                })
    })
}

/// An equation stands beside runs and not in them, so the run ends before it and goes on after it.
fn between_runs(
    math: &str,
    run: Option<Node<'_, '_>>,
    paragraph: Node<'_, '_>,
    w: &str,
) -> Result<String> {
    let prefix = word::prefix(run.unwrap_or(paragraph), w)?;
    let look = run
        .and_then(|run| run.children().find(|n| n.has_tag_name((w, "rPr"))))
        .map_or("", |look| &look.document().input_text()[look.range()]);
    Ok(format!("</{prefix}r>{math}<{prefix}r>{look}"))
}

fn split(
    node: Node<'_, '_>,
    w: &str,
    visible: &str,
    items: Vec<(usize, String)>,
    edits: &mut Edits,
) -> Result<()> {
    let text = node
        .first_child()
        .filter(|n| n.is_text())
        .ok_or(Error::Unrepresentable)?;
    if !node.has_tag_name((w, "t")) || node.last_child() != Some(text) {
        return Err(Error::Unrepresentable);
    }
    let raw = &node.document().input_text()[text.range()];
    if raw.contains('<') {
        return Err(Error::Unrepresentable);
    }
    let decoded = text.text().ok_or(Error::InvalidXml)?;
    let start = decoded.find(visible).ok_or(Error::Unrepresentable)?;
    let mut offset = word::runs::raw_offset(raw, decoded, start).ok_or(Error::Unrepresentable)?;
    let mut prev = 0;
    let mut value = String::new();
    let prefix = word::prefix(node.parent_element().ok_or(Error::InvalidXml)?, w)?;
    let tail = std::iter::once((visible.len(), String::new()));
    for (at, picture) in items.into_iter().chain(tail) {
        let piece = visible.get(prev..at).ok_or(Error::Unrepresentable)?;
        let count = word::runs::raw_offset(&raw[offset..], piece, piece.len())
            .ok_or(Error::Unrepresentable)?;
        let xml = &raw[offset..offset + count];
        value.push_str(&format!(
            r#"<{prefix}t xml:space="preserve">{xml}</{prefix}t>"#
        ));
        value.push_str(&picture);
        if value.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
        offset += count;
        prev = at;
    }
    edits.replace(node.range(), value);
    Ok(())
}
