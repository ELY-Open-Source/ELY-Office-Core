//! ODF 1.3 Part 3 §§7.6.2–7.6.3. A connection is source XML, never a data provider.
use std::ops::Range;

use super::*;

const FORM: &str = "urn:oasis:names:tc:opendocument:xmlns:form:1.0";

pub(super) fn read(node: Node<'_, '_>) -> Result<BodyField> {
    attributes(
        node,
        &[
            (TEXT, "database-name"),
            (TEXT, "table-name"),
            (TEXT, "table-type"),
            (TEXT, "column-name"),
            (STYLE, "data-style-name"),
        ],
    )?;
    key(node, (TEXT, "table-name"))?;
    let name = key(node, (TEXT, "column-name"))?;
    if name.contains('"')
        || !matches!(
            node.attribute((TEXT, "table-type")),
            None | Some("table" | "query" | "command")
        )
    {
        return Err(Error::Unsupported);
    }
    let mut children = node.children().peekable();
    if let Some(resource) = children.next_if(|n| n.has_tag_name((FORM, "connection-resource"))) {
        if node.has_attribute((TEXT, "database-name")) || resource.has_children() {
            return Err(Error::Unsupported);
        }
        attributes(resource, &[(XLINK, "href")])?;
        key(resource, (XLINK, "href"))?;
    }
    if children.any(|n| !n.is_text()) {
        return Err(Error::Unsupported);
    }
    Ok(BodyField {
        instruction: format!(r#"MERGEFIELD "{name}""#),
        locked: false,
        dirty: false,
    })
}

pub(super) fn patch(
    node: Node<'_, '_>,
    field: &BodyField,
    old: Option<&str>,
    new: &str,
    edits: &mut Edits,
) -> Result<()> {
    let Some(FieldCode::Merge(name)) = field.code() else {
        return Err(Error::Unrepresentable);
    };
    if field.locked || field.dirty || name.contains('"') {
        return Err(Error::Unrepresentable);
    }
    let column = node
        .attribute_node((TEXT, "column-name"))
        .ok_or(Error::Unrepresentable)?;
    if column.value() != name {
        edits.replace(column.range_value(), escape(name)?);
    }
    if old != Some(new) {
        if let Some(resource) = node.first_element_child() {
            let end = node.last_child().ok_or(Error::Unrepresentable)?.range().end;
            edits.replace(resource.range().end..end, escape(new)?);
        } else {
            edits.set_inner(node, escape(new)?)?;
        }
    }
    Ok(())
}

fn merge(entry: &TextReference) -> bool {
    matches!(&entry.kind, ReferenceKind::Field(f) if matches!(f.code(), Some(FieldCode::Merge(_))))
}

fn target(
    bytes: &Range<usize>,
    old: &str,
    new: &str,
    mapped: Option<&[runs::Span]>,
) -> Result<Range<usize>> {
    if old == new && mapped.is_none() {
        return Ok(bytes.clone());
    }
    let ranges = mapped.ok_or(Error::Unrepresentable)?;
    let i = ranges.partition_point(|(source, _)| source.end <= bytes.start);
    if !bytes.is_empty() {
        let (from, to) = ranges.get(i).ok_or(Error::Unrepresentable)?;
        if from != bytes {
            return Err(Error::Unrepresentable);
        }
        return Ok(to.clone());
    }
    // The insertion at an empty field is already included in its adjacent mapped run.
    let edge = if i == 0 { 0 } else { ranges[i - 1].1.end };
    Ok(edge..edge)
}

fn plain(node: Node<'_, '_>, value: &str) -> Result<String> {
    let parent = node.parent_element().ok_or(Error::Unrepresentable)?;
    text::content(
        value,
        parent.lookup_namespace_uri(Some("text")) != Some(TEXT),
    )
}

pub(super) fn write(
    p: Node<'_, '_>,
    old: &str,
    new: &str,
    refs: &[TextReference],
    source: &[Source<'_, '_>],
    mapped: Option<&[runs::Span]>,
) -> Result<String> {
    let mut edits = Edits::default();
    let fields = || source.iter().filter(|s| merge(&s.value));
    let mut retained = refs.iter().filter(|r| merge(r)).peekable();
    if let (Some(first), Some(last)) = (fields().next(), fields().next_back())
        && first.value.bytes.start == last.value.bytes.start
        && retained.peek().is_none()
    {
        let bytes = &last.value.bytes;
        if let Some(value) = new
            .strip_prefix(&old[..bytes.start])
            .and_then(|tail| tail.strip_suffix(&old[bytes.end..]))
        {
            // The transaction combines adjacent empty fields at the same byte into one edit.
            let destination = if bytes.is_empty() {
                first.node
            } else {
                last.node
            };
            for field in fields() {
                let xml = if field.node == destination {
                    plain(field.node, value)?
                } else {
                    String::new()
                };
                edits.replace(field.node.range(), xml);
            }
            return edits.apply_node(p);
        }
    }

    let mut removed = Vec::new();
    let mut end = (0, 0);
    let mut other_edits = false;
    for field in fields() {
        let bytes = &field.value.bytes;
        let to = target(bytes, old, new, mapped)?;
        if retained
            .next_if(|r| r.bytes == to && r.kind == field.value.kind)
            .is_some()
        {
            continue;
        }
        if bytes.start < end.0 || to.start < end.1 {
            return Err(Error::Unrepresentable);
        }
        other_edits |= old.get(end.0..bytes.start) != new.get(end.1..to.start);
        end = (bytes.end, to.end);
        removed.try_reserve(1).map_err(|_| Error::Limit)?;
        removed.push((field, to));
    }
    if retained.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    other_edits |= old.get(end.0..) != new.get(end.1..);
    if other_edits {
        runs::write(
            p,
            old,
            new,
            mapped.ok_or(Error::Unrepresentable)?,
            &mut edits,
        )?;
    }
    for (field, to) in removed {
        let node = field.node;
        if field.value.bytes.is_empty() {
            edits.replace(node.range(), String::new());
        } else if other_edits {
            let value = node
                .last_child()
                .filter(Node::is_text)
                .ok_or(Error::Unrepresentable)?;
            if node.children().filter(Node::is_text).count() != 1 {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range().start..value.range().start, String::new());
            edits.replace(value.range().end..node.range().end, String::new());
        } else {
            let value = new.get(to).ok_or(Error::Unrepresentable)?;
            edits.replace(node.range(), plain(node, value)?);
        }
    }
    edits.apply_node(p)
}
