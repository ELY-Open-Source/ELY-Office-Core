use std::ops::Range;

use eoc_model::{Model, ObjectId};
use roxmltree::Node;

use super::{Segment, content, prefix, preserves_space, set_text, whitespace, wrapper, xml_space};
use crate::xml::{self, Edits};
use crate::{Error, Result};

pub(super) type Span = (Range<usize>, Range<usize>);

pub(super) fn record(
    model: &mut Model,
    id: ObjectId,
    segments: &[Segment<'_, '_>],
    remaining: &mut usize,
) -> Result<()> {
    if segments.len() < 2 {
        return Ok(());
    }
    let ranges: Vec<_> = segments
        .iter()
        .filter(|s| !s.bytes.is_empty())
        .map(|s| s.bytes.clone())
        .collect();
    if !ranges.is_empty() {
        *remaining = remaining
            .checked_sub(ranges.len() * size_of::<Span>())
            .ok_or(Error::Limit)?;
        model.record_text_runs(id, &ranges)?;
    }
    Ok(())
}

// A paragraph entirely inside a complex field need not contain a field marker itself.
pub(super) fn fields(body: Node<'_, '_>, w: &str) -> Vec<Range<usize>> {
    let mut fields = Vec::new();
    if !body.document().input_text().contains("fldChar") {
        return fields;
    }
    let mut start = 0;
    let mut depth = 0;
    for node in body
        .descendants()
        .filter(|n| n.has_tag_name((w, "fldChar")) && xml::selected(*n))
    {
        match node.attribute((w, "fldCharType")) {
            Some("begin") => {
                if depth == 0 {
                    start = node.range().start;
                }
                depth += 1;
            }
            Some("end") if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    fields.push(start..node.range().end);
                }
            }
            _ => {}
        }
    }
    if depth != 0 {
        fields.push(start..body.range().end);
    }
    fields
}

/// The places where complex fields open and close, each with the number of fields open behind it.
pub(super) fn depths(body: Node<'_, '_>, w: &str) -> Vec<(usize, usize)> {
    let mut depths = Vec::new();
    if !body.document().input_text().contains("fldChar") {
        return depths;
    }
    let mut depth = 0usize;
    for node in body
        .descendants()
        .filter(|n| n.has_tag_name((w, "fldChar")) && xml::selected(*n))
    {
        match node.attribute((w, "fldCharType")) {
            Some("begin") => depth += 1,
            Some("end") => depth = depth.saturating_sub(1),
            _ => continue,
        }
        depths.push((node.range().start, depth));
    }
    depths
}

/// The codes of complex fields, from the start of each field to its result or its end.
pub(super) fn codes(body: Node<'_, '_>, w: &str) -> Vec<Range<usize>> {
    let mut codes = Vec::new();
    if !body.document().input_text().contains("fldChar") {
        return codes;
    }
    let mut open = Vec::new();
    for node in body
        .descendants()
        .filter(|n| n.has_tag_name((w, "fldChar")) && xml::selected(*n))
    {
        let at = node.range();
        match node.attribute((w, "fldCharType")) {
            Some("begin") => open.push(Some(at.start)),
            Some("separate") => {
                if let Some(start) = open.last_mut().and_then(Option::take) {
                    codes.push(start..at.start);
                }
            }
            Some("end") => {
                if let Some(Some(start)) = open.pop() {
                    codes.push(start..at.end);
                }
            }
            _ => {}
        }
    }
    let end = body.range().end;
    codes.extend(open.into_iter().flatten().map(|start| start..end));
    codes
}

fn adjacent(left: Node<'_, '_>, right: Node<'_, '_>, w: &str) -> bool {
    let (Some(a), Some(b)) = (left.parent_element(), right.parent_element()) else {
        return false;
    };
    if !a.has_tag_name((w, "r")) || !b.has_tag_name((w, "r")) {
        return false;
    }
    let gap = |n: Node<'_, '_>| whitespace(n) || super::last_rendered_page_break(n, w);
    let mut following = left.next_siblings().skip(1);
    if a == b {
        return following.take_while(|n| *n != right).all(gap);
    }
    let property = |n: Node<'_, '_>| gap(n) || n.has_tag_name((w, "rPr"));
    a.parent_element() == b.parent_element()
        && following.all(gap)
        && right.prev_siblings().skip(1).all(property)
        && a.next_siblings()
            .skip(1)
            .take_while(|n| *n != b)
            .all(|n| whitespace(n) || (n.has_tag_name((w, "r")) && n.children().all(property)))
}

