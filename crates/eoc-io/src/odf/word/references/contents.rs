//! ODF 1.4 Part 3 §8.3: a table of contents keeps its generated entries in its index body.
use super::*;
use crate::odf::DRAW;
use crate::word::order::Entry;

fn list<'a, 'i>(p: Node<'a, 'i>) -> Option<(Node<'a, 'i>, bool)> {
    let body = p
        .parent_element()
        .filter(|n| n.has_tag_name((TEXT, "index-body")))?;
    let list = body
        .parent_element()
        .filter(|n| n.has_tag_name((TEXT, "table-of-content")))?;
    if !p.has_tag_name((TEXT, "p")) {
        return None;
    }
    let mut entries = body
        .children()
        .filter(|n| n.is_element() && !n.has_tag_name((TEXT, "index-title")));
    let first = entries.next() == Some(p);
    entries
        .all(|n| n.has_tag_name((TEXT, "p")))
        .then_some((list, first))
}

fn flag(node: Node<'_, '_>, name: &str, default: bool) -> Result<bool> {
    match node.attribute((TEXT, name)) {
        None => Ok(default),
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

/// Updates leave a list alone in a protected section, or when it is protected and holds drawings.
fn locked(list: Node<'_, '_>) -> Result<bool> {
    if let Some(parent) = list.parent_element()
        && protected(parent)?
    {
        return Ok(true);
    }
    Ok(flag(list, "protected", false)?
        && list
            .descendants()
            .any(|n| n.tag_name().namespace() == Some(DRAW)))
}

/// Whether this is an entry that updates write while its list is protected against editing.
pub(in crate::odf::word) fn generated(p: Node<'_, '_>) -> Result<bool> {
    let Some((list, _)) = list(p) else {
        return Ok(false);
    };
    Ok(flag(list, "protected", false)? && field(list)?.is_some_and(|field| !field.locked))
}

/// The field that stands for a list built from outline levels alone.
fn field(list: Node<'_, '_>) -> Result<Option<BodyField>> {
    let Some(source) = list
        .children()
        .find(|n| n.has_tag_name((TEXT, "table-of-content-source")))
    else {
        return Ok(None);
    };
    if !flag(source, "use-outline-level", true)?
        || flag(source, "use-index-source-styles", false)?
        || !matches!(
            source.attribute((TEXT, "index-scope")),
            None | Some("document")
        )
    {
        return Ok(None);
    }
    let level = match source.attribute((TEXT, "outline-level")) {
        None => 9,
        Some(raw) => raw
            .trim_ascii()
            .parse::<u8>()
            .ok()
            .filter(|n| *n > 0)
            .ok_or(Error::InvalidXml)?
            .min(9),
    };
    Ok(Some(BodyField {
        instruction: format!(r#"TOC \o "1-{level}" \h"#),
        locked: locked(list)?,
        dirty: false,
    }))
}

/// Adds the field to the first entry. Returns whether the paragraph is a later entry.
pub(in crate::odf::word) fn read(
    p: Node<'_, '_>,
    len: usize,
    references: &mut Vec<TextReference>,
    remaining: &mut usize,
) -> Result<bool> {
    let Some((list, first)) = list(p) else {
        return Ok(false);
    };
    let Some(field) = field(list)? else {
        return Ok(false);
    };
    if first {
        charge(
            remaining,
            size_of::<TextReference>() + field.instruction.len(),
        )?;
        references.insert(
            0,
            TextReference {
                bytes: 0..len,
                kind: ReferenceKind::Field(field),
            },
        );
    }
    Ok(!first)
}

pub(in crate::odf::word) fn entry(p: Node<'_, '_>) -> Option<Entry> {
    let (_, first) = list(p)?;
    (!first).then(|| Entry {
        removable: p.descendants().skip(1).all(|n| {
            text::plain(n) || n.has_tag_name((TEXT, "span")) || n.has_tag_name((TEXT, "a"))
        }),
        closing: None,
    })
}

/// The references an entry's own markup has to show. The list around it carries the field.
pub(super) fn inner<'a>(
    p: Node<'_, '_>,
    references: &'a [TextReference],
) -> Result<&'a [TextReference]> {
    let Some((list, true)) = list(p) else {
        return Ok(references);
    };
    let Some(expected) = field(list)? else {
        return Ok(references);
    };
    match references.split_first() {
        Some((
            TextReference {
                bytes,
                kind: ReferenceKind::Field(found),
            },
            rest,
        )) if bytes.start == 0
            && found.code() == expected.code()
            && found.locked == expected.locked =>
        {
            Ok(rest)
        }
        _ => Err(Error::Unrepresentable),
    }
}
