//! ECMA-376-1 §17.16. Preserve the displayed runs and unlink only resolved MERGEFIELDs.
use eoc_model::{FieldCode, Format, StyleId, StyleKind};

use super::*;
use crate::word::{Paragraph, content, prefix, properties, set_text};

pub(super) fn field(entry: &TextReference) -> bool {
    matches!(&entry.kind, ReferenceKind::Field(f) if matches!(f.code(), Some(FieldCode::Merge(_))))
}

fn styles<'a>(
    model: &'a Model,
    id: ObjectId,
    bytes: &Range<usize>,
) -> Result<(Option<&'a Format>, Option<StyleId>)> {
    let formats = model.text_formats(id)?;
    let characters = &model.paragraph_properties(id)?.characters;
    let direct = formats
        .get(formats.partition_point(|r| r.bytes.end <= bytes.start))
        .filter(|r| r.bytes.start < bytes.end);
    let named = characters
        .get(characters.partition_point(|r| r.bytes.end <= bytes.start))
        .filter(|r| r.bytes.start < bytes.end);
    let split = |r: &Range<usize>| r.start > bytes.start || r.end < bytes.end;
    if direct.is_some_and(|r| split(&r.bytes)) || named.is_some_and(|r| split(&r.bytes)) {
        return Err(Error::Unrepresentable);
    }
    Ok((direct.map(|r| &r.format), named.map(|r| r.style)))
}

