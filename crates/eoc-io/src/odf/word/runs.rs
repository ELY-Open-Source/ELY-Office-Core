use std::collections::BTreeMap;
use std::ops::Range;

use roxmltree::Node;

use super::{OFFICE, Segment, TEXT, text};
use crate::xml::Edits;
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(super) type Span = (Range<usize>, Range<usize>);

pub(super) fn supported(p: Node<'_, '_>) -> bool {
    let mut styled = false;
    for node in p.descendants().skip(1) {
        if text::plain(node) {
            continue;
        }
        if !node.has_tag_name((TEXT, "span"))
            || !node.attributes().all(|a| {
                a.namespace() == Some(TEXT) && matches!(a.name(), "style-name" | "class-names")
            })
        {
            return false;
        }
        styled = true;
    }
    styled
}

// A tracked change or a named annotation can cover paragraphs without any local marker.
pub(crate) fn restricted(body: Node<'_, '_>) -> Vec<Range<usize>> {
    let xml = body.document().input_text();
    if !xml.contains("change-") && !xml.contains("annotation-end") {
        return Vec::new();
    }
    let mut open = BTreeMap::new();
    let mut spans = Vec::new();
    for node in body.descendants().filter(Node::is_element) {
        let (change, start) = match (node.tag_name().namespace(), node.tag_name().name()) {
            (Some(TEXT), "change-start") => (true, true),
            (Some(TEXT), "change-end") => (true, false),
            (Some(OFFICE), "annotation") => (false, true),
            (Some(OFFICE), "annotation-end") => (false, false),
            _ => continue,
        };
        let attr = if change {
            (TEXT, "change-id")
        } else {
            (OFFICE, "name")
        };
        let key = (change, node.attribute(attr).unwrap_or_default());
        if start {
            open.entry(key).or_insert(node.range().start);
        } else {
            let from = open.remove(&key).unwrap_or(body.range().start);
            spans.push(from..node.range().end);
        }
    }
    for ((change, _), from) in open {
        if change {
            spans.push(from..body.range().end);
        }
    }
    spans.sort_unstable_by_key(|r| r.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for span in spans {
        if let Some(prev) = merged.last_mut()
            && prev.end >= span.start
        {
            prev.end = prev.end.max(span.end);
        } else {
            merged.push(span);
        }
    }
    merged
}

pub(crate) fn intersects(spans: &[Range<usize>], p: Node<'_, '_>) -> bool {
    let bytes = p.range();
    let index = spans.partition_point(|r| r.end <= bytes.start);
    spans.get(index).is_some_and(|r| r.start < bytes.end)
}

// Keep the single-segment restriction for anchored paragraphs, even with repeated text.
pub(super) fn check_single(
    spans: &[Segment<'_, '_>],
    old: &str,
    new: &str,
    ranges: &[Span],
    removed: &Range<usize>,
) -> Result<()> {
    let mut cursor = 0;
    for ((bytes, _), (source, target)) in spans.iter().zip(ranges) {
        let value = new.get(target.clone()).ok_or(Error::Unrepresentable)?;
        if source != bytes
            || target.start != cursor
            || (old.get(source.clone()) != Some(value)
                && (removed.start < source.start || removed.end > source.end))
        {
            return Err(Error::Unrepresentable);
        }
        cursor = target.end;
    }
    if cursor != new.len() || spans.len() != ranges.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

// Raw whitespace can become visible after an adjacent node is removed or replaced.
fn retain(
    node: Node<'_, '_>,
    value: &str,
    target: &Range<usize>,
    length: usize,
    pending: &mut bool,
) -> Result<bool> {
    if !node.is_text() {
        *pending = false;
        return Ok(true);
    }
    let raw = node.text().ok_or(Error::InvalidXml)?;
    let leading = raw.starts_with(text::whitespace) && target.start > 0 && !*pending;
    let trailing = raw.ends_with(text::whitespace) && target.end < length;
    if raw.chars().all(text::whitespace) {
        if (leading && trailing) == value.is_empty() {
            return Ok(false);
        }
        *pending |= !value.is_empty();
    } else {
        if leading != value.starts_with(' ') || trailing != value.ends_with(' ') {
            return Ok(false);
        }
        *pending = trailing;
    }
    Ok(true)
}

fn offset(mut raw: &str, decoded: &str) -> Result<usize> {
    let len = raw.len();
    for ch in decoded.chars() {
        raw = if raw.starts_with('&') {
            raw.split_once(';').ok_or(Error::Unrepresentable)?.1
        } else {
            raw.strip_prefix(ch).ok_or(Error::Unrepresentable)?
        };
    }
    Ok(len - raw.len())
}

fn replace(
    node: Node<'_, '_>,
    before: &str,
    value: &str,
    edits: &mut Edits,
    remaining: &mut usize,
) -> Result<()> {
    let parent = node.parent_element().ok_or(Error::InvalidXml)?;
    let declare = parent.lookup_namespace_uri(Some("text")) != Some(TEXT);
    let mut span = node.range();
    let mut replacement = value;
    if node.is_text() {
        let source = node.document().input_text();
        let raw = &source[span.clone()];
        if raw.contains('<')
            || !source[..span.start].ends_with('>')
            || !source[span.end..].starts_with('<')
            || source[span.end..].starts_with("<![CDATA[")
        {
            if parent.first_child() != Some(node) || parent.last_child() != Some(node) {
                return Err(Error::Unrepresentable);
            }
            let xml = text::content(value, declare)?;
            *remaining = remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
            return edits.set_inner(parent, xml);
        }
        if raw.contains('&')
            && !raw.contains('>')
            && node.text() == Some(before)
            && !before.contains(text::whitespace)
        {
            let (change, inserted) = eoc_model::text_change(before, value);
            let at = |i| offset(raw, &before[..i]).map(|n| span.start + n);
            span = at(change.start)?..at(change.end)?;
            replacement = inserted;
        }
    } else if let Some(suffix) = value.strip_prefix(before) {
        span.start = span.end;
        replacement = suffix;
    }
    let xml = text::content(replacement, declare)?;
    *remaining = remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
    edits.replace(span, xml);
    Ok(())
}

pub(super) fn write(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    ranges: &[Span],
    edits: &mut Edits,
) -> Result<()> {
    let mut mapped = ranges.iter();
    let mut cursor = 0;
    let mut pending = false;
    let mut remaining = MAX_EXPANDED_BYTES;
    let decoded = text::decode(p, old.len(), |node, _, _, bytes| {
        let bytes = bytes.start.min(old.len())..bytes.end.min(old.len());
        let target = if bytes.is_empty() {
            cursor..cursor
        } else {
            let (source, target) = mapped.next().ok_or(Error::Unrepresentable)?;
            if *source != bytes || target.start != cursor {
                return Err(Error::Unrepresentable);
            }
            target.clone()
        };
        let before = old.get(bytes).ok_or(Error::Unrepresentable)?;
        let value = new.get(target.clone()).ok_or(Error::Unrepresentable)?;
        cursor = target.end;
        if before == value && retain(node, value, &target, new.len(), &mut pending)? {
            return Ok(());
        }
        replace(node, before, value, edits, &mut remaining)?;
        if !value.is_empty() {
            pending = false;
        }
        Ok(())
    })?;
    if decoded != old || mapped.next().is_some() || cursor != new.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
