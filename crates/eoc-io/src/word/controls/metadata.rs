use eoc_model::ContentControl;

use super::{Entry, attribute, one};
use crate::xml::{self, Edits};
use crate::{Error, Result};

fn value(text: &str) -> Result<String> {
    Ok(xml::escape(text)?
        .replace('\t', "&#9;")
        .replace('\n', "&#10;"))
}

fn locking(c: &ContentControl) -> Option<&'static str> {
    match (c.lock_content, c.lock_control) {
        (false, false) => None,
        (false, true) => Some("sdtLocked"),
        (true, false) => Some("contentLocked"),
        (true, true) => Some("sdtContentLocked"),
    }
}

fn properties(c: &ContentControl, w: &str, id: Option<i32>) -> Result<String> {
    let mut xml = format!(r#"<w:sdtPr xmlns:w="{w}">"#);
    if let Some(alias) = &c.alias {
        xml.push_str(&format!(r#"<w:alias w:val="{}"/>"#, value(alias)?));
    }
    xml.push_str(&format!(r#"<w:tag w:val="{}"/>"#, value(&c.tag)?));
    if let Some(id) = id {
        xml.push_str(&format!(r#"<w:id w:val="{id}"/>"#));
    }
    if let Some(lock) = locking(c) {
        xml.push_str(&format!(r#"<w:lock w:val="{lock}"/>"#));
    }
    if id.is_some() {
        xml.push_str("<w:richText/>");
    }
    xml.push_str("</w:sdtPr>");
    Ok(xml)
}

pub(super) fn wrap(
    c: &ContentControl,
    w: &str,
    prefix: &str,
    id: i32,
    inner: &str,
) -> Result<String> {
    let pr = properties(c, w, Some(id))?;
    Ok(format!(
        "<{prefix}sdt>{pr}<{prefix}sdtContent>{inner}</{prefix}sdtContent></{prefix}sdt>"
    ))
}

fn order(name: &str) -> u8 {
    match name {
        "rPr" => 0,
        "alias" => 1,
        "tag" => 2,
        "id" => 3,
        "lock" => 4,
        _ => 5,
    }
}

pub(super) fn change(
    entry: &Entry<'_, '_>,
    c: &ContentControl,
    w: &str,
    edits: &mut Edits,
) -> Result<()> {
    if entry.value == *c {
        return Ok(());
    }
    if entry.value.lock_content || entry.value.lock_control {
        return Err(Error::Unrepresentable);
    }
    let Some(pr) = entry.pr else {
        let at = entry
            .node
            .first_element_child()
            .ok_or(Error::InvalidPackage)?
            .range()
            .start;
        edits.replace(at..at, properties(c, w, None)?);
        return Ok(());
    };
    let mut tail = String::new();
    for (name, target) in [
        ("alias", c.alias.as_deref()),
        ("tag", Some(c.tag.as_str())),
        ("lock", locking(c)),
    ] {
        let old = attribute(Some(pr), w, name)?;
        if old == target
            || (name == "tag" && c.tag == entry.value.tag)
            || (name == "lock" && locking(&entry.value) == target)
        {
            continue;
        }
        if let Some(node) = one(pr, w, name)? {
            let attr = node
                .attribute_node((w, "val"))
                .ok_or(Error::InvalidPackage)?;
            if let Some(new) = target {
                edits.replace(attr.range_value(), value(new)?);
            } else if node.attributes().len() == 1 && node.children().all(crate::word::whitespace) {
                edits.replace(node.range(), String::new());
            } else {
                return Err(Error::Unrepresentable);
            }
        } else if let Some(new) = target {
            let fragment = format!(r#"<w:{name} xmlns:w="{w}" w:val="{}"/>"#, value(new)?);
            if let Some(next) = pr
                .children()
                .find(|n| n.is_element() && order(n.tag_name().name()) > order(name))
            {
                let at = next.range().start;
                edits.replace(at..at, fragment);
            } else {
                tail.push_str(&fragment);
            }
        }
    }
    if !tail.is_empty() {
        edits.append(pr, tail)?;
    }
    Ok(())
}

pub(super) fn unwrap(entry: &Entry<'_, '_>, edits: &mut Edits) -> Result<()> {
    let parent = entry.node.parent_element().ok_or(Error::InvalidPackage)?;
    if entry.value.lock_content
        || entry.value.lock_control
        || entry.node.attributes().len() != 0
        || entry.content.attributes().len() != 0
        || entry
            .content
            .namespaces()
            .any(|ns| parent.lookup_namespace_uri(ns.name()) != Some(ns.uri()))
    {
        return Err(Error::Unrepresentable);
    }
    let source = parent.document().input_text();
    let inner = match (entry.content.first_child(), entry.content.last_child()) {
        (Some(a), Some(b)) => &source[a.range().start..b.range().end],
        _ => "",
    };
    edits.replace(entry.node.range(), inner.to_owned());
    Ok(())
}
