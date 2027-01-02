//! ECMA-376-1 §17.5. Inline controls own a span of the paragraph's visible UTF-8 text.
mod metadata;
mod write;

use eoc_model::{ContentControl, DiagnosticKind, Location, Model, ObjectId};
use roxmltree::Node;

use super::{Segment, sections::one};
use crate::{Error, Result};

pub(super) use write::write;

struct Entry<'a, 'i> {
    node: Node<'a, 'i>,
    content: Node<'a, 'i>,
    pr: Option<Node<'a, 'i>>,
    value: ContentControl,
}

fn attribute<'a>(pr: Option<Node<'a, '_>>, w: &str, key: &str) -> Result<Option<&'a str>> {
    let Some(pr) = pr else { return Ok(None) };
    one(pr, w, key)?
        .map(|n| n.attribute((w, "val")).ok_or(Error::InvalidPackage))
        .transpose()
}

fn lock(pr: Option<Node<'_, '_>>, w: &str) -> Result<(bool, bool)> {
    match attribute(pr, w, "lock")? {
        None | Some("unlocked") => Ok((false, false)),
        Some("sdtLocked") => Ok((false, true)),
        Some("contentLocked") => Ok((true, false)),
        Some("sdtContentLocked") => Ok((true, true)),
        Some(_) => Err(Error::InvalidPackage),
    }
}

pub(super) fn content_locked(node: Node<'_, '_>, w: &str) -> Result<bool> {
    Ok(lock(one(node, w, "sdtPr")?, w)?.0)
}

fn simple_run(run: Node<'_, '_>, w: &str) -> bool {
    if !run.has_tag_name((w, "r")) {
        return false;
    }
    let first = run.first_element_child();
    run.children()
        .all(|n| (Some(n) == first && n.has_tag_name((w, "rPr"))) || super::simple_content(n, w))
}

fn supported(pr: Node<'_, '_>, w: &str) -> Result<bool> {
    let mut kind = None;
    for n in pr.children().filter(Node::is_element) {
        if n.tag_name().namespace() != Some(w) {
            return Ok(false);
        }
        match n.tag_name().name() {
            "rPr" | "alias" | "tag" | "id" | "lock" | "placeholder" | "label" | "tabIndex" => {}
            "richText" | "text" if kind.is_none() => kind = Some(n),
            "temporary" | "showingPlcHdr"
                if !super::sections::on(n.attribute((w, "val")), true)? => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn ordinary(
    node: Node<'_, '_>,
    content: Node<'_, '_>,
    pr: Option<Node<'_, '_>>,
    w: &str,
) -> Result<bool> {
    if !node.children().all(|n| {
        n == content || Some(n) == pr || n.has_tag_name((w, "sdtEndPr")) || super::whitespace(n)
    }) || pr.is_some_and(|p| p.parent_element() != Some(node))
    {
        return Ok(false);
    }
    if let Some(pr) = pr
        && !supported(pr, w)?
    {
        return Ok(false);
    }
    Ok(content
        .children()
        .all(|n| super::whitespace(n) || simple_run(n, w)))
}

pub(super) fn editable(content: Node<'_, '_>, p: Node<'_, '_>, w: &str) -> Result<bool> {
    if !content.has_tag_name((w, "sdtContent")) {
        return Ok(false);
    }
    let Some(node) = content
        .parent_element()
        .filter(|n| n.has_tag_name((w, "sdt")) && n.parent_element() == Some(p))
    else {
        return Ok(false);
    };
    let pr = one(node, w, "sdtPr")?;
    Ok(!lock(pr, w)?.0 && ordinary(node, content, pr, w)?)
}

/// Controls in the text whose kind or content is not understood. They are only kept.
pub(super) fn opaque<'a, 'i>(p: Node<'a, 'i>, w: &str) -> Result<Vec<Node<'a, 'i>>> {
    let mut found = Vec::new();
    for node in p.children().filter(|n| n.has_tag_name((w, "sdt"))) {
        let pr = one(node, w, "sdtPr")?;
        if let Some(content) = one(node, w, "sdtContent")?
            && !ordinary(node, content, pr, w)?
        {
            found.push(node);
        }
    }
    Ok(found)
}

fn entries<'a, 'i>(
    p: Node<'a, 'i>,
    segments: &[Segment<'_, '_>],
    w: &str,
) -> Result<Vec<Entry<'a, 'i>>> {
    let mut found = Vec::new();
    for node in p.children().filter(|n| n.has_tag_name((w, "sdt"))) {
        let pr = one(node, w, "sdtPr")?;
        let Some(content) = one(node, w, "sdtContent")? else {
            continue;
        };
        if !ordinary(node, content, pr, w)? {
            continue;
        }
        let (lock_content, lock_control) = lock(pr, w)?;
        let edge = |at: usize| {
            let count = segments.partition_point(|s| s.node.range().start < at);
            if count == 0 {
                0
            } else {
                segments[count - 1].bytes.end
            }
        };
        let value = ContentControl {
            tag: attribute(pr, w, "tag")?.unwrap_or_default().to_owned(),
            alias: attribute(pr, w, "alias")?.map(str::to_owned),
            bytes: edge(content.range().start)..edge(content.range().end),
            lock_content,
            lock_control,
        };
        found.push(Entry {
            node,
            content,
            pr,
            value,
        });
    }
    Ok(found)
}

pub(super) fn read(
    p: Node<'_, '_>,
    segments: &[Segment<'_, '_>],
    w: &str,
    id: ObjectId,
    model: &mut Model,
) -> Result<()> {
    let found = entries(p, segments, w)?;
    if p.children().any(|node| {
        super::diagnostics::locked(node, w)
            && crate::xml::selected(node)
            && found
                .binary_search_by_key(&node.range().start, |e| e.node.range().start)
                .is_err()
    }) {
        model.report(DiagnosticKind::ProtectedRegion, Location::Object(id))?;
    }
    if !found.is_empty() {
        let mut props = model.paragraph_properties(id)?.clone();
        props.controls = found.into_iter().map(|entry| entry.value).collect();
        model.set_paragraph_properties(id, props)?;
    }
    Ok(())
}
