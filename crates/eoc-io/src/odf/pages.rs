use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::slides::PRESENTATION;
use super::{
    CONTENT, DRAW, INDEX, OFFICE, STYLE, STYLES, TABLE, TEXT, XLINK, body, image_path, inspect,
    units, verify,
};
use crate::xml::{Edits, decode_uri, parse};
use crate::{DocumentApp, Error, Parts, Result};

mod author;
pub(super) use author::{Names, attribute};
pub(crate) use author::{read_navigation, read_properties, write_layout, write_properties};

#[cfg(test)]
mod tests;

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const SMIL: &str = "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0";

#[derive(Default)]
struct Targets<'a> {
    pages: BTreeMap<&'a str, bool>,
    ids: BTreeMap<&'a str, bool>,
    names: BTreeMap<&'a str, Option<usize>>,
    shows: BTreeSet<&'a str>,
}

fn require(valid: bool) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(Error::Unrepresentable)
    }
}

fn name<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    match (node.tag_name().namespace(), node.tag_name().name()) {
        (Some(DRAW), _) => node.attribute((DRAW, "name")),
        (
            Some(TEXT),
            "section" | "bookmark" | "bookmark-start" | "reference-mark" | "reference-mark-start",
        ) => node.attribute((TEXT, "name")),
        (Some(OFFICE), "annotation") => node.attribute((OFFICE, "name")),
        (Some(TABLE), "table" | "named-expression" | "named-range") => {
            node.attribute((TABLE, "name"))
        }
        _ => None,
    }
}

fn notes_thumbnail(node: Node<'_, '_>) -> bool {
    node.has_tag_name((DRAW, "page-thumbnail"))
        && node.parent_element().is_some_and(|notes| {
            notes.has_tag_name((PRESENTATION, "notes"))
                && notes
                    .parent_element()
                    .is_some_and(|page| page.has_tag_name((DRAW, "page")))
        })
}

fn master_thumbnail(node: Node<'_, '_>) -> bool {
    node.has_tag_name((DRAW, "page-thumbnail"))
        && node.parent_element().is_some_and(|parent| {
            parent.has_tag_name((STYLE, "handout-master"))
                || parent.has_tag_name((PRESENTATION, "notes"))
                    && parent
                        .parent_element()
                        .is_some_and(|n| n.has_tag_name((STYLE, "master-page")))
        })
}

fn check_ranges(page: Node<'_, '_>) -> Result<()> {
    let mut open = BTreeSet::new();
    let mut annotations = BTreeSet::new();
    for node in page.descendants().filter(Node::is_element) {
        match (node.tag_name().namespace(), node.tag_name().name()) {
            (
                Some(TEXT),
                kind @ ("bookmark-start"
                | "reference-mark-start"
                | "bookmark-end"
                | "reference-mark-end"),
            ) => {
                let key = node
                    .attribute((TEXT, "name"))
                    .ok_or(Error::Unrepresentable)?;
                let marker = (kind.starts_with("bookmark"), key);
                if kind.ends_with("-start") {
                    require(open.insert(marker))?;
                } else {
                    require(open.remove(&marker))?;
                }
            }
            (Some(OFFICE), "annotation") => {
                if let Some(key) = node.attribute((OFFICE, "name")) {
                    require(annotations.insert(key))?;
                }
            }
            (Some(OFFICE), "annotation-end") => {
                let key = node
                    .attribute((OFFICE, "name"))
                    .ok_or(Error::Unrepresentable)?;
                require(annotations.remove(key))?;
            }
            _ => {}
        }
    }
    require(open.is_empty())
}

