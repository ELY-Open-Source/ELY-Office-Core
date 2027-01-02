//! ODF 1.2 Part 1 §14.5, ODF 1.3/1.4 Part 3 §§10.4.6.2 and 14.6.
use std::collections::BTreeSet;

use crate::odf::embedded::{Subdocuments, folder};

use eoc_model::{Equation, Model, Object};
use roxmltree::Node;

use crate::math::{MATHML, read_mathml, read_mathml_node, write_mathml};
use crate::odf::{self, CONTENT, DRAW, INDEX, MANIFEST, SVG, TEXT, XLINK, picture};
use crate::xml::{Edits, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(in crate::odf) const MIME: &str = "application/vnd.oasis.opendocument.formula";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

pub(super) fn present(model: &Model) -> bool {
    model
        .order()
        .iter()
        .any(|&id| matches!(model.object(id), Ok(Object::Equation(_))))
}

pub(super) fn has_object(frame: Node<'_, '_>) -> bool {
    frame.children().any(|n| n.has_tag_name((DRAW, "object")))
}

fn space(node: Node<'_, '_>) -> bool {
    node.is_text() && node.text().is_some_and(|s| s.trim_ascii().is_empty())
}

fn container<'a, 'i>(frame: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let object = frame
        .children()
        .find(|n| n.has_tag_name((DRAW, "object")))
        .ok_or(Error::Unsupported)?;
    if object.ancestors().any(|n| n.has_attribute((XML, "base")))
        || frame.has_attribute((DRAW, "copy-of"))
        || !frame.children().all(|n| {
            n == object
                || space(n)
                || n.has_tag_name((SVG, "title"))
                || n.has_tag_name((SVG, "desc"))
                || n.has_tag_name((DRAW, "image"))
        })
        || !object.attributes().all(|a| {
            matches!(
                (a.namespace(), a.name(), a.value()),
                (Some(XLINK), "href", _)
                    | (Some(XLINK), "type", "simple")
                    | (Some(XLINK), "show", "embed")
                    | (Some(XLINK), "actuate", "onLoad" | "onRequest")
                    | (Some(XML), "id", _)
            )
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(object)
}

fn inline<'a, 'i>(object: Node<'a, 'i>) -> Result<Node<'a, 'i>> {
    let math = object.first_element_child().ok_or(Error::Unsupported)?;
    if !math.has_tag_name((MATHML, "math")) || !object.children().all(|n| n == math || space(n)) {
        return Err(Error::Unsupported);
    }
    Ok(math)
}

pub(super) struct Reader<'a> {
    parts: &'a Parts,
    embedded: Subdocuments<'a>,
}

impl<'a> Reader<'a> {
    pub(super) fn new(parts: &'a Parts) -> Self {
        Self {
            parts,
            embedded: Subdocuments::new(parts),
        }
    }

    fn value(&mut self, frame: Node<'_, '_>, remaining: &mut usize) -> Result<Equation> {
        let object = container(frame)?;
        let value = if let Some(href) = object.attribute((XLINK, "href")) {
            if !object.children().all(space) {
                return Err(Error::Unsupported);
            }
            let path = self
                .embedded
                .linked(href, MIME)?
                .ok_or(Error::Unsupported)?;
            let data = self.parts.text(&path)?;
            *remaining = remaining.checked_sub(data.len()).ok_or(Error::Limit)?;
            read_mathml(data)?
        } else {
            let math = inline(object)?;
            *remaining = remaining
                .checked_sub(math.range().len())
                .ok_or(Error::Limit)?;
            read_mathml_node(math)?
        };
        fn nodes(eq: &Equation) -> usize {
            1 + eq.children().map(nodes).sum::<usize>()
        }
        let cost = size_of::<Object>() + nodes(&value) * size_of::<Equation>();
        *remaining = remaining.checked_sub(cost).ok_or(Error::Limit)?;
        Ok(value)
    }

    pub(super) fn read(
        &mut self,
        frame: Node<'_, '_>,
        remaining: &mut usize,
    ) -> Result<Option<Equation>> {
        match self.value(frame, remaining) {
            Ok(eq) => Ok(Some(eq)),
            Err(Error::Unsupported) => Ok(None),
            Err(other) => Err(other),
        }
    }
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn patch(
    source: Node<'_, '_>,
    old: Node<'_, '_>,
    new: Node<'_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    if raw(old) == raw(new) {
        return Ok(());
    }
    let elements = |n: Node<'_, '_>| n.children().filter(Node::is_element).count();
    if source.tag_name() == old.tag_name()
        && old.tag_name() == new.tag_name()
        && old.first_element_child().is_some()
        && old.attributes().len() == 0
        && new.attributes().len() == 0
        && source
            .children()
            .filter(Node::is_element)
            .map(|n| n.tag_name())
            .eq(old
                .children()
                .filter(Node::is_element)
                .map(|n| n.tag_name()))
        && elements(old) == elements(new)
    {
        for ((child, left), right) in source
            .children()
            .filter(Node::is_element)
            .zip(old.children().filter(Node::is_element))
            .zip(new.children().filter(Node::is_element))
        {
            patch(child, left, right, edits)?;
        }
        return Ok(());
    }
    if source.descendants().any(|n| n.is_comment()) {
        return Err(Error::Unrepresentable);
    }
    let mut xml = raw(new).to_owned();
    if new.parent_element().is_none() {
        if let Some(display) = source.attribute("display") {
            xml.insert_str("<math:math".len(), &format!(r#" display="{display}""#));
        }
    } else if source
        .parent_element()
        .and_then(|p| p.lookup_namespace_uri(Some("math")))
        != Some(MATHML)
    {
        xml.insert_str(
            "<math:".len() + new.tag_name().name().len(),
            &format!(r#" xmlns:math="{MATHML}""#),
        );
    }
    edits.replace(source.range(), xml);
    Ok(())
}

fn encode(
    old: &Equation,
    value: &Equation,
    original: Node<'_, '_>,
    standalone: bool,
) -> Result<String> {
    let left = write_mathml(old)?;
    let right = write_mathml(value)?;
    let mut edits = Edits::default();
    patch(
        original,
        parse(&left)?.root_element(),
        parse(&right)?.root_element(),
        &mut edits,
    )?;
    if standalone {
        edits.apply(original.document().input_text())
    } else {
        edits.apply_node(original)
    }
}

pub(super) struct Writer<'a> {
    parts: &'a Parts,
    changes: picture::Changes,
    occupied: BTreeSet<String>,
    next: u32,
    remaining: usize,
}

impl<'a> Writer<'a> {
    pub(super) fn new(parts: &'a Parts) -> Self {
        Self {
            parts,
            changes: picture::Changes::default(),
            occupied: BTreeSet::new(),
            next: 0,
            remaining: MAX_EXPANDED_BYTES,
        }
    }

    fn store(&mut self, xml: String) -> Result<String> {
        self.remaining = self.remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
        if self.next == 0 {
            let mut reserve = |path: &str| {
                if let Some(first) = path.split('/').next() {
                    self.occupied.insert(first.to_owned());
                }
            };
            self.parts.names().for_each(&mut reserve);
            let manifest = parse(self.parts.text(INDEX)?)?;
            for item in manifest.root_element().children() {
                if let Some(path) = item.attribute((MANIFEST, "full-path")) {
                    reserve(path);
                }
            }
            let doc = parse(self.parts.text(CONTENT)?)?;
            for item in doc.descendants() {
                if let Some(href) = item.attribute((XLINK, "href"))
                    && let Some(path) = odf::image_path(href.trim_end_matches('/'))?
                {
                    reserve(&path);
                }
            }
        }
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let name = format!("Object{}", self.next);
            if self.occupied.insert(name.clone()) {
                self.changes
                    .formulas
                    .insert(format!("{name}/{CONTENT}"), xml);
                return Ok(format!("./{name}"));
            }
        }
    }

    pub(super) fn insert(&mut self, value: &Equation) -> Result<String> {
        let math = write_mathml(value)?;
        let object = format!("<draw:object>{math}</draw:object>");
        self.changes.record(&object, None, 1);
        Ok(format!(
            r#"<text:p xmlns:text="{TEXT}"><draw:frame xmlns:draw="{DRAW}" text:anchor-type="as-char">{object}</draw:frame></text:p>"#
        ))
    }

    pub(super) fn remove(&mut self, frame: Node<'_, '_>) -> Result<()> {
        odf::slides::anchors::verify(frame, false)?;
        if frame
            .attributes()
            .any(|a| !matches!(a.namespace(), Some(DRAW | TEXT | SVG | XML)))
        {
            return Err(Error::Unrepresentable);
        }
        let object = container(frame)?;
        self.changes
            .record(raw(object), object.attribute((XLINK, "href")), -1);
        Ok(())
    }

    pub(super) fn update(
        &mut self,
        frame: Node<'_, '_>,
        old: &Equation,
        value: &Equation,
        copy: bool,
        edits: &mut Edits,
    ) -> Result<()> {
        let object = container(frame)?;
        let href = object.attribute((XLINK, "href"));
        if old == value {
            if copy {
                self.changes.record(raw(object), href, 1);
            }
            return Ok(());
        }
        let mut local = Edits::default();
        let next = if let Some(link) = object.attribute_node((XLINK, "href")) {
            let path = format!("{}/{}", folder(link.value())?, CONTENT);
            let doc = parse(self.parts.text(&path)?)?;
            let name = self.store(encode(old, value, doc.root_element(), true)?)?;
            local.replace(link.range_value(), name.clone());
            Some(name)
        } else {
            let math = inline(object)?;
            local.replace(math.range(), encode(old, value, math, false)?);
            None
        };
        let result = local.apply_node(object)?;
        if !copy {
            self.changes.record(raw(object), href, -1);
        }
        self.changes.record(&result, next.as_deref(), 1);
        edits.replace(object.range(), result);
        Ok(())
    }

    pub(super) fn finish(
        self,
        out: &mut Parts,
        mut changes: picture::Changes,
    ) -> Result<picture::Changes> {
        for (item, delta) in self.changes.delta {
            *changes.delta.entry(item).or_default() += delta;
        }
        if !self.changes.formulas.is_empty() {
            changes.formulas = self.changes.formulas;
            for (path, xml) in &changes.formulas {
                out.add(path, xml.clone())?;
            }
            out.set(INDEX, changes.manifest(self.parts, out.text(odf::MIME)?)?)?;
        }
        Ok(changes)
    }
}

/// Gives each formula of a new document a file of its own. Word shows an inline one as empty.
pub(crate) fn separate(parts: &mut Parts) -> Result<()> {
    let source = parts.text(CONTENT)?.to_owned();
    let tree = crate::xml::parse(&source)?;
    let mut edits = Edits::default();
    let mut entries = String::new();
    let mut count = 0;
    for object in tree
        .descendants()
        .filter(|n| n.has_tag_name((DRAW, "object")))
    {
        let Ok(math) = inline(object) else {
            continue;
        };
        count += 1;
        let folder = format!("Object {count}");
        parts.add(
            &format!("{folder}/content.xml"),
            format!(r#"<?xml version="1.0" encoding="UTF-8"?>{}"#, raw(math)),
        )?;
        entries.push_str(&format!(
            r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{folder}/" manifest:media-type="{MIME}"/><manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{folder}/content.xml" manifest:media-type="text/xml"/>"#
        ));
        edits.replace(
            object.range(),
            format!(
                r#"<draw:object xmlns:draw="{DRAW}" xmlns:xlink="{XLINK}" xlink:href="{folder}/" xlink:type="simple" xlink:show="embed" xlink:actuate="onLoad"/>"#
            ),
        );
    }
    if count == 0 {
        return Ok(());
    }
    let content = edits.apply(&source)?;
    parts.set(CONTENT, content)?;
    let original = parts.text(INDEX)?.to_owned();
    let manifest = crate::xml::parse(&original)?;
    let mut edits = Edits::default();
    edits.append(manifest.root_element(), entries)?;
    let updated = edits.apply(&original)?;
    parts.set(INDEX, updated)
}
