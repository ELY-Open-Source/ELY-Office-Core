use std::collections::BTreeSet;

use roxmltree::Node;

use super::super::XLINK;
use super::{DRAW, OFFICE, PRESENTATION, STYLE, SVG, TEXT};
use crate::slides::order::Page;
use crate::xml::{Edits, decode_uri};
use crate::{Error, Result};

const XML: &str = "http://www.w3.org/XML/1998/namespace";
const SMIL: &str = "urn:oasis:names:tc:opendocument:xmlns:smil-compatible:1.0";

pub(in crate::odf) struct References {
    reserved: BTreeSet<String>,
    targets: BTreeSet<String>,
    events: BTreeSet<String>,
    next: u32,
}

/// The attributes that name an object or paragraph. PowerPoint writes and reads the older ones.
const NAMES: [&str; 3] = [XML, DRAW, TEXT];

pub(in crate::odf) fn names(node: Node<'_, '_>, namespace: &str) -> bool {
    match namespace {
        XML => true,
        DRAW => !node.has_tag_name((DRAW, "glue-point")),
        TEXT => node.has_tag_name((TEXT, "p")) || node.has_tag_name((TEXT, "h")),
        _ => false,
    }
}

pub(in crate::odf) fn id<'a>(node: Node<'a, '_>) -> Result<Option<&'a str>> {
    let mut found = NAMES
        .into_iter()
        .filter(|ns| names(node, ns))
        .filter_map(|ns| node.attribute((ns, "id")));
    let first = found.next();
    if found.any(|other| Some(other) != first) {
        return Err(Error::Unrepresentable);
    }
    Ok(first)
}

impl References {
    pub(in crate::odf) fn read(body: Node<'_, '_>) -> Result<Self> {
        let mut reserved = BTreeSet::new();
        let mut targets = BTreeSet::new();
        let mut events = BTreeSet::new();
        let mut idrefs = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for node in body.document().descendants().filter(Node::is_element) {
            if let Some(value) = id(node)? {
                if value.is_empty() || !ids.insert(value) {
                    return Err(Error::Unrepresentable);
                }
                reserved.insert(value.to_owned());
            }
            for attr in node.attributes() {
                let value = attr.value();
                match (attr.namespace(), attr.name()) {
                    (Some(DRAW | TEXT | OFFICE), "name") => {
                        reserved.insert(value.to_owned());
                    }
                    (Some(DRAW), "copy-of" | "chain-next-name") => {
                        targets.insert(value.to_owned());
                    }
                    (Some(DRAW), "start-shape" | "end-shape")
                    | (Some(SMIL), "targetElement")
                    | (Some(PRESENTATION), "shape-id") => {
                        idrefs.insert(value.trim());
                    }
                    (Some(DRAW), "nav-order") => {
                        idrefs.extend(value.split_whitespace());
                    }
                    (Some(SMIL), "begin" | "end") => {
                        events.extend(value.split(';').map(|timing| timing.trim().to_owned()));
                    }
                    (Some(XLINK), "href") => {
                        if let Some(("" | "content.xml" | "./content.xml", fragment)) =
                            value.split_once('#')
                        {
                            let mut decoded = Vec::new();
                            decode_uri(fragment, &mut decoded)?;
                            targets.insert(
                                String::from_utf8(decoded).map_err(|_| Error::Unrepresentable)?,
                            );
                        }
                    }
                    (_, "ref" | "idref" | "target" | "shape-id") => {
                        targets.insert(value.trim_start_matches('#').to_owned());
                    }
                    _ => {}
                }
            }
        }
        if !idrefs.is_subset(&ids) {
            return Err(Error::Unrepresentable);
        }
        targets.extend(idrefs.into_iter().map(str::to_owned));
        Ok(Self {
            reserved,
            targets,
            events,
            next: 0,
        })
    }

    pub(in crate::odf) fn referenced(&self, id: &str) -> bool {
        let prefix = format!("{id}.");
        self.targets.contains(id)
            || self
                .events
                .range(prefix.clone()..)
                .next()
                .is_some_and(|event| event.starts_with(&prefix))
    }

    pub(super) fn check(
        &self,
        page: Node<'_, '_>,
        frames: &[(Node<'_, '_>, Node<'_, '_>)],
        order: &Page<'_>,
    ) -> Result<Vec<u64>> {
        self.check_layers(
            page,
            frames,
            &order.deleted,
            order
                .entries
                .iter()
                .map(|entry| (Some(entry.source), entry.copy)),
        )
    }

