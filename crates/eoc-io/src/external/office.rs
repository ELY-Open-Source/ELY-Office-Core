mod image;
pub(crate) use image::{decode as decode_image_data, encode as encode_image_data};
mod table;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use roxmltree::Node;

use super::{Candidate, ExternalKind, Target};
use crate::odf::{self, CONTENT, DRAW, OFFICE, STYLE, STYLES, TABLE, TEXT, XLINK, image_path};
use crate::xml::{Edits, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

const XML: &str = "http://www.w3.org/XML/1998/namespace";

#[derive(Eq, PartialEq)]
pub(super) struct Anchor {
    occurrence: usize,
    tag: String,
    source: String,
    owner: Option<String>,
}

fn owner<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    if let Some(id) = node.attribute((XML, "id")) {
        return Some(id);
    }
    let parent = node.parent_element()?;
    parent.attribute((XML, "id")).or_else(|| {
        let ns = parent.tag_name().namespace()?;
        parent.attribute((ns, "name"))
    })
}

fn sources<'a, 'i>(
    root: Node<'a, 'i>,
) -> impl Iterator<Item = (Node<'a, 'i>, &'a str, ExternalKind)> {
    root.descendants().filter_map(|node| {
        let href = node.attribute((XLINK, "href"))?;
        let tag = node.tag_name();
        let kind = match (tag.namespace(), tag.name()) {
            (Some(DRAW), "image" | "fill-image")
            | (Some(STYLE), "background-image")
            | (Some(TEXT), "list-level-style-image") => ExternalKind::Image,
            (Some(DRAW), "object" | "object-ole") => ExternalKind::LinkedObject,
            (Some(TABLE), "table-source" | "cell-range-source") => ExternalKind::Workbook,
            (Some(TEXT), "section-source") => ExternalKind::Field,
            _ => return None,
        };
        // Empty paths and fragments denote the same document, not an external resource.
        if href.trim().is_empty()
            || href.trim_start().starts_with(['#', '?'])
            || !matches!(image_path(href), Ok(None))
            || node
                .children()
                .any(|n| n.has_tag_name((OFFICE, "binary-data")))
            || kind == ExternalKind::LinkedObject && node.first_element_child().is_some()
        {
            return None;
        }
        Some((node, href, kind))
    })
}

pub(super) fn read(parts: &Parts, out: &mut Vec<Candidate>) -> Result<()> {
    let mut remaining = MAX_EXPANDED_BYTES;
    for part in [CONTENT, STYLES] {
        if !parts.contains(part) {
            continue;
        }
        let doc = parse(parts.text(part)?)?;
        for (occurrence, (node, href, kind)) in sources(doc.root_element()).enumerate() {
            let name = owner(node);
            Candidate::reserve(
                out,
                &mut remaining,
                &[href.len(), href.len(), part.len(), name.map_or(0, str::len)],
            )?;
            let cache = match kind {
                ExternalKind::Image | ExternalKind::LinkedObject => {
                    image::read(parts, node, remaining)
                }
                ExternalKind::Workbook => table::read(node, remaining),
                ExternalKind::Field => section(node, remaining),
            };
            let cache = match cache {
                Ok(value) => value,
                Err(
                    code @ (Error::Unsupported
                    | Error::Unrepresentable
                    | Error::InvalidXml
                    | Error::InvalidPackage),
                ) => {
                    eprintln!(
                        "stage=external_cache kind={kind:?} index={occurrence} code={code:?}"
                    );
                    None
                }
                Err(code) => return Err(code),
            };
            if let Some(value) = &cache {
                remaining = remaining.checked_sub(value.len()).ok_or(Error::Limit)?;
            }
            out.push(Candidate {
                source: href.into(),
                part: part.into(),
                kind,
                cache,
                target: Target::Office(Anchor {
                    occurrence,
                    tag: node.tag_name().name().into(),
                    source: href.into(),
                    owner: name.map(str::to_owned),
                }),
            });
        }
    }
    Ok(())
}