pub(in crate::word) fn implicit_formats(
    before: &Model,
    source: Option<ObjectId>,
    after: &Model,
    id: ObjectId,
) -> Result<bool> {
    let Some(old) = source else { return Ok(false) };
    if !before
        .paragraph_properties(old)?
        .references
        .iter()
        .any(|r| matches!(r.kind, ReferenceKind::Field(_)))
        || before.paragraph_format(old)? != after.paragraph_format(id)?
        || before.paragraph_properties(old)?.mark != after.paragraph_properties(id)?.mark
        || before.object_style(old)? != after.object_style(id)?
    {
        return Ok(false);
    }
    let original = model_text(before, old)?;
    let new = model_text(after, id)?;
    let single = [(0..original.len(), 0..new.len())];
    let marks: Vec<_> = (before.paragraph_properties(old)?.references.iter())
        .zip(&after.paragraph_properties(id)?.references)
        .filter(|(a, b)| a.kind == b.kind && !matches!(a.kind, ReferenceKind::Bookmark(_)))
        .collect();
    for (from, to) in after.text_edits(id).unwrap_or(&single) {
        let grown = to.len().saturating_sub(from.len());
        // Text typed beside a link has no format, although it continues the run of the link.
        let gap = marks.iter().find_map(|(a, b)| {
            let (a, b) = (&a.bytes, &b.bytes);
            let behind = a.end > from.start
                && a.end <= from.end
                && a.end - from.start + to.start == b.end
                && b.end + grown <= to.end;
            let front = a.start == 0 && from.start == 0 && b.start == grown && grown <= to.end;
            let gap = if behind {
                b.end..b.end + grown
            } else {
                0..grown
            };
            (grown > 0 && (behind || front)).then_some(gap)
        });
        let gap = match gap {
            Some(gap) if matches!(styles(after, id, &gap), Ok((None, None))) => gap,
            _ => to.end..to.end,
        };
        for part in [to.start..gap.start, gap.end..to.end] {
            // A part with several looks got one of its own, which is written like any other.
            if !part.is_empty()
                && !matches!((styles(before, old, from), styles(after, id, &part)), (Ok(a), Ok(b)) if a == b)
            {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

pub(super) fn verify(
    segments: &[Segment<'_, '_>],
    w: &str,
    model: &Model,
    id: ObjectId,
) -> Result<()> {
    for group in segments.chunk_by(|a, b| a.node.parent_element() == b.node.parent_element()) {
        let bytes = group[0].bytes.start..group[group.len() - 1].bytes.end;
        if bytes.is_empty() {
            continue;
        }
        let run = group[0]
            .node
            .parent_element()
            .ok_or(Error::Unrepresentable)?;
        let pr = xml::children(run).find(|n| n.has_tag_name((w, "rPr")));
        let direct = pr
            .map(|n| properties::read_format(n, w))
            .transpose()?
            .unwrap_or_default();
        let key = pr
            .and_then(|n| xml::children(n).find(|s| s.has_tag_name((w, "rStyle"))))
            .and_then(|n| n.attribute((w, "val")))
            .and_then(|name| model.style_by_key(name));
        let character = match key {
            Some(key)
                if model
                    .named_style(key)?
                    .is_some_and(|n| n.kind == StyleKind::Character) =>
            {
                Some(key)
            }
            _ => None,
        };
        let actual = ((direct != Format::default()).then_some(&direct), character);
        if actual != styles(model, id, &bytes)? {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn container(node: Node<'_, '_>, p: Node<'_, '_>, w: &str) -> bool {
    node.ancestors().skip(1).take_while(|n| *n != p).all(|n| {
        n.tag_name().namespace() == Some(w)
            && matches!(n.tag_name().name(), "r" | "fldSimple" | "hyperlink")
    })
}

fn unlink_simple(node: Node<'_, '_>, w: &str, insertion: String, edits: &mut Edits) -> Result<()> {
    let parent = node.parent_element().ok_or(Error::Unrepresentable)?;
    if !node
        .attributes()
        .all(|a| a.namespace() == Some(w) && matches!(a.name(), "instr" | "fldLock" | "dirty"))
        || !node.children().all(|n| {
            whitespace(n)
                || n.tag_name().namespace() == Some(w)
                    && matches!(
                        n.tag_name().name(),
                        "r" | "hyperlink" | "bookmarkStart" | "bookmarkEnd"
                    )
        })
        || node
            .namespaces()
            .any(|ns| parent.lookup_namespace_uri(ns.name()) != Some(ns.uri()))
    {
        return Err(Error::Unrepresentable);
    }
    if let (Some(first), Some(last)) = (node.first_child(), node.last_child()) {
        edits.replace(node.range().start..first.range().start, insertion);
        edits.replace(last.range().end..node.range().end, String::new());
    } else {
        edits.replace(node.range(), insertion);
    }
    Ok(())
}

fn unlink(
    p: Node<'_, '_>,
    w: &str,
    refs: &[TextReference],
    mut insertion: Option<String>,
    edits: &mut Edits,
) -> Result<()> {
    let mut fields = refs.iter().filter(|r| {
        matches!(
            r.kind,
            ReferenceKind::Field(_) | ReferenceKind::IndexEntry(_)
        )
    });
    let mut active = false;
    for n in p
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(w) && xml::selected(*n))
    {
        let simple = n.has_tag_name((w, "fldSimple"));
        let marker = n.has_tag_name((w, "fldChar"));
        if simple || marker && n.attribute((w, "fldCharType")) == Some("begin") {
            let entry = fields.next().ok_or(Error::Unrepresentable)?;
            if !field(entry) {
                continue;
            }
            if !container(n, p, w) || matches!(&entry.kind, ReferenceKind::Field(f) if f.locked) {
                return Err(Error::Unrepresentable);
            }
            if simple {
                unlink_simple(n, w, insertion.take().unwrap_or_default(), edits)?;
                continue;
            }
            active = true;
        }
        if !active || (!marker && !n.has_tag_name((w, "instrText"))) {
            continue;
        }
        let run = n
            .parent_element()
            .filter(|r| r.has_tag_name((w, "r")))
            .ok_or(Error::Unrepresentable)?;
        if !container(n, p, w)
            || !n.attributes().all(|a| {
                if marker {
                    a.namespace() == Some(w)
                        && matches!(a.name(), "fldCharType" | "fldLock" | "dirty")
                } else {
                    (a.namespace(), a.name()) == (Some(crate::word::SPACE.0), "space")
                }
            })
        {
            return Err(Error::Unrepresentable);
        }
        if let Some(xml) = insertion.take() {
            if !n
                .prev_siblings()
                .skip(1)
                .all(|s| whitespace(s) || s.has_tag_name((w, "rPr")))
            {
                return Err(Error::Unrepresentable);
            }
            let at = run.range().start;
            edits.replace(at..at, xml);
        }
        edits.replace(n.range(), String::new());
        if marker && n.attribute((w, "fldCharType")) == Some("end") {
            active = false;
        }
    }
    if active || fields.next().is_some() || insertion.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn insert_empty(
    p: Node<'_, '_>,
    w: &str,
    parsed: &Paragraph<'_, '_>,
    at: usize,
    value: &str,
) -> Result<String> {
    let name = prefix(p, w)?;
    let adjacent = parsed
        .segments
        .iter()
        .find(|s| !s.bytes.is_empty() && (at == 0 || s.bytes.end == at));
    let style = adjacent
        .and_then(|s| s.node.parent_element())
        .and_then(|r| r.children().find(|n| n.has_tag_name((w, "rPr"))))
        .map(|n| &n.document().input_text()[n.range()])
        .unwrap_or_default();
    Ok(format!(
        "<{name}r>{style}{}</{name}r>",
        content(&name, value)?
    ))
}

pub(super) fn write(
    p: Node<'_, '_>,
    w: &str,
    parsed: &Paragraph<'_, '_>,
    current: &[TextReference],
    after: &Model,
    id: ObjectId,
    edits: &mut Edits,
) -> Result<bool> {
    let new = &after.paragraph_properties(id)?.references;
    let bound = !new.iter().any(field);
    if !current
        .iter()
        .filter(|r| !bound || !field(r))
        .map(|r| &r.kind)
        .eq(new.iter().map(|r| &r.kind))
    {
        return if bound {
            Err(Error::Unrepresentable)
        } else {
            Ok(false)
        };
    }
    let old = parsed.text.as_str();
    let text = model_text(after, id)?;
    let mut merges = current.iter().filter(|r| field(r));
    let first = merges.next().ok_or(Error::Unrepresentable)?;
    if bound
        && old != text
        && first.bytes.is_empty()
        && merges.all(|r| r.bytes == first.bytes)
        && let Some(value) = text
            .strip_prefix(&old[..first.bytes.start])
            .and_then(|tail| tail.strip_suffix(&old[first.bytes.end..]))
    {
        let xml = insert_empty(p, w, parsed, first.bytes.start, value)?;
        unlink(p, w, current, Some(xml), edits)?;
        return Ok(true);
    }
    let single = [(0..old.len(), 0..text.len())];
    let mapped = after.text_edits(id);
    if old != text
        && mapped.is_none()
        && parsed
            .segments
            .iter()
            .filter(|s| !s.bytes.is_empty())
            .count()
            != 1
    {
        return if bound {
            Err(Error::Unrepresentable)
        } else {
            Ok(false)
        };
    }
    if bound {
        unlink(p, w, current, None, edits)?;
    }
    if old == text && mapped.is_none() {
        return Ok(true);
    }
    let mut ranges = mapped.unwrap_or(&single).iter();
    let mut cursor = 0;
    for s in parsed.segments.iter().filter(|s| !s.bytes.is_empty()) {
        let (source, target) = ranges.next().ok_or(Error::Unrepresentable)?;
        if source != &s.bytes || target.start != cursor {
            return Err(Error::Unrepresentable);
        }
        let value = text.get(target.clone()).ok_or(Error::Unrepresentable)?;
        cursor = target.end;
        if old.get(source.clone()) != Some(value) {
            if !container(s.node, p, w) {
                return Err(Error::Unrepresentable);
            }
            set_text(s.node, w, value, edits)?;
        }
    }
    if ranges.next().is_some() || cursor != text.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(true)
}
