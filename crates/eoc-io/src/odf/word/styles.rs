//! ODF 1.4 Part 3 §§3.15.2–3.15.3 and 16.2. A family and a name identify a style.
pub(in crate::odf) mod fonts;
mod references;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;

use eoc_model::{CharacterStyle, Format, Model, NamedStyle, ObjectId, Style, StyleId, StyleKind};
use roxmltree::Node;

use super::{flow, paragraph, properties, protected, runs, units};
use crate::odf::{self, CONTENT, OFFICE, STYLE, STYLES, SVG, TEXT, text};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use write::{verify, write};

fn kind(node: Node<'_, '_>) -> Option<StyleKind> {
    if !node.has_tag_name((STYLE, "style")) {
        return None;
    }
    match node.attribute((STYLE, "family"))? {
        "paragraph" => Some(StyleKind::Paragraph),
        "text" => Some(StyleKind::Character),
        _ => None,
    }
}

fn family(kind: StyleKind) -> &'static str {
    match kind {
        StyleKind::Paragraph => "paragraph",
        StyleKind::Character => "text",
    }
}

fn raw_name<'a>(
    catalog: &'a Catalog<'_, '_>,
    model: &'a Model,
    id: StyleId,
    kind: StyleKind,
) -> Result<&'a str> {
    let meta = model
        .named_style(id)?
        .filter(|m| m.kind == kind)
        .ok_or(Error::Unrepresentable)?;
    Ok(catalog
        .common
        .get(&meta.key)
        .map_or(meta.key.as_str(), |source| source.raw))
}

fn child<'a, 'i>(parent: Node<'a, 'i>, ns: &str, tag: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut elements = parent.children().filter(|n| n.has_tag_name((ns, tag)));
    let first = elements.next();
    if elements.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    Ok(first)
}

#[derive(Clone, Copy)]
struct Source<'a, 'i> {
    node: Node<'a, 'i>,
    raw: &'a str,
    kind: StyleKind,
}

type Automatic<'a, 'i> = BTreeMap<StyleKind, BTreeMap<&'a str, Option<Node<'a, 'i>>>>;

struct Catalog<'a, 'i> {
    common: BTreeMap<String, Source<'a, 'i>>,
    keys: BTreeMap<StyleKind, BTreeMap<&'a str, String>>,
    automatic: Automatic<'a, 'i>,
    faces: BTreeMap<&'a str, &'a str>,
}

impl<'a, 'i> Catalog<'a, 'i> {
    fn new(root: Node<'a, 'i>, sheet: Option<Node<'a, 'i>>) -> Result<Self> {
        let mut declarations = BTreeMap::new();
        let mut faces = BTreeMap::new();
        if let Some(sheet) = sheet {
            if let Some(collection) = child(sheet, OFFICE, "styles")? {
                for node in collection.children().filter(Node::is_element) {
                    let Some(kind) = kind(node) else { continue };
                    let raw = node
                        .attribute((STYLE, "name"))
                        .filter(|s| !s.trim().is_empty())
                        .ok_or(Error::InvalidPackage)?;
                    if declarations.insert((kind, raw), node).is_some() {
                        return Err(Error::InvalidPackage);
                    }
                }
            }
            if let Some(decls) = child(sheet, OFFICE, "font-face-decls")? {
                for face in decls
                    .children()
                    .filter(|n| n.has_tag_name((STYLE, "font-face")))
                {
                    if let Some(name) = face.attribute((STYLE, "name"))
                        && let Some(value) =
                            face.attribute((SVG, "font-family")).and_then(text::family)
                    {
                        faces.insert(name, value);
                    }
                }
            }
        }
        let mut names: BTreeSet<_> = declarations
            .keys()
            .map(|(_, key)| (*key).to_owned())
            .collect();
        let mut keys = BTreeMap::<StyleKind, BTreeMap<&str, String>>::new();
        let mut common = BTreeMap::new();
        for ((kind, raw), node) in declarations {
            let mut key = raw.to_owned();
            if common.contains_key(raw) {
                key = format!("{}:{raw}", family(kind));
                while !names.insert(key.clone()) {
                    key.insert(0, '_');
                }
            }
            keys.entry(kind).or_default().insert(raw, key.clone());
            common.insert(key, Source { node, raw, kind });
        }
        let mut automatic = Automatic::new();
        for node in root
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
            .flat_map(|n| n.children())
            .filter(Node::is_element)
        {
            if let Some(kind) = kind(node)
                && let Some(name) = node.attribute((STYLE, "name"))
            {
                automatic
                    .entry(kind)
                    .or_default()
                    .entry(name)
                    .and_modify(|old| *old = None)
                    .or_insert(Some(node));
            }
        }
        Ok(Self {
            common,
            keys,
            automatic,
            faces,
        })
    }

