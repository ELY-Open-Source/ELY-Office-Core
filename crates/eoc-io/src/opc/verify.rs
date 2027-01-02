use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use roxmltree::Node;

use super::{NS, Opc, TYPES, declaration, relationship};
use crate::sheet::WORKSHEET;
use crate::xml::blocks::{Blocks, List};
use crate::xml::{Edits, children, parse};
use crate::{DocumentApp, Error, Input, Parts, Result};

pub(super) mod structured;

#[derive(Default)]
struct Targets {
    editable: BTreeSet<String>,
}

fn targets(book: &Opc<'_>) -> Result<Targets> {
    let mut targets = Targets::default();
    let (ns, list, entry, kind) = match book.input.app() {
        DocumentApp::Doc => {
            targets.editable.insert(book.main.into());
            return Ok(targets);
        }
        DocumentApp::Table => return Err(Error::Unrepresentable),
        DocumentApp::Show => (book.class.presentation(), "sldIdLst", "sldId", "slide"),
    };
    let doc = parse(book.xml(book.main)?)?;
    for node in children(doc.root_element())
        .filter(|n| n.has_tag_name((ns, list)))
        .flat_map(children)
        .filter(|n| n.has_tag_name((ns, entry)))
    {
        let id = node
            .attribute((book.class.rel(), "id"))
            .ok_or(Error::Unrepresentable)?;
        let path = book.related(book.main, id, kind)?;
        if !targets.editable.insert(path) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(targets)
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Reference<'a> {
    namespace: Option<&'a str>,
    element: &'a str,
    attribute: &'a str,
    id: &'a str,
}

fn references<'a>(
    doc: &'a roxmltree::Document<'_>,
    book: &Opc<'_>,
    skip: &BTreeSet<&str>,
    verified_embeds: &BTreeSet<usize>,
    deleted: &[Range<usize>],
) -> Vec<Reference<'a>> {
    let mut refs = Vec::new();
    let kept = |n: &Node<'_, '_>| !deleted.iter().any(|range| range.contains(&n.range().start));
    for node in doc.descendants().filter(|n| n.is_element() && kept(n)) {
        for attr in node
            .attributes()
            .filter(|a| a.namespace() == Some(book.class.rel()))
        {
            if attr.name() == "embed" && verified_embeds.contains(&node.range().start) {
                continue;
            }
            if attr.name() == "id"
                && skip.contains(attr.value())
                && book.input.app() == DocumentApp::Show
                && structured::is_chart(node, book.class)
            {
                continue;
            }
            let p = book.class.presentation();
            if book.input.app() == DocumentApp::Show
                && node.ancestors().any(|n| {
                    n.has_tag_name((p, "sp"))
                        && n.parent_element()
                            .is_some_and(|s| s.has_tag_name((p, "spTree")))
                        && children(n).any(|c| c.has_tag_name((p, "txBody")))
                })
            {
                continue;
            }
            refs.push(Reference {
                namespace: node.tag_name().namespace(),
                element: node.tag_name().name(),
                attribute: attr.name(),
                id: attr.value(),
            });
        }
    }
    refs.sort_unstable();
    refs
}

#[derive(Clone, Copy)]
enum Template {
    Keep,
    Convert,
    RemoveOverride,
}

fn types(book: &Opc<'_>, template: Template, media: &BTreeMap<String, &str>) -> Result<String> {
    let doc = parse(book.xml(TYPES)?)?;
    let root = doc.root_element();
    let mut edits = Edits::default();
    let main = declaration(root, book.main)?;
    match template {
        Template::Keep => {}
        Template::Convert => {
            let attr = main
                .attribute_node("ContentType")
                .ok_or(Error::Unrepresentable)?;
            edits.replace(
                attr.range_value(),
                super::main_type(book.input.app()).into(),
            );
        }
        Template::RemoveOverride => {
            if !main.has_tag_name((NS, "Override"))
                || main.attributes().len() != 2
                || main.has_children()
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(main.range(), String::new());
        }
    }
    let mut images = BTreeSet::new();
    for node in root.children().filter(|n| n.is_element()) {
        if node.has_tag_name((NS, "Override"))
            && let Some(path) = node.attribute("PartName").and_then(|s| s.strip_prefix('/'))
            && let Some(kind) = media.get(path)
        {
            if !images.insert(path)
                || doc.input_text()[node.range()] != super::override_xml(path, kind)?
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
        }
    }
    if images.len() != media.len() {
        return Err(Error::Unrepresentable);
    }
    edits.apply(doc.input_text())
}

