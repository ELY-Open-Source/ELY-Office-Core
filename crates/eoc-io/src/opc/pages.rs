use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{NS, Opc, TYPES, relationship};
use crate::xml::{Edits, children, parse};
use crate::{DocumentApp, Error, Parts, Result};

mod author;
pub(crate) mod guides;
mod navigation;
mod show;
pub(crate) use author::{converted, write_properties};
pub(crate) use navigation::{read_navigation, read_properties};
pub(crate) use show::{holds, native as show_action};

const SLIDE: &str = "application/vnd.openxmlformats-officedocument.presentationml.slide+xml";
const RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";

struct Page<'a, 'i> {
    node: Node<'a, 'i>,
    rel: &'a str,
    path: String,
}

fn pages<'a, 'i>(book: &Opc<'_>, root: Node<'a, 'i>) -> Result<Vec<Page<'a, 'i>>> {
    let p = book.class.presentation();
    let mut lists = children(root).filter(|n| n.has_tag_name((p, "sldIdLst")));
    let list = lists.next().ok_or(Error::InvalidSlideIndex)?;
    if lists.next().is_some() || list.parent_element() != Some(root) {
        return Err(Error::Unrepresentable);
    }
    let mut ids = BTreeSet::new();
    let mut paths = BTreeSet::new();
    let mut pages = Vec::new();
    for node in root.descendants().filter(Node::is_element) {
        if node.tag_name().namespace() == Some(navigation::P14)
            && (node.tag_name().name() == "sectionLst"
                || node.tag_name().name() == "sldId"
                    && node
                        .ancestors()
                        .any(|a| a.has_tag_name((navigation::P14, "sectionLst"))))
        {
            continue;
        }
        if node.tag_name().name() == "sectionLst"
            || node.tag_name().name() == "sldId" && node.tag_name().namespace() != Some(p)
        {
            return Err(Error::Unrepresentable);
        }
        if !node.has_tag_name((p, "sldId")) {
            continue;
        }
        if node.parent_element() != Some(list) {
            return Err(Error::Unrepresentable);
        }
        let id = node
            .attribute("id")
            .ok_or(Error::InvalidPackage)?
            .parse::<u32>()
            .map_err(|_| Error::InvalidPackage)?;
        let rel = node
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::InvalidPackage)?;
        let path = book.related(book.main, rel, "slide")?;
        if !(256..=2_147_483_647).contains(&id)
            || !ids.insert(id)
            || !paths.insert(path.to_ascii_lowercase())
            || path.ends_with(".rels")
        {
            return Err(Error::InvalidPackage);
        }
        pages.push(Page { node, rel, path });
    }
    Ok(pages)
}