    fn key(&self, kind: StyleKind, raw: &str) -> Option<&str> {
        self.keys.get(&kind)?.get(raw).map(String::as_str)
    }

    fn reference(&self, node: Node<'_, '_>, kind: StyleKind) -> Option<&str> {
        let raw = node.attribute((TEXT, "style-name"))?;
        if let Some(local) = self.automatic.get(&kind).and_then(|map| map.get(raw)) {
            let parent = local.as_ref()?.attribute((STYLE, "parent-style-name"))?;
            self.key(kind, parent)
        } else {
            self.key(kind, raw)
        }
    }

    fn parent(&self, source: Source<'_, '_>) -> Result<Option<&str>> {
        source
            .node
            .attribute((STYLE, "parent-style-name"))
            .filter(|s| !s.is_empty())
            .map(|raw| self.key(source.kind, raw).ok_or(Error::InvalidPackage))
            .transpose()
    }

    fn metadata(&self, key: &str, source: Source<'_, '_>) -> Result<(NamedStyle, Format)> {
        let node = source.node;
        let mut name = NamedStyle::new(key, source.kind);
        name.name = node
            .attribute((STYLE, "display-name"))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(source.raw)
            .to_owned();
        if source.kind == StyleKind::Paragraph {
            name.next = node
                .attribute((STYLE, "next-style-name"))
                .and_then(|raw| self.key(source.kind, raw))
                .filter(|next| *next != key)
                .map(str::to_owned);
            name.paragraph.heading_level = node
                .attribute((STYLE, "default-outline-level"))
                .filter(|s| !s.is_empty())
                .map(|raw| raw.parse::<NonZeroU32>().map_err(|_| Error::InvalidPackage))
                .transpose()?;
            if let Some(props) = child(node, STYLE, "paragraph-properties")? {
                name.paragraph.alignment = properties::alignment(props);
                match flow::read_text(props) {
                    Ok(flow) => name.flow = flow,
                    Err(Error::Unsupported) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        let format = child(node, STYLE, "text-properties")?
            .map(|props| self.text_format(props))
            .transpose()?
            .unwrap_or_default();
        Ok((name, format))
    }

    fn text_format(&self, props: Node<'_, '_>) -> Result<Format> {
        let mut format = properties::text_properties(props)?;
        if let Some(face) = props.attribute((STYLE, "font-name"))
            && let Some(family) = self.faces.get(face)
        {
            format.font_family = Some((*family).to_owned());
        }
        Ok(format)
    }

    fn install(&self, model: &mut Model, remaining: &mut usize) -> Result<()> {
        for key in self.common.keys() {
            let mut cursor = key.as_str();
            let mut chain = Vec::new();
            let mut seen = BTreeSet::new();
            let mut parent = loop {
                if let Some(id) = model.style_by_key(cursor) {
                    break Some(id);
                }
                if !seen.insert(cursor) {
                    return Err(Error::InvalidXml);
                }
                if seen.len() > 256 {
                    return Err(Error::Limit);
                }
                let source = *self.common.get(cursor).ok_or(Error::InvalidPackage)?;
                chain.push((cursor, source));
                let Some(next) = self.parent(source)? else {
                    break None;
                };
                cursor = next;
            };
            for (key, source) in chain.into_iter().rev() {
                let (meta, format) = self.metadata(key, source)?;
                let cost = size_of::<NamedStyle>()
                    + size_of::<Style>()
                    + meta.key.len() * 2
                    + meta.name.len()
                    + format.font_family.as_ref().map_or(0, String::len)
                    + format.language.as_ref().map_or(0, String::len)
                    + meta.flow.tabs.len() * size_of::<eoc_model::TabStop>();
                *remaining = remaining.checked_sub(cost).ok_or(Error::Limit)?;
                parent = Some(model.insert_named_style(meta, Style { parent, format })?);
            }
        }
        Ok(())
    }

    fn characters(
        &self,
        p: Node<'_, '_>,
        text: &str,
        model: &Model,
        remaining: &mut usize,
    ) -> Result<Vec<CharacterStyle>> {
        let mut spans: Vec<CharacterStyle> = Vec::new();
        if !self.keys.contains_key(&StyleKind::Character) {
            return Ok(spans);
        }
        let value = text::decode(p, text.len(), |node, _, _, bytes| {
            let range = bytes.start..bytes.end.min(text.len());
            if range.is_empty() {
                return Ok(());
            }
            let Some(key) = node
                .ancestors()
                .skip(1)
                .take_while(|n| *n != p)
                .filter(|n| n.has_tag_name((TEXT, "span")) || n.has_tag_name((TEXT, "a")))
                .find_map(|n| self.reference(n, StyleKind::Character))
            else {
                return Ok(());
            };
            let style = model.style_by_key(key).ok_or(Error::InvalidPackage)?;
            if let Some(last) = spans.last_mut()
                && last.style == style
                && last.bytes.end == range.start
            {
                last.bytes.end = range.end;
            } else {
                *remaining = remaining
                    .checked_sub(size_of::<CharacterStyle>())
                    .ok_or(Error::Limit)?;
                spans.try_reserve(1).map_err(|_| Error::Limit)?;
                spans.push(CharacterStyle {
                    bytes: range,
                    style,
                });
            }
            Ok(())
        })?;
        if value != text {
            return Err(Error::Unrepresentable);
        }
        Ok(spans)
    }
}

pub(super) fn read(
    root: Node<'_, '_>,
    sheet: Option<Node<'_, '_>>,
    paragraphs: &[(Node<'_, '_>, ObjectId)],
    model: &mut Model,
    remaining: &mut usize,
) -> Result<()> {
    let Some(sheet) = sheet else { return Ok(()) };
    let catalog = Catalog::new(root, Some(sheet))?;
    if let Some(styles) = child(sheet, OFFICE, "styles")? {
        let mut defaults = styles.children().filter(|node| {
            node.has_tag_name((STYLE, "default-style"))
                && node.attribute((STYLE, "family")) == Some("paragraph")
        });
        if let Some(default) = defaults.next()
            && let Some(props) = child(default, STYLE, "text-properties")?
        {
            let mut format = catalog.text_format(props)?;
            if let Some(tag) = format.language.take() {
                *remaining = remaining.checked_sub(tag.len()).ok_or(Error::Limit)?;
                model.set_document_language(Some(tag))?;
            }
            if format != Format::default() {
                let size = size_of::<Format>() + format.font_family.as_ref().map_or(0, String::len);
                *remaining = remaining.checked_sub(size).ok_or(Error::Limit)?;
                model.set_document_format(Some(format))?;
            }
        }
        if defaults.next().is_some() {
            return Err(Error::InvalidPackage);
        }
    }
    catalog.install(model, remaining)?;
    for &(p, id) in paragraphs {
        if let Some(key) = catalog.reference(p, StyleKind::Paragraph) {
            model.set_style(
                id,
                Some(model.style_by_key(key).ok_or(Error::InvalidPackage)?),
            )?;
        }
        let spans = catalog.characters(p, paragraph(model, id)?, model, remaining)?;
        if !spans.is_empty() {
            let mut properties = model.paragraph_properties(id)?.clone();
            properties.characters = spans;
            model.set_paragraph_properties(id, properties)?;
        }
    }
    Ok(())
}
