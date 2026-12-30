use std::collections::BTreeSet;

use roxmltree::{Document, Node};

use crate::opc::{Opc, TYPES, attach, declaration, relationship};
use crate::slides::structured;
use crate::xml::{children, parent, parse, selected};
use crate::{Conformance, DocumentApp, Error, Result, chart};

pub(super) fn is_chart(node: Node<'_, '_>, class: Conformance) -> bool {
    if !node.has_tag_name((chart::namespace(class), "chart")) || !selected(node) {
        return false;
    }
    let a = class.drawing();
    let p = class.presentation();
    let Some(data) = parent(node) else {
        return false;
    };
    if !data.has_tag_name((a, "graphicData"))
        || data.attribute("uri") != Some(chart::namespace(class))
        || children(data).filter(Node::is_element).count() != 1
    {
        return false;
    }
    let Some(graphic) = parent(data) else {
        return false;
    };
    graphic.has_tag_name((a, "graphic"))
        && parent(graphic).is_some_and(|frame| {
            frame.has_tag_name((p, "graphicFrame"))
                && parent(frame).is_some_and(|tree| tree.has_tag_name((p, "spTree")))
        })
}

fn anchor<'a, 'i>(doc: &'a Document<'i>, class: Conformance, id: &str) -> Result<Node<'a, 'i>> {
    let mut links = doc
        .descendants()
        .filter(|node| node.attribute((class.rel(), "id")) == Some(id));
    let node = links.next().ok_or(Error::Unrepresentable)?;
    if !is_chart(node, class) || links.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(node)
}

pub(in crate::opc) fn addition(
    book: &Opc<'_>,
    next: &Opc<'_>,
    owner: &str,
    id: &str,
    path: &str,
) -> Result<String> {
    let (source, link) = chart::workbook(next.parts, path)?;
    let rels = relationship::path(path);
    if book.parts.contains(path)
        || book.parts.contains(&source)
        || book.parts.contains(&rels)
        || next.parts.contains(&relationship::path(&source))
        || path.rsplit_once('/').map(|p| p.0) != Some("ppt/charts")
        || source.rsplit_once('/').map(|p| p.0) != Some("ppt/embeddings")
        || !source.ends_with(".xlsx")
        || !path.ends_with(".xml")
        || attach::append_relationships(
            book.parts,
            &rels,
            attach::relationship_xml(book.class, &link, &source, "package")?,
        )? != next.xml(&rels)?
        || declaration(parse(next.xml(TYPES)?)?.root_element(), &rels)?.attribute("ContentType")
            != Some("application/vnd.openxmlformats-package.relationships+xml")
    {
        return Err(Error::Unrepresentable);
    }
    let doc = parse(next.xml(owner)?)?;
    let chart = anchor(&doc, next.class, id)?;
    structured::verify_chart(None, next, owner, chart)?;
    Ok(source)
}

pub(super) fn edited(
    book: &Opc<'_>,
    next: &Opc<'_>,
    slides: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let mut approved = BTreeSet::new();
    if book.input.app() != DocumentApp::Show {
        return Ok(approved);
    }
    for slide in slides {
        for (id, link) in book.links.get(slide).into_iter().flatten() {
            if link.external || !link.matches(book.class, "chart") {
                continue;
            }
            let Ok(path) = relationship::resolve(slide, &link.target) else {
                continue;
            };
            if !book.parts.contains(&path) {
                continue;
            }
            if book.parts.unchanged(next.parts, &path)
                && book
                    .links
                    .get(&path)
                    .into_iter()
                    .flat_map(|links| links.values())
                    .filter(|rel| !rel.external && rel.matches(book.class, "package"))
                    .filter_map(|rel| relationship::resolve(&path, &rel.target).ok())
                    .all(|source| {
                        !book.parts.contains(&source) || book.parts.unchanged(next.parts, &source)
                    })
            {
                continue;
            }
            let (source, _) = chart::workbook(book.parts, &path)?;
            let old = parse(book.xml(slide)?)?;
            anchor(&old, book.class, id)?;
            let current = parse(next.xml(slide)?)?;
            let node = anchor(&current, next.class, id)?;
            structured::verify_chart(Some(book), next, slide, node)?;
            approved.insert(path);
            approved.insert(source);
        }
    }
    Ok(approved)
}

pub(super) fn changes<'a>(
    book: &Opc<'_>,
    next: &Opc<'_>,
    owner: &str,
    before: &'a Document<'_>,
    after: &'a Document<'_>,
) -> Result<(BTreeSet<&'a str>, BTreeSet<&'a str>)> {
    let mut deleted = BTreeSet::new();
    let mut added = BTreeSet::new();
    if book.input.app() != DocumentApp::Show {
        return Ok((deleted, added));
    }
    let rel = book.class.rel();
    let old: BTreeSet<_> = before
        .descendants()
        .filter_map(|n| n.attribute((rel, "id")))
        .collect();
    let new: BTreeSet<_> = after
        .descendants()
        .filter_map(|n| n.attribute((rel, "id")))
        .collect();
    for &id in old.difference(&new) {
        if book
            .links
            .get(owner)
            .and_then(|links| links.get(id))
            .is_some_and(|link| link.matches(book.class, "chart"))
        {
            let node = anchor(before, book.class, id)?;
            let frame = parent(node)
                .and_then(parent)
                .and_then(parent)
                .ok_or(Error::Unrepresentable)?;
            if !structured::supported(book, owner, frame)? {
                return Err(Error::Unrepresentable);
            }
            deleted.insert(id);
        }
    }
    for &id in new.difference(&old) {
        if next
            .links
            .get(owner)
            .and_then(|links| links.get(id))
            .is_some_and(|link| link.matches(book.class, "chart"))
            && !book
                .links
                .get(owner)
                .is_some_and(|links| links.contains_key(id))
        {
            anchor(after, next.class, id)?;
            added.insert(id);
        }
    }
    Ok((deleted, added))
}