fn validate(book: &Opc<'_>, out: &Parts, deleted: &[Range<usize>]) -> Result<()> {
    let next = Opc::open(out)?;
    let mut old_template = Template::Keep;
    let mut new_template = Template::Keep;
    let input = match book.input {
        Input::Template(format) => {
            let doc = parse(book.xml(TYPES)?)?;
            if declaration(doc.root_element(), book.main)?.has_tag_name((NS, "Override")) {
                old_template = Template::Convert;
            } else {
                new_template = Template::RemoveOverride;
            }
            Input::Document(format)
        }
        input => input,
    };
    if next.main != book.main || next.input != input {
        return Err(Error::Unrepresentable);
    }
    let before = targets(book)?;
    let after = targets(&next)?;
    let pictures = super::picture::changes(book, &next, &before.editable)?;
    let charts = structured::edited(book, &next, &before.editable)?;
    if types(book, old_template, &BTreeMap::new())? != types(&next, new_template, &pictures.media)?
    {
        return Err(Error::Unrepresentable);
    }
    let none = BTreeSet::<&str>::new();
    for path in book.parts.names() {
        if book.parts.unchanged(out, path)
            || path == TYPES
            || pictures.rels.contains(path)
            || charts.contains(path)
        {
            continue;
        }
        if !before.editable.contains(path) || !after.editable.contains(path) {
            return Err(Error::Unrepresentable);
        }
        let old_frame = Blocks::split(book.xml(path)?, List::Rows)?.frame();
        let new_frame = Blocks::split(next.xml(path)?, List::Rows)?.frame();
        let old = parse(&old_frame)?;
        let new = parse(&new_frame)?;
        let (old_embeds, new_embeds) = pictures.verified_embeds(path, book, &next, &old, &new)?;
        let (deleted_charts, added_charts) = structured::changes(book, &next, path, &old, &new)?;
        if references(
            &old,
            book,
            if path == book.main {
                &none
            } else {
                &deleted_charts
            },
            &old_embeds,
            if path == book.main { deleted } else { &[] },
        ) != references(
            &new,
            &next,
            if path == book.main {
                &none
            } else {
                &added_charts
            },
            &new_embeds,
            &[],
        ) {
            return Err(Error::Unrepresentable);
        }
    }
    if out.names().any(|path| {
        !book.parts.contains(path)
            && !pictures.media.contains_key(path)
            && !pictures.rels.contains(path)
    }) {
        return Err(Error::Unrepresentable);
    }
    for (from, entries) in &book.links {
        for (id, rel) in entries {
            if next
                .links
                .get(from)
                .is_some_and(|links| links.contains_key(id))
                && rel.broken_link(from, book.parts) != rel.broken_link(from, out)
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

/// Every part of a changed workbook is declared and linked, and no link lost its target.
fn workbook(book: &Opc<'_>, out: &Parts) -> Result<()> {
    let next = Opc::open(out)?;
    if next.main != book.main {
        return Err(Error::Unrepresentable);
    }
    let types = parse(out.text(TYPES)?)?;
    let old_types = parse(book.xml(TYPES)?)?;
    let declared = |root: Node<'_, '_>, path: &str| {
        declaration(root, path).map(|node| node.attribute("ContentType").map(str::to_owned))
    };
    let defaults = |root: Node<'_, '_>| -> Vec<Vec<String>> {
        let nodes = root.children().filter(|n| n.has_tag_name((NS, "Default")));
        nodes
            .map(|n| n.attributes().map(|a| a.value().to_owned()).collect())
            .collect()
    };
    if defaults(types.root_element()) != defaults(old_types.root_element()) {
        return Err(Error::Unrepresentable);
    }
    let mut linked = BTreeSet::new();
    for (from, links) in &next.links {
        for (id, link) in links.iter().filter(|(_, link)| !link.external) {
            let target = link.target.split('#').next().unwrap_or_default();
            if let Ok(path) = relationship::resolve(from, target) {
                linked.insert(path);
            }
            // A link that led nowhere must not find a part that was added for something else.
            let was_broken = book
                .links
                .get(from)
                .and_then(|links| links.get(id))
                .filter(|old| old.target == link.target)
                .is_some_and(|old| old.broken_link(from, book.parts));
            if link.broken_link(from, out) != was_broken {
                return Err(Error::Unrepresentable);
            }
        }
    }
    for path in out.names() {
        if path == TYPES || path.ends_with(".rels") || path.ends_with('/') {
            continue;
        }
        let old = book.parts.contains(path);
        let kind = declared(types.root_element(), path);
        if old && kind != declared(old_types.root_element(), path) && path != book.main
            || !old && (kind?.is_none() || !linked.contains(path))
        {
            return Err(Error::Unrepresentable);
        }
    }
    let doc = parse(out.text(next.main)?)?;
    let mut sheets = BTreeSet::new();
    for (node, kind, path) in crate::sheet::Tabs::read(&next, doc.root_element())?.all {
        if kind.is_none() && declared(types.root_element(), &path)?.as_deref() != Some(WORKSHEET) {
            return Err(Error::Unrepresentable);
        }
        sheets.insert(node.attribute((next.class.rel(), "id")));
    }
    let listed = |id: &String| sheets.contains(&Some(id.as_str()));
    let unlisted = next.links.get(next.main).is_some_and(|links| {
        links
            .iter()
            .any(|(id, link)| link.matches(next.class, "worksheet") && !listed(id))
    });
    if unlisted {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// `deleted` are the places in the main part that went on purpose, with everything they refer to.
pub(super) fn check(book: &Opc<'_>, out: &Parts, deleted: &[Range<usize>]) -> Result<()> {
    let checked = match book.input.app() {
        DocumentApp::Table => workbook(book, out),
        DocumentApp::Doc | DocumentApp::Show => validate(book, out, deleted),
    };
    checked.map_err(|err| match err {
        Error::Limit | Error::Memory(_) => err,
        _ => Error::Unrepresentable,
    })
}

mod structure;
pub(crate) use structure::check_word_structure;

#[cfg(test)]
mod tests;
