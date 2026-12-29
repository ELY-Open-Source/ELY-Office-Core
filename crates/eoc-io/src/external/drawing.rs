use super::{Candidate, ExternalKind, Target};
use crate::opc::{self, Opc, relationship};
use crate::xml::{self, Edits, parse};
use crate::{Conformance, DocumentApp, Error, Parts, Result};
use roxmltree::Node;
use std::collections::BTreeMap;
use std::sync::Arc;

const VML: &str = "urn:schemas-microsoft-com:vml";
const OFFICE: &str = "urn:schemas-microsoft-com:office:office";
const MC: &str = "http://schemas.openxmlformats.org/markup-compatibility/2006";

#[derive(Eq, PartialEq)]
pub(super) struct Anchor {
    id: String,
    occurrence: usize,
}

struct Picture<'a, 'i> {
    node: Node<'a, 'i>,
    attr: &'static str,
}

fn image(node: Node<'_, '_>, class: Conformance) -> Option<&'static str> {
    if node.has_tag_name((class.drawing(), "blip")) {
        Some("embed")
    } else if node.has_tag_name((VML, "imagedata")) {
        Some("id")
    } else {
        None
    }
}

fn preview<'a, 'i>(node: Node<'a, 'i>, class: Conformance) -> Option<Picture<'a, 'i>> {
    if let Some(attr) = image(node, class) {
        return Some(Picture { node, attr });
    }
    let container = if node.has_tag_name((OFFICE, "OLEObject")) {
        node.parent_element()
            .filter(|p| p.has_tag_name((class.word(), "object")))?
    } else {
        node
    };
    let mut choices = container
        .descendants()
        .filter(|n| n.is_element() && xml::selected(*n))
        .filter_map(|n| image(n, class).map(|attr| Picture { node: n, attr }));
    let first = choices.next()?;
    choices.next().is_none().then_some(first)
}

fn reference<'a>(node: Node<'a, '_>, class: Conformance) -> Option<(&'a str, ExternalKind)> {
    let rel = class.rel();
    if node.has_tag_name((class.drawing(), "blip")) {
        Some((node.attribute((rel, "link"))?, ExternalKind::Image))
    } else if node.has_tag_name((VML, "imagedata")) {
        Some((
            node.attribute((rel, "href"))
                .or_else(|| node.attribute((rel, "id")))?,
            ExternalKind::Image,
        ))
    } else if node.has_tag_name((class.sheet(), "picture")) {
        Some((node.attribute((rel, "id"))?, ExternalKind::Image))
    } else if node.has_tag_name((class.presentation(), "oleObj"))
        || node.has_tag_name((class.sheet(), "oleObject"))
        || node.has_tag_name((OFFICE, "OLEObject"))
    {
        Some((node.attribute((rel, "id"))?, ExternalKind::LinkedObject))
    } else {
        None
    }
}

fn cache_path(book: &Opc<'_>, part: &str, picture: &Picture<'_, '_>) -> Result<Option<String>> {
    let Some(key) = picture.node.attribute((book.class.rel(), picture.attr)) else {
        return Ok(None);
    };
    if book
        .links
        .get(part)
        .and_then(|links| links.get(key))
        .is_some_and(|link| link.external)
    {
        return Ok(None);
    }
    book.related(part, key, "image").map(Some)
}

pub(super) fn read(parts: &Parts, book: &Opc<'_>, out: &mut Vec<Candidate>) -> Result<()> {
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let mut cached = BTreeMap::<String, Arc<[u8]>>::new();
    for (part, links) in &book.links {
        if part.is_empty()
            || !links.values().any(|link| {
                link.external
                    && ["image", "oleObject", "package"]
                        .iter()
                        .any(|kind| link.matches(book.class, kind))
            })
        {
            continue;
        }
        if !parts.contains(part) || !part.ends_with(".xml") && !part.ends_with(".vml") {
            continue;
        }
        let doc = parse(parts.text(part)?)?;
        let mut seen = BTreeMap::new();
        for node in doc
            .descendants()
            .filter(|n| n.is_element() && xml::selected(*n))
        {
            let Some((id, kind)) = reference(node, book.class) else {
                continue;
            };
            let Some(rel) = links.get(id).filter(|link| link.external) else {
                continue;
            };
            if !(rel.matches(book.class, "image") && kind == ExternalKind::Image
                || kind == ExternalKind::LinkedObject
                    && (rel.matches(book.class, "oleObject") || rel.matches(book.class, "package")))
            {
                return Err(Error::InvalidPackage);
            }
            let path = preview(node, book.class)
                .map(|picture| cache_path(book, part, &picture))
                .transpose()?
                .flatten();
            let cache = if let Some(path) = path {
                if let Some(data) = cached.get(&path) {
                    Some(data.clone())
                } else {
                    let data: Arc<[u8]> = Arc::from(parts.bytes(&path)?);
                    cached.insert(path, data.clone());
                    Some(data)
                }
            } else {
                None
            };
            Candidate::reserve(
                out,
                &mut remaining,
                &[rel.target.len(), part.len(), id.len()],
            )?;
            let occurrence = seen.entry(id).or_insert(0usize);
            out.push(Candidate {
                source: rel.target.clone(),
                part: part.clone(),
                kind,
                cache,
                target: Target::Drawing(Anchor {
                    id: id.into(),
                    occurrence: *occurrence,
                }),
            });
            *occurrence += 1;
        }
    }
    Ok(())
}