impl<'a> Targets<'a> {
    fn collect(body: Node<'a, '_>, retained: &[bool]) -> Result<Self> {
        let mut targets = Self::default();
        let mut pages = retained.iter();
        let mut skip_until = 0;
        for node in body.document().descendants().filter(Node::is_element) {
            let start = node.range().start;
            if node.has_tag_name((DRAW, "page")) {
                require(node.parent_element() == Some(body))?;
                check_ranges(node)?;
                let keep = *pages.next().ok_or(Error::InvalidSlideIndex)?;
                if !keep {
                    skip_until = node.range().end;
                }
                if let Some(page) = name(node) {
                    require(
                        !page.is_empty()
                            && page.trim() == page
                            && targets.pages.insert(page, keep).is_none(),
                    )?;
                }
            }
            let keep = start >= skip_until;
            let xml = node.attribute((XML, "id"));
            let draw = if node.has_tag_name((DRAW, "glue-point")) {
                None
            } else {
                node.attribute((DRAW, "id"))
            };
            require(xml.zip(draw).is_none_or(|(a, b)| a == b))?;
            let id = xml.or(draw);
            if let Some(key) = id {
                require(
                    !key.is_empty()
                        && !key.contains(char::is_whitespace)
                        && targets.ids.insert(key, keep).is_none(),
                )?;
            }
            for key in [id, name(node)].into_iter().flatten() {
                let slot = targets.names.entry(key).or_insert(Some(start));
                if !keep || *slot != Some(start) {
                    *slot = None;
                }
            }
            if keep && node.has_tag_name((PRESENTATION, "show")) {
                let show = node
                    .attribute((PRESENTATION, "name"))
                    .ok_or(Error::Unrepresentable)?;
                require(
                    !show.trim().is_empty()
                        && targets.shows.insert(show)
                        && node.has_attribute((PRESENTATION, "pages")),
                )?;
            }
        }
        Ok(targets)
    }

    fn named(&self, key: &str) -> Result<()> {
        require(!key.is_empty() && self.names.get(key).is_some_and(Option::is_some))
    }

    fn page(&self, key: &str) -> Result<()> {
        require(self.pages.get(key) == Some(&true))
    }

    fn fragment(&self, part: &str, uri: &str) -> Result<()> {
        let Some((path, fragment)) = uri.split_once('#') else {
            return Ok(());
        };
        let path = path.split('?').next().ok_or(Error::Unrepresentable)?;
        if path.is_empty() {
            if part != CONTENT && part != STYLES {
                return Ok(());
            }
        } else {
            if path.starts_with('/') || path.split('/').next().is_some_and(|s| s.contains(':')) {
                return Ok(());
            }
            let resolved = match part.rsplit_once('/') {
                Some((folder, _)) => image_path(&format!("{folder}/{path}"))?,
                None => image_path(path)?,
            };
            if resolved.as_deref() != Some(CONTENT) {
                return Ok(());
            }
        }
        let mut decoded = Vec::new();
        decode_uri(fragment, &mut decoded)?;
        self.named(std::str::from_utf8(&decoded).map_err(|_| Error::Unrepresentable)?)
    }

    fn timing(&self, value: &str) -> Result<()> {
        for entry in value.split(';').map(str::trim) {
            if let Some((at, _)) = entry
                .rmatch_indices('.')
                .find(|(at, _)| !entry[at + 1..].starts_with(|c: char| c.is_ascii_digit()))
            {
                require(self.ids.get(&entry[..at]) == Some(&true))?;
            }
        }
        Ok(())
    }

