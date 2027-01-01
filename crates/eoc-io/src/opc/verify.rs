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
    sheets: BTreeMap<String, String>,
}

fn targets(book: &Opc<'_>) -> Result<Targets> {
    let mut targets = Targets::default();
    let (ns, list, entry, kind) = match book.input.app() {
        DocumentApp::Doc => {
            targets.editable.insert(book.main.into());
            return Ok(targets);
        }
        DocumentApp::Table => {
            targets.editable.insert(book.main.into());
            if let Some(path) = book.single_related(book.main, "sharedStrings")? {
                targets.editable.insert(path);
            }
            (book.class.sheet(), "sheets", "sheet", "worksheet")
        }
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
        if !targets.editable.insert(path.clone()) {
            return Err(Error::Unrepresentable);
        }
        if book.input.app() == DocumentApp::Table {
            targets.sheets.insert(path, id.into());
        }
    }
    if book.input.app() == DocumentApp::Table && targets.sheets.is_empty() {
        return Err(Error::Unrepresentable);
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
            if attr.name() == "id"
                && skip.contains(attr.value())
                && node.has_tag_name((book.class.sheet(), "sheet"))
                && crate::xml::parent(node)
                    .is_some_and(|p| p.has_tag_name((book.class.sheet(), "sheets")))
                && crate::xml::selected(node)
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

fn delta<'a>(
    book: &Opc<'_>,
    other: &Opc<'_>,
    targets: &'a Targets,
    opposite: &Targets,
) -> Result<BTreeMap<&'a str, &'a str>> {
    let mut changed = BTreeMap::new();
    for (path, id) in &targets.sheets {
        if let Some(old) = opposite.sheets.get(path) {
            if id != old {
                return Err(Error::Unrepresentable);
            }
            continue;
        }
        if other.parts.contains(path)
            || book.parts.contains(&relationship::path(path))
            || other
                .links
                .get(book.main)
                .is_some_and(|links| links.contains_key(id))
        {
            return Err(Error::Unrepresentable);
        }
        let body = Blocks::split(book.xml(path)?, List::Rows)?;
        let frame = body.frame();
        let sheet = body.parse(&frame)?;
        let check = |root: Node<'_, '_>| {
            let linked = root.descendants().any(|n| {
                n.attributes()
                    .any(|a| a.namespace() == Some(book.class.rel()))
            });
            if linked || !root.has_tag_name((book.class.sheet(), "worksheet")) {
                return Err(Error::Unrepresentable);
            }
            Ok(())
        };
        check(sheet.root_element())?;
        if body.is_split() {
            body.visit(path, sheet.root_element(), |sheet, first, _| {
                check(sheet)?;
                Ok(first)
            })?;
        }
        changed.insert(path.as_str(), id.as_str());
    }
    Ok(changed)
}

#[derive(Clone, Copy)]
enum Template {
    Keep,
    Convert,
    RemoveOverride,
}

fn types(
    book: &Opc<'_>,
    sheets: &BTreeMap<&str, &str>,
    template: Template,
    media: &BTreeMap<String, &str>,
) -> Result<String> {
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
    let mut defaults = BTreeMap::new();
    let mut declared = BTreeSet::new();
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
            continue;
        }
        if node.has_tag_name((NS, "Default"))
            && let Some(ext) = node.attribute("Extension")
        {
            let kind = node.attribute("ContentType");
            defaults
                .entry(ext.to_ascii_lowercase())
                .and_modify(|old| *old = None)
                .or_insert(kind);
        }
        if node.has_tag_name((NS, "Override"))
            && let Some(path) = node.attribute("PartName").and_then(|s| s.strip_prefix('/'))
            && sheets.contains_key(path)
        {
            if node.attribute("ContentType") != Some(WORKSHEET)
                || !declared.insert(path)
                || node.attributes().len() != 2
                || node.has_children()
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
        }
    }
    if images.len() != media.len() {
        return Err(Error::Unrepresentable);
    }
    for &path in sheets.keys() {
        if !declared.contains(path)
            && path
                .rsplit_once('.')
                .and_then(|(_, ext)| defaults.get(&ext.to_ascii_lowercase()))
                .copied()
                .flatten()
                != Some(WORKSHEET)
        {
            return Err(Error::Unrepresentable);
        }
    }
    edits.apply(doc.input_text())
}

fn relationships(book: &Opc<'_>, sheets: &BTreeMap<&str, &str>) -> Result<String> {
    let ids: BTreeSet<_> = sheets.values().copied().collect();
    let doc = parse(book.xml(&relationship::path(book.main))?)?;
    let mut remove = Edits::default();
    for node in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
    {
        if node.attribute("Id").is_some_and(|id| ids.contains(id)) {
            if node.has_children()
                || node.attributes().any(|a| {
                    a.namespace().is_some()
                        || !matches!(a.name(), "Id" | "Target" | "Type" | "TargetMode")
                })
            {
                return Err(Error::Unrepresentable);
            }
            remove.replace(node.range(), String::new());
        }
    }
    remove.apply(doc.input_text())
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
    let removed = delta(book, &next, &before, &after)?;
    let added = delta(&next, book, &after, &before)?;
    let table = book.input.app() == DocumentApp::Table;
    let pictures = super::picture::changes(book, &next, &before.editable)?;
    let charts = structured::edited(book, &next, &before.editable)?;
    if types(book, &removed, old_template, &BTreeMap::new())?
        != types(&next, &added, new_template, &pictures.media)?
        || (table && relationships(book, &removed)? != relationships(&next, &added)?)
    {
        return Err(Error::Unrepresentable);
    }
    let rel_path = relationship::path(book.main);
    let old_ids = removed.values().copied().collect();
    let new_ids = added.values().copied().collect();
    for path in book.parts.names() {
        if book.parts.unchanged(out, path)
            || path == TYPES
            || (table && path == rel_path)
            || pictures.rels.contains(path)
            || charts.contains(path)
            || removed.contains_key(path)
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
                &old_ids
            } else {
                &deleted_charts
            },
            &old_embeds,
            if path == book.main { deleted } else { &[] },
        ) != references(
            &new,
            &next,
            if path == book.main {
                &new_ids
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
            && !added.contains_key(path)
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

/// `deleted` are the places in the main part that went on purpose, with everything they refer to.
pub(super) fn check(book: &Opc<'_>, out: &Parts, deleted: &[Range<usize>]) -> Result<()> {
    validate(book, out, deleted).map_err(|err| match err {
        Error::Limit | Error::Memory(_) => err,
        _ => Error::Unrepresentable,
    })
}

mod structure;
pub(crate) use structure::check_word_structure;

#[cfg(test)]
mod tests;