fn protected(node: Node<'_, '_>) -> bool {
    node.ancestors().any(|n| {
        n.has_attribute((XML, "base"))
            || n.attributes().any(|a| {
                matches!(a.namespace(), Some(TABLE | TEXT | DRAW))
                    && (matches!(a.name(), "protected" | "protect")
                        && !matches!(a.value().trim(), "0" | "false")
                        || a.name() == "protection-key")
            })
    })
}

pub(super) fn write(parts: &mut Parts, part: &str, anchor: &Anchor, value: &[u8]) -> Result<()> {
    if value.len() > MAX_EXPANDED_BYTES {
        return Err(Error::Limit);
    }
    let doc = parse(parts.text(part)?)?;
    let (node, href, kind) = sources(doc.root_element())
        .nth(anchor.occurrence)
        .ok_or(Error::Unrepresentable)?;
    if href != anchor.source
        || node.tag_name().name() != anchor.tag
        || owner(node) != anchor.owner.as_deref()
        || node
            .attribute((XLINK, "type"))
            .is_some_and(|ty| ty != "simple")
        || protected(node)
    {
        return Err(Error::Unrepresentable);
    }
    crate::opc::clean::check_external(href)?;
    let mut edits = Edits::default();
    let mut out = parts.clone();
    match kind {
        ExternalKind::Image | ExternalKind::LinkedObject => {
            image::write(&mut out, node, value, &mut edits)?;
        }
        ExternalKind::Workbook | ExternalKind::Field => {
            let text = str::from_utf8(value).map_err(|_| Error::Unrepresentable)?;
            if kind == ExternalKind::Workbook {
                table::write(node, text, &mut edits)?;
            } else {
                write_section(node, text, &mut edits)?;
            }
        }
    }
    let content = edits.apply(doc.input_text())?;
    parse(&content)?;
    out.set(part, content)?;
    out.entries().try_fold(MAX_EXPANDED_BYTES, |limit, entry| {
        limit.checked_sub(entry.size).ok_or(Error::Limit)
    })?;
    *parts = out;
    Ok(())
}

fn section_parent<'a, 'i>(source: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let parent = source.parent_element().ok_or(Error::Unrepresentable)?;
    if !parent.has_tag_name((TEXT, "section"))
        || parent.first_element_child() != Some(source)
        || source.first_element_child().is_some()
        || parent
            .children()
            .filter(Node::is_element)
            .skip(1)
            .any(|n| !n.has_tag_name((TEXT, "p")) && !n.has_tag_name((TEXT, "h")))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(parent)
}

fn section(source: Node<'_, '_>, limit: usize) -> Result<Option<Arc<[u8]>>> {
    let parent = section_parent(source)?;
    if source.next_sibling_element().is_none() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    for (index, p) in parent
        .children()
        .filter(Node::is_element)
        .skip(1)
        .enumerate()
    {
        if index != 0 {
            if bytes.len() == limit {
                return Err(Error::Limit);
            }
            bytes.push(b'\n');
        }
        let line = odf::read_text(p, limit - bytes.len())?;
        bytes.try_reserve(line.len()).map_err(|_| Error::Limit)?;
        bytes.extend_from_slice(line.as_bytes());
    }
    Ok(Some(bytes.into()))
}

fn write_section(source: Node<'_, '_>, value: &str, edits: &mut Edits) -> Result<()> {
    let parent = section_parent(source)?;
    let mut paragraphs = parent
        .children()
        .filter(Node::is_element)
        .skip(1)
        .peekable();
    let Some(first) = paragraphs.next() else {
        return edits.append(parent, odf::paragraph(value)?);
    };
    if paragraphs.peek().is_none() {
        return odf::set_text(first, value, edits);
    }
    let mut lines = value.split('\n');
    for p in std::iter::once(first).chain(paragraphs) {
        if p.descendants()
            .any(|n| n.has_tag_name((TEXT, "line-break")))
        {
            return Err(Error::Unrepresentable);
        }
        odf::set_text(p, lines.next().ok_or(Error::Unrepresentable)?, edits)?;
    }
    if lines.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}
