//! ODF 1.4 Part 3 §§5.3.1–5.3.6, 19.785–19.786, 19.835 and 19.874.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{ListLevel, Marker, Numbering};
use roxmltree::Node;

use super::levels;
use crate::odf::{OFFICE, STYLE, TABLE, TEXT, XLINK, word};
use crate::{Error, Result};

pub(in crate::odf::word) const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(in crate::odf::word) fn reserved(root: Node<'_, '_>) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    for node in root.descendants().filter(Node::is_element) {
        for attr in node.attributes() {
            match (attr.namespace(), attr.name()) {
                (Some(XML), "id") | (Some(TEXT), "list-id" | "continue-list") => {
                    used.insert(attr.value().to_owned());
                }
                (Some(XLINK), "href") if attr.value().starts_with('#') => {
                    used.insert(attr.value()[1..].to_owned());
                }
                _ => {}
            }
        }
    }
    used
}

pub(in crate::odf::word) fn fresh(used: &mut BTreeSet<String>, next: &mut u32) -> Result<String> {
    loop {
        *next = next.checked_add(1).ok_or(Error::Limit)?;
        let name = format!("EOCList{next}");
        if used.insert(name.clone()) {
            return Ok(name);
        }
    }
}

/// The node and what holds it, up to the next table cell.
fn within<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.ancestors()
        .take_while(|a| !a.has_tag_name((TABLE, "table-cell")))
}

pub(in crate::odf::word) fn outer<'a, 'i>(p: Node<'a, 'i>) -> Option<Node<'a, 'i>> {
    within(p)
        .filter(|a| a.has_tag_name((TEXT, "list")) || a.has_tag_name((TEXT, "numbered-paragraph")))
        .last()
}

pub(in crate::odf) struct Lists<'a> {
    definitions: BTreeMap<&'a str, Option<Arc<[ListLevel]>>>,
    paragraphs: BTreeMap<&'a str, &'a str>,
    instances: BTreeMap<usize, Option<Arc<str>>>,
}

impl<'a> Lists<'a> {
    pub(in crate::odf) fn new(body: Node<'a, '_>, sheet: Option<Node<'a, '_>>) -> Result<Self> {
        let root = body.document().root_element();
        let mut definitions = BTreeMap::new();
        let mut paragraphs = BTreeMap::new();
        let mut instances = BTreeMap::new();
        for source in sheet.into_iter().chain([root]) {
            let mut own = BTreeMap::new();
            for style in source
                .children()
                .filter(|n| {
                    n.has_tag_name((OFFICE, "styles"))
                        || n.has_tag_name((OFFICE, "automatic-styles"))
                })
                .flat_map(|n| n.children())
                .filter(Node::is_element)
            {
                let Some(name) = style.attribute((STYLE, "name")) else {
                    continue;
                };
                if style.has_tag_name((TEXT, "list-style")) {
                    let levels = match levels::read(style) {
                        Ok(value) => Some(value),
                        Err(Error::Unsupported) => None,
                        Err(e) => return Err(e),
                    };
                    own.entry(name).and_modify(|s| *s = None).or_insert(levels);
                } else if style.has_tag_name((STYLE, "style"))
                    && style.attribute((STYLE, "family")) == Some("paragraph")
                    && let Some(list) = style.attribute((STYLE, "list-style-name"))
                {
                    paragraphs.insert(name, list);
                }
            }
            // The text looks for a style in its own part first. Word writes lists into both.
            definitions.extend(own);
        }
        let mut aliases: BTreeMap<&str, Option<Arc<str>>> = BTreeMap::new();
        let mut used = None;
        let mut next = 0;
        let mut previous: Option<(Option<&str>, Arc<str>)> = None;
        let presentation = body.has_tag_name((OFFICE, "presentation"));
        let containers = std::iter::once(body).filter(|_| !presentation).chain(
            body.descendants()
                .take_while(|_| presentation)
                .filter(|n| n.has_tag_name((crate::odf::DRAW, "text-box"))),
        );
        for container in containers {
            if presentation {
                previous = None;
            }
            for item in word::deep_blocks(container)
                .filter(|n| n.has_tag_name((TEXT, "list")) && outer(*n) == Some(*n))
            {
                let style = item.attribute((TEXT, "style-name"));
                let id = item.attribute((XML, "id"));
                let continuing = matches!(
                    item.attribute((TEXT, "continue-numbering")),
                    Some("true" | "1")
                );
                let instance = if let Some(link) = item.attribute((TEXT, "continue-list")) {
                    aliases.get(link).cloned().flatten()
                } else if continuing && previous.as_ref().is_some_and(|(name, _)| *name == style) {
                    previous.as_ref().map(|(_, instance)| Arc::clone(instance))
                } else if let Some(name) = id {
                    Some(Arc::from(name))
                } else {
                    let used = used.get_or_insert_with(|| reserved(root));
                    Some(Arc::from(fresh(used, &mut next)?))
                };
                if let Some(id) = id {
                    aliases
                        .entry(id)
                        .and_modify(|other| *other = None)
                        .or_insert_with(|| instance.clone());
                }
                previous = instance.as_ref().map(|s| (style, Arc::clone(s)));
                instances.insert(item.range().start, instance);
            }
        }
        Ok(Self {
            definitions,
            paragraphs,
            instances,
        })
    }