fn update_types(
    book: &Opc<'_>,
    out: &mut Parts,
    pages: &[Page<'_, '_>],
    private: &BTreeSet<String>,
) -> Result<()> {
    let doc = parse(book.xml(TYPES)?)?;
    let mut overrides = BTreeMap::new();
    let mut defaults = BTreeMap::new();
    for node in doc.root_element().children().filter(Node::is_element) {
        if node.has_tag_name((NS, "Override")) {
            let path = node
                .attribute("PartName")
                .and_then(|name| name.strip_prefix('/'))
                .ok_or(Error::InvalidPackage)?;
            if overrides.insert(path.to_ascii_lowercase(), node).is_some() {
                return Err(Error::InvalidPackage);
            }
        } else if node.has_tag_name((NS, "Default")) {
            let ext = node.attribute("Extension").ok_or(Error::InvalidPackage)?;
            if defaults.insert(ext.to_ascii_lowercase(), node).is_some() {
                return Err(Error::InvalidPackage);
            }
        }
    }
    let mut edits = Edits::default();
    let mut changed = false;
    for path in private {
        if let Some(node) = overrides.get(&path.to_ascii_lowercase()) {
            if node.has_children() || node.attributes().len() != 2 || out.contains(path) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
            changed = true;
        }
    }
    for page in pages {
        let slide = parse(book.xml(&page.path)?)?;
        if !slide
            .root_element()
            .has_tag_name((book.class.presentation(), "sld"))
        {
            return Err(Error::InvalidPackage);
        }
        let rels = relationship::path(&page.path);
        for (path, kind) in [(page.path.as_str(), SLIDE), (rels.as_str(), RELS)] {
            let specific = overrides.get(&path.to_ascii_lowercase());
            if !book.parts.contains(path) {
                if specific.is_some() {
                    return Err(Error::InvalidPackage);
                }
                continue;
            }
            let node = specific
                .or_else(|| {
                    let (_, ext) = path.rsplit_once('.')?;
                    defaults.get(&ext.to_ascii_lowercase())
                })
                .ok_or(Error::InvalidPackage)?;
            if node.attribute("ContentType") != Some(kind) {
                return Err(Error::InvalidPackage);
            }
            if specific.is_some() && !out.contains(path) {
                if node.has_children() || node.attributes().len() != 2 {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(node.range(), String::new());
                changed = true;
            }
        }
    }
    if changed {
        out.set(TYPES, edits.apply(doc.input_text())?)?;
    }
    Ok(())
}

fn remove_links(
    book: &Opc<'_>,
    out: &mut Parts,
    root: Node<'_, '_>,
    removed: &BTreeSet<&str>,
) -> Result<()> {
    let rel = book.class.rel();
    for node in root.descendants().filter(Node::is_element) {
        for attr in node.attributes().filter(|a| a.namespace() == Some(rel)) {
            if removed.contains(attr.value())
                && !(attr.name() == "id" && node.has_tag_name((book.class.presentation(), "sldId")))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    let path = relationship::path(book.main);
    let doc = parse(book.xml(&path)?)?;
    let mut edits = Edits::default();
    for node in doc.root_element().children().filter(|n| {
        n.has_tag_name((relationship::NS, "Relationship"))
            && n.attribute("Id").is_some_and(|id| removed.contains(id))
    }) {
        if node.has_children()
            || node.attributes().any(|attr| {
                attr.namespace().is_some()
                    || !matches!(attr.name(), "Id" | "Type" | "Target" | "TargetMode")
            })
        {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), String::new());
    }
    out.set(&path, edits.apply(doc.input_text())?)?;
    for (from, links) in &book.links {
        if !from.is_empty() && !out.contains(from) {
            if out.contains(&relationship::path(from)) {
                return Err(Error::Unrepresentable);
            }
            continue;
        }
        for (id, link) in links {
            if from == book.main && removed.contains(id.as_str()) {
                continue;
            }
            if link.broken_link(from, out) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

pub(crate) fn reorder(parts: &mut Parts, indices: &[usize]) -> Result<()> {
    let book = Opc::open(parts)?;
    if book.input.app() != DocumentApp::Show || book.signed || book.has_macros {
        return Err(Error::Unrepresentable);
    }
    let doc = parse(book.xml(book.main)?)?;
    let root = doc.root_element();
    let original = pages(&book, root)?;
    if indices.is_empty() || indices.len() > original.len() {
        return Err(Error::InvalidSlideIndex);
    }
    let mut keep = vec![false; original.len()];
    for &index in indices {
        let slot = keep.get_mut(index).ok_or(Error::InvalidSlideIndex)?;
        if std::mem::replace(slot, true) {
            return Err(Error::InvalidSlideIndex);
        }
    }
    let mut out = parts.clone();
    let mut edits = Edits::default();
    let mut removed = BTreeSet::new();
    let mut private = BTreeSet::new();
    let mut order = indices.iter();
    for (page, kept) in original.iter().zip(keep) {
        if kept {
            let &index = order.next().ok_or(Error::InvalidSlideIndex)?;
            let target = &original[index];
            if target.node != page.node {
                edits.replace(
                    page.node.range(),
                    doc.input_text()[target.node.range()].into(),
                );
            }
        } else {
            removed.insert(page.rel);
            crate::slides::review::remove_private(&book, &page.path, &mut out, &mut private)?;
            edits.replace(page.node.range(), String::new());
            out.remove(&page.path)?;
            let path = relationship::path(&page.path);
            if out.contains(&path) {
                out.remove(&path)?;
            }
        }
    }
    if !removed.is_empty() {
        remove_links(&book, &mut out, root, &removed)?;
    }
    update_types(&book, &mut out, &original, &private)?;
    out.set(book.main, edits.apply(doc.input_text())?)?;
    let next = Opc::open(&out)?;
    let main = parse(next.xml(next.main)?)?;
    let current = pages(&next, main.root_element())?;
    if current.len() != indices.len() {
        return Err(Error::Unrepresentable);
    }
    for (page, &index) in current.iter().zip(indices) {
        let source = &original[index];
        if page.path != source.path
            || page.rel != source.rel
            || main.input_text()[page.node.range()] != doc.input_text()[source.node.range()]
        {
            return Err(Error::Unrepresentable);
        }
    }
    *parts = out;
    Ok(())
}

#[cfg(test)]
mod tests;