    pub(super) fn check_layers(
        &self,
        page: Node<'_, '_>,
        frames: &[(Node<'_, '_>, Node<'_, '_>)],
        deleted: &BTreeSet<usize>,
        entries: impl Iterator<Item = (Option<usize>, bool)>,
    ) -> Result<Vec<u64>> {
        for &i in deleted {
            let frame = frames[i].0;
            verify(frame, true)?;
            if [id(frame)?, frame.attribute((DRAW, "name"))]
                .into_iter()
                .flatten()
                .any(|key| self.referenced(key))
            {
                return Err(Error::Unrepresentable);
            }
        }
        let mut count = 0;
        let mut added = false;
        let mut reordered = false;
        let mut previous = None;
        for (source, copy) in entries {
            count += 1;
            added |= copy || source.is_none();
            if let Some(index) = source {
                reordered |= previous.is_some_and(|old| old >= index);
                previous = Some(index);
            }
        }
        if added && page.has_attribute((DRAW, "nav-order")) {
            return Err(Error::Unrepresentable);
        }
        let mut z = Vec::new();
        if !added && !reordered {
            return Ok(z);
        }
        for &(frame, _) in frames {
            if let Some(raw) = frame.attribute((DRAW, "z-index")) {
                let value = raw
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| Error::Unrepresentable)?;
                if z.last().is_some_and(|&previous| previous >= value) {
                    return Err(Error::Unrepresentable);
                }
                z.push(value);
            }
        }
        if !z.is_empty() {
            if z.len() != frames.len() {
                return Err(Error::Unrepresentable);
            }
            while z.len() < count {
                let last = z.last().copied().ok_or(Error::Unrepresentable)?;
                z.push(last.checked_add(1).ok_or(Error::Limit)?);
            }
        }
        Ok(z)
    }

    pub(super) fn copy(&mut self, frame: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        verify(frame, false)?;
        self.copy_anchors(frame, edits)
    }

    pub(super) fn copy_anchors(&mut self, frame: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        let fresh = loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let value = format!("eoc{}", self.next);
            if !self.reserved.contains(&value) && !self.referenced(&value) {
                break value;
            }
        };
        for attr in [(XML, "id"), (DRAW, "id"), (DRAW, "name")] {
            if let Some(value) = frame.attribute_node(attr) {
                edits.replace(value.range_value(), fresh.clone());
            }
        }
        if !frame.has_attribute((XML, "id")) {
            let range = frame.range();
            let source = &frame.document().input_text()[range.clone()];
            let at = range.start
                + source
                    .find([' ', '\t', '\r', '\n', '/', '>'])
                    .ok_or(Error::InvalidXml)?;
            edits.replace(at..at, format!(r#" xml:id="{fresh}""#));
        }
        Ok(())
    }
}

pub(in crate::odf) fn verify(frame: Node<'_, '_>, deleting: bool) -> Result<()> {
    for node in frame.descendants().filter(Node::is_element) {
        if deleting
            && !matches!(
                node.tag_name().namespace(),
                Some(DRAW | TEXT | SVG | OFFICE | PRESENTATION)
            )
        {
            return Err(Error::Unrepresentable);
        }
        for attr in node.attributes() {
            if node == frame
                && matches!(
                    (attr.namespace(), attr.name()),
                    (Some(DRAW), "id" | "name") | (Some(XML), "id")
                )
            {
                continue;
            }
            if node.has_tag_name((DRAW, "image"))
                && attr.namespace() == Some(super::super::LOEXT)
                && attr.name() == "mime-type"
            {
                continue;
            }
            if node.has_tag_name((DRAW, "param"))
                && attr.namespace() == Some(DRAW)
                && attr.name() == "name"
                && node
                    .parent_element()
                    .is_some_and(|parent| Some(parent) == super::media::plugin(frame))
            {
                continue;
            }
            if attr.name().eq_ignore_ascii_case("id")
                || matches!(
                    (attr.namespace(), attr.name()),
                    (Some(TEXT | DRAW | OFFICE), "name")
                )
                || (deleting
                    && !matches!(
                        attr.namespace(),
                        Some(DRAW | TEXT | OFFICE | SVG | STYLE | XLINK | PRESENTATION | XML)
                    ))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}
