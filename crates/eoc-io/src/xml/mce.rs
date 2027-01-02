use roxmltree::{Document, Node};

use crate::{Conformance, Error, Result};

pub(crate) const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

fn understood(uri: &str) -> bool {
    uri == MC
        || uri == crate::word::boxes::WPS
        || [Conformance::Transitional, Conformance::Strict]
            .into_iter()
            .any(|c| [c.word(), c.sheet(), c.presentation(), c.drawing(), c.rel()].contains(&uri))
}

fn supports(node: Node<'_, '_>, prefixes: &str) -> Result<bool> {
    let mut supported = true;
    for prefix in prefixes.split_ascii_whitespace() {
        let uri = node
            .lookup_namespace_uri(Some(prefix))
            .ok_or(Error::InvalidXml)?;
        supported &= understood(uri);
    }
    Ok(supported)
}

fn active<'a, 'i>(wrapper: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    wrapper.children().find(|branch| {
        branch.has_tag_name((MC, "Fallback"))
            || (branch.has_tag_name((MC, "Choice"))
                && branch.attribute("Requires").is_some_and(|list| {
                    list.split_ascii_whitespace()
                        .all(|p| branch.lookup_namespace_uri(Some(p)).is_some_and(understood))
                }))
    })
}

fn branch(node: Node<'_, '_>) -> bool {
    node.has_tag_name((MC, "Choice")) || node.has_tag_name((MC, "Fallback"))
}

pub(crate) fn selected(node: Node<'_, '_>) -> bool {
    node.ancestors()
        .filter(|n| branch(*n))
        .all(|n| n.parent_element().and_then(active) == Some(n))
}

pub(crate) fn parent<'a, 'i>(node: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    let mut parent = node.parent_element()?;
    while branch(parent) {
        parent = parent.parent_element()?.parent_element()?;
    }
    Some(parent)
}

pub(crate) fn children<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    let mut cursor = node.children();
    let mut outer = Vec::new();
    std::iter::from_fn(move || {
        loop {
            let Some(next) = cursor.next() else {
                cursor = outer.pop()?;
                continue;
            };
            if !next.has_tag_name((MC, "AlternateContent")) {
                return Some(next);
            }
            if let Some(choice) = active(next) {
                outer.push(std::mem::replace(&mut cursor, choice.children()));
            }
        }
    })
}

fn validate_wrapper(node: Node<'_, '_>) -> Result<()> {
    let mut choice = false;
    let mut fallback = false;
    for n in node.children() {
        if !n.is_element() {
            if n.is_text() && n.text().is_some_and(|t| !t.trim().is_empty()) {
                return Err(Error::InvalidXml);
            }
            continue;
        }
        if fallback {
            return Err(Error::InvalidXml);
        }
        if n.has_tag_name((MC, "Choice")) {
            let list = n
                .attribute("Requires")
                .filter(|s| !s.trim_ascii().is_empty())
                .ok_or(Error::InvalidXml)?;
            supports(n, list)?;
            choice = true;
        } else if n.has_tag_name((MC, "Fallback")) && choice && !n.has_attribute("Requires") {
            fallback = true;
        } else {
            return Err(Error::InvalidXml);
        }
    }
    if !choice {
        return Err(Error::InvalidXml);
    }
    Ok(())
}

pub(super) fn validate(doc: &Document<'_>) -> Result<()> {
    let mut pending = Vec::new();
    let mut current = doc.root().children();
    loop {
        let Some(node) = current.next() else {
            let Some(outer) = pending.pop() else {
                return Ok(());
            };
            current = outer;
            continue;
        };
        if !node.is_element() {
            continue;
        }
        if branch(node) {
            return Err(Error::InvalidXml);
        }
        if let Some(list) = node.attribute((MC, "MustUnderstand"))
            && !supports(node, list)?
        {
            return Err(Error::Unsupported);
        }
        let container = if node.has_tag_name((MC, "AlternateContent")) {
            validate_wrapper(node)?;
            let Some(chosen) = active(node) else { continue };
            if let Some(list) = chosen.attribute((MC, "MustUnderstand"))
                && !supports(chosen, list)?
            {
                return Err(Error::Unsupported);
            }
            chosen
        } else {
            node
        };
        if container.has_children() {
            pending.push(current);
            current = container.children();
        }
    }
}

#[cfg(test)]
mod tests;