    pub(in crate::odf) fn read(&self, p: Node<'_, '_>) -> Result<Option<Numbering>> {
        let Some(item) = p.parent_element() else {
            return Ok(None);
        };
        let mut style = item.attribute((TEXT, "style-override"));
        let (instance, depth) = if item.has_tag_name((TEXT, "numbered-paragraph")) {
            let name = item
                .attribute((TEXT, "list-id"))
                .ok_or(Error::Unsupported)?;
            let depth = item
                .attribute((TEXT, "level"))
                .unwrap_or("1")
                .parse::<usize>()
                .map_err(|_| Error::Unsupported)?;
            style = item.attribute((TEXT, "style-name"));
            (name, depth)
        } else if item.has_tag_name((TEXT, "list-item")) {
            if item.children().find(|n| word::is_paragraph(*n)) != Some(p) {
                return Ok(None);
            }
            let mut outer = None;
            let mut depth = 0usize;
            for list in within(item).filter(|n| n.has_tag_name((TEXT, "list"))) {
                depth += 1;
                style = style.or_else(|| list.attribute((TEXT, "style-name")));
                outer = Some(list);
            }
            let root = outer.ok_or(Error::Unsupported)?;
            let instance = self
                .instances
                .get(&root.range().start)
                .and_then(Option::as_deref)
                .ok_or(Error::Unsupported)?;
            (instance, depth)
        } else {
            return Ok(None);
        };
        if item.children().any(|n| n.has_tag_name((TEXT, "number"))) || instance.trim().is_empty() {
            return Err(Error::Unsupported);
        }
        let name = style
            .or_else(|| {
                let paragraph = p.attribute((TEXT, "style-name"))?;
                self.paragraphs.get(paragraph).copied()
            })
            .ok_or(Error::Unsupported)?;
        let levels = self
            .definitions
            .get(name)
            .and_then(Option::as_ref)
            .ok_or(Error::Unsupported)?;
        if depth == 0 || depth > levels.len() {
            return Err(Error::Unsupported);
        }
        let restart = item
            .attribute((TEXT, "start-value"))
            .map(|raw| raw.parse::<u32>().map_err(|_| Error::Unsupported))
            .transpose()?;
        if restart.is_some() && levels[depth - 1].marker == Marker::Bullet {
            return Err(Error::Unsupported);
        }
        Ok(Some(Numbering {
            instance: instance.to_owned(),
            level: (depth - 1) as u8,
            levels: Arc::clone(levels),
            restart,
        }))
    }
}