// Keep the original entity spelling and discarded margins on either side of an edit.
pub(super) fn raw_offset(raw: &str, decoded: &str, byte: usize) -> Option<usize> {
    if raw == decoded {
        return Some(byte);
    }
    let mut offset = 0;
    for ch in decoded.get(..byte)?.chars() {
        let tail = raw.get(offset..)?;
        offset += if tail.starts_with('&') {
            tail.find(';')? + 1
        } else if ch == '\n' && tail.starts_with('\r') {
            1 + usize::from(tail.starts_with("\r\n"))
        } else {
            tail.starts_with(ch).then_some(ch.len_utf8())?
        };
    }
    Some(offset)
}

pub(super) fn patch_text(
    node: Node<'_, '_>,
    old: &str,
    new: &str,
    edits: &mut Edits,
) -> Result<bool> {
    let Some(text) = node.first_child().filter(|n| n.is_text()) else {
        return Ok(false);
    };
    if node.last_child() != Some(text)
        || node.ancestors().any(wrapper)
        || ((new.starts_with(xml_space) || new.ends_with(xml_space)) && !preserves_space(node)?)
    {
        return Ok(false);
    }
    let source = node.document().input_text();
    let raw = &source[text.range()];
    let decoded = text.text().ok_or(Error::InvalidXml)?;
    let (changed, inserted) = eoc_model::text_change(old, new);
    if inserted.contains(['\n', '\t'])
        || raw.contains('<')
        || new.contains("]]>")
        || !source[text.range().end..].starts_with("</")
    {
        return Ok(false);
    }
    let margin = decoded.find(old).ok_or(Error::InvalidXml)?;
    let offset = |at| raw_offset(raw, decoded, margin + at).map(|i| text.range().start + i);
    let (Some(start), Some(end)) = (offset(changed.start), offset(changed.end)) else {
        return Ok(false);
    };
    edits.replace(start..end, xml::escape(inserted)?);
    Ok(true)
}

pub(super) fn replace(
    node: Node<'_, '_>,
    w: &str,
    old: &str,
    new: &str,
    edits: &mut Edits,
) -> Result<()> {
    if node.has_tag_name((w, "t")) {
        if patch_text(node, old, new, edits)? {
            return Ok(());
        }
    } else if let Some((left, right)) = new.split_once(old) {
        let run = node.parent_element().ok_or(Error::InvalidXml)?;
        let name = prefix(run, w)?;
        for (at, extra) in [(node.range().start, left), (node.range().end, right)] {
            if !extra.is_empty() {
                edits.replace(at..at, content(&name, extra)?);
            }
        }
        return Ok(());
    }
    set_text(node, w, new, edits)
}

pub(super) fn write(
    p: Node<'_, '_>,
    w: &str,
    segments: &[Segment<'_, '_>],
    old: &str,
    new: &str,
    ranges: &[Span],
    edits: &mut Edits,
) -> Result<()> {
    if p.descendants().any(|n| {
        n.tag_name().namespace() == Some(w)
            && matches!(
                n.tag_name().name(),
                "ins"
                    | "del"
                    | "moveFrom"
                    | "moveTo"
                    | "rPrChange"
                    | "pPrChange"
                    | "fldSimple"
                    | "instrText"
                    | "delInstrText"
            )
            && xml::selected(n)
    }) {
        return Err(Error::Unrepresentable);
    }
    let mut ranges = ranges.iter();
    let mut cursor = 0;
    let mut previous = None;
    for (i, segment) in segments.iter().enumerate() {
        if segment.bytes.is_empty() {
            continue;
        }
        let (source, target) = ranges.next().ok_or(Error::Unrepresentable)?;
        if source != &segment.bytes || target.start != cursor {
            return Err(Error::Unrepresentable);
        }
        let before = &old[source.clone()];
        let after = new.get(target.clone()).ok_or(Error::Unrepresentable)?;
        cursor = target.end;
        if before == after {
            previous = None;
            continue;
        }
        let run = xml::parent(segment.node).ok_or(Error::InvalidXml)?;
        let parent = xml::parent(run).ok_or(Error::InvalidXml)?;
        if parent != p
            && !super::controls::editable(parent, p, w)?
            && !(parent.has_tag_name((w, "hyperlink")) && xml::parent(parent) == Some(p))
        {
            return Err(Error::Unrepresentable);
        }
        // Letters that stayed on either side show that no edit went over the border of two runs.
        // Text that only went away leaves nothing that could stand on the wrong side.
        let apart = |(old, new): (&str, &str)| {
            old.chars().next_back() == new.chars().next_back()
                || before.chars().next() == after.chars().next()
                || old.starts_with(new) && before.ends_with(after)
        };
        if let Some((first, last)) = previous
            && !apart(last)
            && segments[first..=i]
                .windows(2)
                .any(|pair| !adjacent(pair[0].node, pair[1].node, w))
        {
            return Err(Error::Unrepresentable);
        }
        replace(segment.node, w, before, after, edits)?;
        previous = Some((i, (before, after)));
    }
    if cursor != new.len() || ranges.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