    fn check(&self, part: &str, root: Node<'_, '_>, indices: &[usize]) -> Result<Option<Edits>> {
        let local = part == CONTENT;
        let mut thumbnails = None;
        let mut number = 0usize;
        for node in root.descendants().filter(Node::is_element) {
            if local && node.has_tag_name((DRAW, "page")) {
                number += 1;
            }
            for attr in node.attributes() {
                let value = attr.value().trim();
                match (attr.namespace(), attr.name()) {
                    (Some(XML), "base") if !value.is_empty() => return Err(Error::Unrepresentable),
                    (Some(XLINK), "href") | (Some(RDF), "about" | "resource") => {
                        self.fragment(part, value)?;
                    }
                    (Some(PRESENTATION), "start-page") => self.page(value)?,
                    (Some(PRESENTATION), "pages") => {
                        for page in value.split(',') {
                            self.page(page.trim())?;
                        }
                    }
                    (Some(PRESENTATION), "show") => require(self.shows.contains(value))?,
                    (Some(DRAW), "page-number") | (Some(TEXT), "anchor-page-number") => {
                        let slot = value
                            .parse::<usize>()
                            .map_err(|_| Error::Unrepresentable)?
                            .checked_sub(1)
                            .ok_or(Error::Unrepresentable)?;
                        if part == STYLES
                            && attr.namespace() == Some(DRAW)
                            && master_thumbnail(node)
                        {
                            continue;
                        }
                        if local
                            && attr.namespace() == Some(DRAW)
                            && notes_thumbnail(node)
                            && indices.get(number - 1) == Some(&slot)
                        {
                            if number != slot + 1 {
                                thumbnails
                                    .get_or_insert_with(Edits::default)
                                    .replace(attr.range_value(), number.to_string());
                            }
                        } else {
                            require(indices.get(slot) == Some(&slot))?;
                        }
                    }
                    (Some(DRAW), "start-shape" | "end-shape")
                    | (Some(SMIL), "targetElement")
                    | (Some(PRESENTATION), "shape-id")
                        if local =>
                    {
                        require(self.ids.get(value) == Some(&true))?;
                    }
                    (Some(DRAW), "nav-order") if local => {
                        for id in value.split_whitespace() {
                            require(self.ids.get(id) == Some(&true))?;
                        }
                    }
                    (Some(SMIL), "begin" | "end") if local => self.timing(value)?,
                    (Some(DRAW), "copy-of" | "chain-next-name")
                    | (Some(TEXT), "ref-name" | "continue-list" | "change-id")
                        if local =>
                    {
                        self.named(value)?
                    }
                    (Some(OFFICE), "name")
                        if local && node.has_tag_name((OFFICE, "annotation-end")) =>
                    {
                        self.named(value)?
                    }
                    (Some(TEXT), "name")
                        if local
                            && (node.has_tag_name((TEXT, "bookmark-end"))
                                || node.has_tag_name((TEXT, "reference-mark-end"))) =>
                    {
                        self.named(value)?
                    }
                    (
                        _,
                        "ref" | "target" | "idref" | "shape-id" | "targetElement" | "page-id"
                        | "page-name" | "slide-id",
                    ) => {
                        if value.contains('#') {
                            self.fragment(part, value)?;
                        } else if local || self.names.contains_key(value) {
                            self.named(value)?;
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(thumbnails)
    }
}

pub(crate) fn reorder(parts: &mut Parts, indices: &[usize]) -> Result<()> {
    let source = parts.text(CONTENT)?;
    let tree = parse(source)?;
    let presentation = body(tree.root_element(), DocumentApp::Show)?;
    let pages: Vec<_> = units(presentation, DocumentApp::Show).collect();
    if indices.is_empty() || indices.len() > pages.len() {
        return Err(Error::InvalidSlideIndex);
    }
    let mut retained = vec![false; pages.len()];
    for &index in indices {
        let keep = retained.get_mut(index).ok_or(Error::InvalidSlideIndex)?;
        if std::mem::replace(keep, true) {
            return Err(Error::InvalidSlideIndex);
        }
    }
    let targets = Targets::collect(presentation, &retained)?;
    let mut order = indices.iter();
    let mut edits = Edits::default();
    for (slot, page) in pages.iter().enumerate() {
        if retained[slot] {
            let index = *order.next().ok_or(Error::InvalidSlideIndex)?;
            if index != slot {
                edits.replace(page.range(), source[pages[index].range()].to_owned());
            }
        } else {
            edits.replace(page.range(), String::new());
        }
    }
    let content = edits.apply(source)?;
    let thumbnails = targets.check(CONTENT, parse(&content)?.root_element(), indices)?;
    let content = match thumbnails {
        Some(edits) => edits.apply(&content)?,
        None => content,
    };
    for part in parts.names().filter(|path| {
        !matches!(*path, INDEX | CONTENT) && (path.ends_with(".xml") || path.ends_with(".rdf"))
    }) {
        require(
            targets
                .check(part, parse(parts.text(part)?)?.root_element(), indices)?
                .is_none(),
        )?;
    }
    let (input, read_only) = inspect(parts)?;
    if read_only {
        return Err(Error::ReadOnly);
    }
    let mut out = parts.clone();
    out.set(CONTENT, content)?;
    if pages.len() == indices.len() {
        verify::check(parts, &out, DocumentApp::Show)?;
    } else {
        require(inspect(&out)?.0 == input)?;
    }
    *parts = out;
    Ok(())
}