fn cached_elsewhere(
    book: &Opc<'_>,
    parts: &Parts,
    part: &str,
    key: &str,
    path: &str,
    node: Node<'_, '_>,
) -> Result<bool> {
    let sources = node
        .document()
        .descendants()
        .flat_map(|n| n.attributes())
        .filter(|a| a.namespace() == Some(book.class.rel()) && a.value() == key)
        .count();
    if sources != 1 {
        return Ok(true);
    }
    for (owner, links) in &book.links {
        for (id, rel) in links {
            if rel.external || owner == part && id == key {
                continue;
            }
            let target = rel.target.split('#').next().ok_or(Error::InvalidPackage)?;
            if !target.is_empty() && relationship::resolve(owner, target)? == path {
                return Ok(true);
            }
        }
    }
    if parts.contains(&relationship::path(path)) {
        return Err(Error::Unrepresentable);
    }
    Ok(false)
}

fn attach(
    parts: &mut Parts,
    book: &Opc<'_>,
    part: &str,
    picture: &Picture<'_, '_>,
    value: &[u8],
) -> Result<()> {
    let (kind, ext) = crate::clean::image_type(value)?;
    let rel = book.class.rel();
    let node = picture.node;
    let old = node.attribute_node((rel, picture.attr));
    let types = parse(book.xml(opc::TYPES)?)?;
    if let Some(attr) = old {
        let path = cache_path(book, part, picture)?.ok_or(Error::Unrepresentable)?;
        if !cached_elsewhere(book, parts, part, attr.value(), &path, node)?
            && opc::declaration(types.root_element(), &path)?.attribute("ContentType") == Some(kind)
        {
            return parts.set_bytes(&path, value.to_vec());
        }
    }
    let links = book.links.get(part).ok_or(Error::InvalidPackage)?;
    let (name, rid) = (1..=u16::MAX)
        .find_map(|n| {
            let path = format!("media/external{n}.{ext}");
            let id = format!("rIdExternal{n}");
            (!parts.contains(&path) && !links.contains_key(&id)).then_some((path, id))
        })
        .ok_or(Error::Limit)?;
    let mut edit = Edits::default();
    if let Some(attr) = old {
        edit.replace(attr.range_value(), rid.clone());
    } else {
        let prefix = node.lookup_prefix(rel).ok_or(Error::Unrepresentable)?;
        let pos = node
            .attributes()
            .next_back()
            .ok_or(Error::InvalidXml)?
            .range()
            .end;
        edit.replace(pos..pos, format!(" {prefix}:{}=\"{rid}\"", picture.attr));
    }
    parts.set(part, edit.apply(node.document().input_text())?)?;
    let rels = relationship::path(part);
    let tree = parse(book.xml(&rels)?)?;
    let mut edit = Edits::default();
    edit.append(
        tree.root_element(),
        format!(
            r#"<Relationship xmlns="{}" Id="{rid}" Type="{rel}/image" Target="/{name}"/>"#,
            relationship::NS
        ),
    )?;
    parts.set(&rels, edit.apply(tree.input_text())?)?;
    let mut edit = Edits::default();
    edit.append(types.root_element(), opc::override_xml(&name, kind)?)?;
    parts.set(opc::TYPES, edit.apply(types.input_text())?)?;
    parts.add_bytes(&name, value.to_vec())
}

pub(super) fn write(parts: &mut Parts, part: &str, anchor: &Anchor, value: &[u8]) -> Result<()> {
    let before = parts.clone();
    let book = Opc::open(&before)?;
    let doc = parse(before.text(part)?)?;
    let node = doc
        .descendants()
        .filter(|n| n.is_element() && xml::selected(*n))
        .filter(|n| reference(*n, book.class).is_some_and(|(id, _)| id == anchor.id))
        .nth(anchor.occurrence)
        .ok_or(Error::Unrepresentable)?;
    replace_preview(parts, &book, part, node, value)
}

pub(super) fn replace_preview(
    parts: &mut Parts,
    book: &Opc<'_>,
    part: &str,
    node: Node<'_, '_>,
    value: &[u8],
) -> Result<()> {
    let picture = preview(node, book.class).ok_or(Error::Unrepresentable)?;
    if picture
        .node
        .ancestors()
        .any(|n| n.has_tag_name((MC, "AlternateContent")))
        || (book.input.app() == DocumentApp::Doc
            && (crate::word::diagnostics::protected(book)?
                || node
                    .ancestors()
                    .any(|n| crate::word::diagnostics::locked(n, book.class.word()))))
    {
        return Err(Error::Unrepresentable);
    }
    attach(parts, book, part, &picture, value)
}
