use std::collections::{BTreeMap, BTreeSet};

use eoc_render::ImageFormat;
use roxmltree::{Document, Node};

use super::{Opc, directory, read, single_embed};
use crate::opc::{
    TYPES,
    attach::{append_relationships, relationship_xml},
    declaration, relationship,
};
use crate::xml::parse;
use crate::{DocumentApp, Error, Result};

#[derive(Default)]
pub(in crate::opc) struct Changes {
    pub(in crate::opc) media: BTreeMap<String, &'static str>,
    pub(in crate::opc) rels: BTreeSet<String>,
    additions: BTreeMap<String, BTreeSet<String>>,
}

pub(in crate::opc) fn changes(
    book: &Opc<'_>,
    next: &Opc<'_>,
    editable: &BTreeSet<String>,
) -> Result<Changes> {
    let mut changes = Changes::default();
    if book.input.app() == DocumentApp::Table {
        return Ok(changes);
    }
    let directory = directory(book)?;
    for from in editable {
        let rels = relationship::path(from);
        if !next.parts.contains(&rels) || book.parts.unchanged(next.parts, &rels) {
            continue;
        }
        let doc = parse(next.xml(&rels)?)?;
        let links = next.links.get(from).ok_or(Error::Unrepresentable)?;
        let mut appended = String::new();
        for node in doc
            .root_element()
            .children()
            .filter(|node| node.has_tag_name((relationship::NS, "Relationship")))
        {
            let id = node.attribute("Id").ok_or(Error::Unrepresentable)?;
            if book.links.get(from).is_some_and(|old| old.contains_key(id)) {
                continue;
            }
            let link = links.get(id).ok_or(Error::Unrepresentable)?;
            let path = link.internal(from, next.parts)?;
            if book.input.app() == DocumentApp::Show && link.matches(book.class, "chart") {
                let source = crate::opc::verify::structured::addition(book, next, from, id, &path)?;
                if changes
                    .media
                    .insert(path.clone(), crate::chart::CHART)
                    .is_some()
                    || changes.media.insert(source, crate::chart::BOOK).is_some()
                    || !changes.rels.insert(relationship::path(&path))
                {
                    return Err(Error::Unrepresentable);
                }
                appended.push_str(&relationship_xml(book.class, id, &path, "chart")?);
                continue;
            }
            if !link.matches(book.class, "image")
                || book.parts.contains(&path)
                || next.parts.contains(&relationship::path(&path))
                || path.rsplit_once('/').map(|(dir, _)| dir) != Some(directory)
            {
                return Err(Error::Unrepresentable);
            }
            let image = read(next, from, id)?;
            let format = ImageFormat::detect(image.bytes())?;
            if path.rsplit_once('.').map(|(_, ext)| ext) != Some(format.extension())
                || changes
                    .media
                    .insert(path.clone(), format.media_type())
                    .is_some()
            {
                return Err(Error::Unrepresentable);
            }
            appended.push_str(&relationship_xml(book.class, id, &path, "image")?);
            changes
                .additions
                .entry(from.clone())
                .or_default()
                .insert(id.into());
        }
        let types = parse(next.xml(TYPES)?)?;
        if appended.is_empty()
            || book.parts.unchanged(next.parts, from)
            || declaration(types.root_element(), &rels)?.attribute("ContentType")
                != Some("application/vnd.openxmlformats-package.relationships+xml")
            || append_relationships(book.parts, &rels, appended)? != doc.input_text()
        {
            return Err(Error::Unrepresentable);
        }
        changes.rels.insert(rels);
    }
    Ok(changes)
}

fn anchor<'a>(blip: Node<'a, '_>, book: &Opc<'_>) -> Option<(u32, &'a str)> {
    let class = book.class;
    let fill = blip.parent_element()?;
    let picture = fill.parent_element()?;
    let parent = picture.parent_element()?;
    let p = class.presentation();
    let pic = class.picture();
    let wp = class.word_drawing();
    let (container, props) = match book.input.app() {
        DocumentApp::Show
            if fill.has_tag_name((p, "blipFill"))
                && picture.has_tag_name((p, "pic"))
                && (parent.has_tag_name((p, "spTree")) || parent.has_tag_name((p, "grpSp"))) =>
        {
            let nv = picture
                .children()
                .find(|n| n.has_tag_name((p, "nvPicPr")))?;
            (
                if crate::slides::media::poster(picture, class) {
                    fill
                } else {
                    picture
                },
                nv.children().find(|n| n.has_tag_name((p, "cNvPr")))?,
            )
        }
        DocumentApp::Doc
            if fill.has_tag_name((pic, "blipFill"))
                && picture.has_tag_name((pic, "pic"))
                && parent.has_tag_name((class.drawing(), "graphicData")) =>
        {
            let graphic = parent.parent_element()?;
            let placement = graphic.parent_element()?;
            let drawing = placement.parent_element()?;
            if parent.attribute("uri").is_some_and(|uri| uri != pic)
                || !graphic.has_tag_name((class.drawing(), "graphic"))
                || !(placement.has_tag_name((wp, "inline"))
                    || placement.has_tag_name((wp, "anchor")))
                || !drawing.has_tag_name((class.word(), "drawing"))
            {
                return None;
            }
            (
                drawing,
                placement
                    .children()
                    .find(|n| n.has_tag_name((wp, "docPr")))?,
            )
        }
        _ => return None,
    };
    let target = single_embed(container, blip, class)?;
    Some((props.attribute("id")?.trim().parse().ok()?, target))
}

fn embeds<'a>(
    doc: &'a Document<'_>,
    book: &Opc<'_>,
    from: &str,
) -> Result<BTreeMap<u32, (&'a str, usize)>> {
    let mut references = BTreeMap::new();
    for blip in doc.descendants().filter(|node| {
        node.has_tag_name((book.class.drawing(), "blip")) && crate::xml::selected(*node)
    }) {
        let Some((shape, id)) = anchor(blip, book) else {
            continue;
        };
        if book.related(from, id, "image").is_ok()
            && references.insert(shape, (id, blip.range().start)).is_some()
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(references)
}

impl Changes {
    pub(in crate::opc) fn verified_embeds(
        &self,
        from: &str,
        book: &Opc<'_>,
        next: &Opc<'_>,
        before: &Document<'_>,
        after: &Document<'_>,
    ) -> Result<(BTreeSet<usize>, BTreeSet<usize>)> {
        let old = embeds(before, book, from)?;
        let new = embeds(after, next, from)?;
        let old_ids: BTreeSet<_> = old.values().map(|v| v.0).collect();
        let empty = BTreeSet::new();
        let added = self.additions.get(from).unwrap_or(&empty);
        let mut pending = added.clone();
        for (shape, &(key, _)) in &new {
            if pending.remove(key) {
                continue;
            }
            if old.get(shape).is_some_and(|&(was, _)| was != key) || !old_ids.contains(key) {
                return Err(Error::Unrepresentable);
            }
        }
        if !added.is_empty() {
            let count = |doc: &Document<'_>| {
                doc.descendants()
                    .flat_map(|n| n.attributes())
                    .filter(|a| {
                        a.namespace() == Some(book.class.rel()) && added.contains(a.value())
                    })
                    .count()
            };
            if !pending.is_empty() || count(before) != 0 || count(after) != added.len() {
                return Err(Error::Unrepresentable);
            }
        }
        Ok((
            old.into_values().map(|v| v.1).collect(),
            new.into_values().map(|v| v.1).collect(),
        ))
    }
}
