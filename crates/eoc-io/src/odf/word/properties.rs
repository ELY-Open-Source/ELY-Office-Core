use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{Alignment, Format, Model, ModelError, ObjectId, ParagraphFormat, TextFormat};
use roxmltree::Node;

use super::{CONTENT, OFFICE, TEXT, paragraph, protected, runs, text, units};
use crate::odf::{self, STYLE, STYLES, SVG};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};
use text::FO;

pub(super) struct Paragraphs<'a, 'i> {
    automatic: BTreeMap<&'a str, Option<Node<'a, 'i>>>,
}

impl<'a, 'i> Paragraphs<'a, 'i> {
    pub(super) fn new(root: Node<'a, 'i>) -> Self {
        let mut automatic = BTreeMap::new();
        for node in root
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")))
            .flat_map(|n| n.children())
            .filter(|n| paragraph_style(*n))
        {
            if let Some(name) = node.attribute((STYLE, "name")) {
                automatic
                    .entry(name)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(node));
            }
        }
        Self { automatic }
    }

    pub(super) fn read(&self, p: Node<'_, '_>) -> ParagraphFormat {
        let heading_level = if p.has_tag_name((TEXT, "h")) {
            p.attribute((TEXT, "outline-level"))
                .unwrap_or("1")
                .trim_ascii()
                .parse::<NonZeroU32>()
                .ok()
        } else {
            None
        };
        let alignment = p
            .attribute((TEXT, "style-name"))
            .and_then(|name| self.automatic.get(name).copied().flatten())
            .and_then(|style| paragraph_properties(style).ok().flatten())
            .and_then(|props| match props.attribute((FO, "text-align"))? {
                "start" => Some(Alignment::Start),
                "end" => Some(Alignment::End),
                "center" => Some(Alignment::Center),
                "justify" => Some(Alignment::Justify),
                _ => None,
            });
        ParagraphFormat {
            heading_level,
            alignment,
        }
    }
}

fn paragraph_style(node: Node<'_, '_>) -> bool {
    node.has_tag_name((STYLE, "style")) && node.attribute((STYLE, "family")) == Some("paragraph")
}

fn paragraph_properties<'a, 'i>(style: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut props = style
        .children()
        .filter(|n| n.has_tag_name((STYLE, "paragraph-properties")));
    let first = props.next();
    if props.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(first)
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn tag_end(node: Node<'_, '_>) -> Result<usize> {
    let end = raw(node)
        .find([' ', '\t', '\r', '\n', '/', '>'])
        .ok_or(Error::InvalidXml)?;
    Ok(node.range().start + end)
}

fn prefix(node: Node<'_, '_>, namespace: &str, fallback: &str) -> (String, String) {
    if let Some(name) = node.lookup_prefix(namespace) {
        return (name.to_owned(), String::new());
    }
    let mut name = fallback.to_owned();
    let mut i = 0;
    while node.lookup_namespace_uri(Some(&name)).is_some() {
        i += 1;
        name = format!("{fallback}{i}");
    }
    let declaration = format!(r#" xmlns:{name}="{namespace}""#);
    (name, declaration)
}

fn attributes(
    node: Node<'_, '_>,
    namespace: &str,
    fallback: &str,
    changes: &[(&str, Option<&str>)],
    edits: &mut Edits,
) -> Result<()> {
    let (prefix, declaration) = prefix(node, namespace, fallback);
    let mut extra = String::new();
    for &(key, value) in changes {
        match (node.attribute_node((namespace, key)), value) {
            (Some(attr), Some(value)) => edits.replace(attr.range_value(), xml::escape(value)?),
            (Some(attr), None) => {
                let mut range = attr.range();
                if node.document().input_text()[..range.start].ends_with(' ') {
                    range.start -= 1;
                }
                edits.replace(range, String::new());
            }
            (None, Some(value)) => {
                extra.push_str(&format!(r#" {prefix}:{key}="{}""#, xml::escape(value)?));
            }
            (None, None) => {}
        }
    }
    if !extra.is_empty() {
        let at = tag_end(node)?;
        edits.replace(at..at, declaration + &extra);
    }
    Ok(())
}

fn heading(p: Node<'_, '_>, level: Option<NonZeroU32>, edits: &mut Edits) -> Result<()> {
    let name = if level.is_some() { "h" } else { "p" };
    if p.has_tag_name((TEXT, name)) {
        return Ok(());
    }
    if level.is_none()
        && ["restart-numbering", "start-value", "is-list-header"]
            .iter()
            .any(|attr| p.has_attribute((TEXT, *attr)))
    {
        return Err(Error::Unrepresentable);
    }
    let start = tag_end(p)?;
    edits.replace(start - 1..start, name.into());
    let source = raw(p);
    if !source.ends_with("/>") {
        let at = p.range().start + source.rfind("</").ok_or(Error::InvalidXml)? + 2;
        let end = at + start - p.range().start - 1;
        edits.replace(end - 1..end, name.into());
    }
    Ok(())
}

fn align_name(value: Alignment) -> &'static str {
    match value {
        Alignment::Start => "start",
        Alignment::End => "end",
        Alignment::Center => "center",
        Alignment::Justify => "justify",
    }
}

fn simple_alignment(style: Node<'_, '_>, props: Node<'_, '_>) -> bool {
    style.attributes().all(|a| {
        a.namespace() == Some(STYLE) && matches!(a.name(), "name" | "family" | "parent-style-name")
    }) && style.children().filter(Node::is_element).eq([props])
        && props.attributes().len() == 1
        && props.has_attribute((FO, "text-align"))
        && !props.has_children()
}

fn clone_paragraph_style(
    style: Node<'_, '_>,
    name: &str,
    alignment: Option<&str>,
) -> Result<String> {
    if style.descendants().filter(Node::is_element).any(|n| {
        n.tag_name().namespace() != Some(STYLE)
            || !matches!(
                n.tag_name().name(),
                "style" | "paragraph-properties" | "text-properties" | "tab-stops" | "tab-stop"
            )
            || n.attributes().any(|a| {
                !matches!(a.namespace(), Some(STYLE | FO | TEXT | SVG))
                    || matches!(a.name(), "id" | "display-name" | "href")
            })
    }) {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    attributes(style, STYLE, "style", &[("name", Some(name))], &mut edits)?;
    if let Some(props) = paragraph_properties(style)? {
        attributes(props, FO, "fo", &[("text-align", alignment)], &mut edits)?;
    } else {
        let value = alignment.ok_or(Error::Unrepresentable)?;
        let props = format!(
            r#"<style:paragraph-properties xmlns:style="{STYLE}" xmlns:fo="{FO}" fo:text-align="{value}"/>"#
        );
        if let Some(first) = style.first_element_child() {
            let at = first.range().start;
            edits.replace(at..at, props);
        } else {
            edits.append(style, props)?;
        }
    }
    edits.apply_node(style)
}

type TextAttributes = BTreeMap<String, String>;

fn reusable_text(style: Node<'_, '_>) -> Option<TextAttributes> {
    let props = style.first_element_child()?;
    if style.attributes().len() != 2
        || !style
            .parent_element()?
            .has_tag_name((OFFICE, "automatic-styles"))
        || style.last_element_child() != Some(props)
        || !props.has_tag_name((STYLE, "text-properties"))
        || props.has_children()
    {
        return None;
    }
    props
        .attributes()
        .map(|attr| {
            let prefix = match attr.namespace()? {
                STYLE => "style",
                FO => "fo",
                _ => return None,
            };
            Some((format!("{prefix}:{}", attr.name()), attr.value().to_owned()))
        })
        .collect()
}

fn text_attributes(format: &Format) -> Result<TextAttributes> {
    let mut attributes = BTreeMap::new();
    let mut scripts = |key: &str, value: &str| {
        attributes.insert(format!("fo:{key}"), value.to_owned());
        attributes.insert(format!("style:{key}-asian"), value.to_owned());
        attributes.insert(format!("style:{key}-complex"), value.to_owned());
    };
    if let Some(family) = &format.font_family {
        if family.trim().is_empty()
            || family.contains([',', '\\', '\r', '\n', '\t'])
            || (family.contains('\'') && family.contains('"'))
        {
            return Err(Error::Unrepresentable);
        }
        let quote = if family.contains('\'') { '"' } else { '\'' };
        scripts("font-family", &format!("{quote}{family}{quote}"));
    }
    if let Some(size) = format.font_size_hundredths_pt {
        let size = size.get();
        scripts("font-size", &format!("{}.{:02}pt", size / 100, size % 100));
    }
    if let Some(bold) = format.bold {
        scripts("font-weight", if bold { "bold" } else { "normal" });
    }
    if let Some(italic) = format.italic {
        scripts("font-style", if italic { "italic" } else { "normal" });
    }
    if let Some([r, g, b]) = format.color_rgb {
        attributes.insert("fo:color".into(), format!("#{r:02X}{g:02X}{b:02X}"));
        attributes.insert("style:use-window-font-color".into(), "false".into());
    }
    Ok(attributes)
}

fn charge(budget: &mut usize, size: usize) -> Result<()> {
    *budget = budget.checked_sub(size).ok_or(Error::Limit)?;
    Ok(())
}

type AlignmentKey<'a> = (Option<&'a str>, Option<&'static str>);

struct Styles<'a, 'i> {
    root: Node<'a, 'i>,
    paragraphs: Paragraphs<'a, 'i>,
    common: BTreeMap<&'a str, bool>,
    reserved: BTreeSet<&'a str>,
    next: usize,
    text: BTreeMap<TextAttributes, String>,
    aligned: BTreeMap<AlignmentKey<'a>, String>,
    additions: String,
    budget: usize,
}

impl<'a, 'i> Styles<'a, 'i> {
    fn new(root: Node<'a, 'i>, sheet: Option<Node<'a, 'i>>) -> Self {
        let mut common = BTreeMap::new();
        let mut reserved = BTreeSet::new();
        let mut characters = BTreeMap::new();
        for doc in sheet.into_iter().chain([root]) {
            for node in doc.descendants().filter(Node::is_element) {
                if node.has_tag_name((STYLE, "style"))
                    && node.attribute((STYLE, "family")) == Some("text")
                    && let Some(name) = node.attribute((STYLE, "name"))
                    && !name.is_empty()
                    && !name.contains(text::whitespace)
                {
                    let local =
                        node.parent_element().and_then(|n| n.parent_element()) == Some(root);
                    characters
                        .entry(name)
                        .and_modify(|s| *s = None)
                        .or_insert(local.then_some(node));
                }
                if paragraph_style(node)
                    && node
                        .parent_element()
                        .is_some_and(|p| p.has_tag_name((OFFICE, "styles")))
                    && let Some(name) = node.attribute((STYLE, "name"))
                {
                    common
                        .entry(name)
                        .and_modify(|unique| *unique = false)
                        .or_insert(true);
                }
                for attr in node.attributes() {
                    if attr.name() == "class-names" {
                        reserved.extend(attr.value().split_ascii_whitespace());
                    } else if attr.name().ends_with("style-name") || attr.name() == "name" {
                        reserved.insert(attr.value());
                    }
                }
            }
        }
        Self {
            root,
            paragraphs: Paragraphs::new(root),
            common,
            reserved,
            next: 0,
            text: characters
                .into_iter()
                .filter_map(|(name, node)| Some((reusable_text(node?)?, name.to_owned())))
                .collect(),
            aligned: BTreeMap::new(),
            additions: String::new(),
            budget: MAX_EXPANDED_BYTES,
        }
    }

    fn name(&mut self) -> String {
        loop {
            self.next += 1;
            let name = format!("EOC{}", self.next);
            if !self.reserved.contains(name.as_str()) {
                return name;
            }
        }
    }

    fn add(&mut self, style: &str) -> Result<()> {
        charge(&mut self.budget, style.len())?;
        self.additions
            .try_reserve(style.len())
            .map_err(|_| Error::Limit)?;
        self.additions.push_str(style);
        Ok(())
    }

    fn character(&mut self, format: &Format) -> Result<String> {
        let attrs = text_attributes(format)?;
        if let Some(name) = self.text.get(&attrs) {
            charge(&mut self.budget, name.len())?;
            return Ok(name.clone());
        }
        let name = self.name();
        let mut properties = String::new();
        for (key, value) in &attrs {
            let escaped = xml::escape(value)?;
            properties.push_str(&format!(r#" {key}="{escaped}""#));
        }
        self.add(&format!(r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="{name}" style:family="text"><style:text-properties{properties}/></style:style>"#))?;
        self.text.insert(attrs, name.clone());
        Ok(name)
    }

    fn alignment(&mut self, p: Node<'a, 'i>, value: Option<Alignment>) -> Result<Option<String>> {
        if p.has_attribute((TEXT, "class-names")) || p.has_attribute((TEXT, "cond-style-name")) {
            return Err(Error::Unrepresentable);
        }
        let source = p.attribute((TEXT, "style-name"));
        let alignment = value.map(align_name);
        let key = (source, alignment);
        if let Some(name) = self.aligned.get(&key) {
            return Ok(Some(name.clone()));
        }
        let name = self.name();
        let style = if let Some(base) = source.and_then(|s| self.paragraphs.automatic.get(s)) {
            let base = base.ok_or(Error::Unrepresentable)?;
            if alignment.is_none()
                && let Some(props) = paragraph_properties(base)?
                && simple_alignment(base, props)
            {
                return Ok(base
                    .attribute((STYLE, "parent-style-name"))
                    .map(str::to_owned));
            }
            clone_paragraph_style(base, &name, alignment)?
        } else {
            let align = alignment.ok_or(Error::Unrepresentable)?;
            let parent = match source {
                None => String::new(),
                Some(name) if self.common.get(name) == Some(&true) => {
                    format!(r#" style:parent-style-name="{}""#, xml::escape(name)?)
                }
                Some(_) => return Err(Error::Unrepresentable),
            };
            format!(
                r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="{name}" style:family="paragraph"{parent}><style:paragraph-properties fo:text-align="{align}"/></style:style>"#
            )
        };
        self.add(&style)?;
        self.aligned.insert(key, name.clone());
        Ok(Some(name))
    }

    fn finish(self, edits: &mut Edits) -> Result<()> {
        if self.additions.is_empty() {
            return Ok(());
        }
        let mut containers = self
            .root
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")));
        if let Some(container) = containers.next() {
            if containers.next().is_some() {
                return Err(Error::Unrepresentable);
            }
            edits.append(container, self.additions)
        } else {
            let body = self
                .root
                .children()
                .find(|n| n.has_tag_name((OFFICE, "body")))
                .ok_or(Error::InvalidPackage)?;
            let at = body.range().start;
            edits.replace(at..at, format!(r#"<office:automatic-styles xmlns:office="{OFFICE}">{}</office:automatic-styles>"#, self.additions));
            Ok(())
        }
    }
}

// XML references and folded whitespace can occupy several source bytes per visible character.
struct Cursor<'a> {
    raw: &'a str,
    decoded: &'a str,
    at: usize,
}

impl<'a> Cursor<'a> {
    fn new(node: Node<'a, '_>, visible: &str) -> Result<Self> {
        let source = node.document().input_text();
        let range = node.range();
        let raw = &source[range.clone()];
        if raw.contains('<')
            || !source[..range.start].ends_with('>')
            || !source[range.end..].starts_with('<')
            || source[range.end..].starts_with("<![CDATA[")
        {
            return Err(Error::Unrepresentable);
        }
        let mut cursor = Self {
            raw,
            decoded: node.text().ok_or(Error::InvalidXml)?,
            at: range.start,
        };
        if !visible.starts_with(' ') {
            cursor.spaces()?;
        }
        Ok(cursor)
    }

    fn next(&mut self) -> Result<char> {
        let ch = self.decoded.chars().next().ok_or(Error::Unrepresentable)?;
        let rest = if self.raw.starts_with('&') {
            self.raw.split_once(';').ok_or(Error::Unrepresentable)?.1
        } else if ch == '\n' && self.raw.starts_with('\r') {
            self.raw.strip_prefix("\r\n").unwrap_or(&self.raw[1..])
        } else {
            self.raw.strip_prefix(ch).ok_or(Error::Unrepresentable)?
        };
        self.at += self.raw.len() - rest.len();
        self.raw = rest;
        self.decoded = &self.decoded[ch.len_utf8()..];
        Ok(ch)
    }

    fn spaces(&mut self) -> Result<()> {
        while self.decoded.starts_with(text::whitespace) {
            self.next()?;
        }
        Ok(())
    }

    fn advance(&mut self, value: &str) -> Result<usize> {
        for ch in value.chars() {
            let raw = self.next()?;
            if ch == ' ' && text::whitespace(raw) {
                self.spaces()?;
            } else if ch != raw {
                return Err(Error::Unrepresentable);
            }
        }
        Ok(self.at)
    }
}

struct Selected {
    bytes: Range<usize>,
    name: String,
}

fn fragment(value: &str, bytes: Range<usize>) -> Result<&str> {
    value.get(bytes).ok_or(Error::Unrepresentable)
}

fn patch_leaf(
    node: Node<'_, '_>,
    value: &str,
    bytes: Range<usize>,
    selected: &[Selected],
    budget: &mut usize,
    edits: &mut Edits,
) -> Result<()> {
    if !text::plain(node) {
        return Err(Error::Unrepresentable);
    }
    let parent = node.parent_element().ok_or(Error::InvalidXml)?;
    let current = parent
        .has_tag_name((TEXT, "span"))
        .then(|| parent.attribute((TEXT, "style-name")))
        .flatten();
    let mut selected = selected
        .iter()
        .filter(|s| Some(s.name.as_str()) != current)
        .peekable();
    if selected.peek().is_none() {
        return Ok(());
    }
    for (depth, ancestor) in parent
        .ancestors()
        .take_while(|n| !super::is_paragraph(*n))
        .enumerate()
    {
        if !ancestor.has_tag_name((TEXT, "span")) || depth >= 127 {
            return Err(Error::Unrepresentable);
        }
    }
    let declare = parent.lookup_namespace_uri(Some("text")) != Some(TEXT);
    let ns = if declare {
        format!(r#" xmlns:text="{TEXT}""#)
    } else {
        String::new()
    };
    let close = "</text:span>";
    let mut cursor = if node.is_text() {
        Some(Cursor::new(node, fragment(value, bytes.clone())?)?)
    } else {
        None
    };
    let mut plain = bytes.start;
    let mut spaces = String::new();
    for span in selected {
        let start = bytes.start.max(span.bytes.start);
        let end = bytes.end.min(span.bytes.end);
        let open = format!(
            r#"<text:span{ns} text:style-name="{}">"#,
            xml::escape(&span.name)?
        );
        charge(budget, open.len() + close.len())?;
        let gap = fragment(value, plain..start)?;
        let chosen = fragment(value, start..end)?;
        if let Some(cursor) = &mut cursor {
            let left = cursor.advance(gap)?;
            let right = cursor.advance(chosen)?;
            edits.replace(left..left, open);
            edits.replace(right..right, close.to_owned());
        } else if start == bytes.start && end == bytes.end {
            let range = node.range();
            edits.replace(range.start..range.start, open);
            edits.replace(range.end..range.end, close.to_owned());
        } else if node.has_tag_name((TEXT, "s")) {
            let gap = text::content(gap, declare)?;
            let chosen = text::content(chosen, false)?;
            charge(budget, gap.len() + chosen.len())?;
            spaces.push_str(&gap);
            spaces.push_str(&open);
            spaces.push_str(&chosen);
            spaces.push_str(close);
        } else {
            return Err(Error::Unrepresentable);
        }
        plain = end;
    }
    if !spaces.is_empty() {
        let rest = text::content(fragment(value, plain..bytes.end)?, declare)?;
        charge(budget, rest.len())?;
        spaces.push_str(&rest);
        edits.replace(node.range(), spaces);
    }
    Ok(())
}

fn patch_text(
    p: Node<'_, '_>,
    value: &str,
    formats: &[TextFormat],
    styles: &mut Styles<'_, '_>,
    edits: &mut Edits,
) -> Result<()> {
    let mut selected = Vec::new();
    selected
        .try_reserve_exact(formats.len())
        .map_err(|_| Error::Limit)?;
    let mut previous = 0;
    for span in formats {
        if span.bytes.start < previous || span.bytes.end > value.len() || span.bytes.is_empty() {
            return Err(Error::Unrepresentable);
        }
        previous = span.bytes.end;
        selected.push(Selected {
            bytes: span.bytes.clone(),
            name: styles.character(&span.format)?,
        });
    }
    let decoded = text::decode(p, value.len(), |node, _, _, bytes| {
        let bytes = bytes.start.min(value.len())..bytes.end.min(value.len());
        if !bytes.is_empty() {
            let first = selected.partition_point(|s| s.bytes.end <= bytes.start);
            let last = selected.partition_point(|s| s.bytes.start < bytes.end);
            if first < last {
                patch_leaf(
                    node,
                    value,
                    bytes,
                    &selected[first..last],
                    &mut styles.budget,
                    edits,
                )?;
            }
        }
        Ok(())
    })?;
    if decoded != value {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn changed(before: &Model, after: &Model, id: ObjectId) -> Result<bool> {
    let origin = after.copy_source(id).unwrap_or(id);
    let old = match before.paragraph_format(origin) {
        Ok(value) => value,
        Err(ModelError::MissingObject(_)) => ParagraphFormat::default(),
        Err(error) => return Err(error.into()),
    };
    Ok(old != after.paragraph_format(id)? || !after.text_formats(id)?.is_empty())
}

fn patch_paragraph<'a, 'i>(
    p: Node<'a, 'i>,
    new: ParagraphFormat,
    styles: &mut Styles<'a, 'i>,
    edits: &mut Edits,
) -> Result<()> {
    let old = styles.paragraphs.read(p);
    let mut changes = Vec::new();
    let level;
    let style;
    if old.heading_level != new.heading_level {
        heading(p, new.heading_level, edits)?;
        level = new.heading_level.map(|n| n.to_string());
        changes.push(("outline-level", level.as_deref()));
    }
    if old.alignment != new.alignment {
        style = styles.alignment(p, new.alignment)?;
        changes.push(("style-name", style.as_deref()));
    }
    attributes(p, TEXT, "text", &changes, edits)
}

fn verify(source: &str, after: &Model, touched: &[usize], ids: &[ObjectId]) -> Result<()> {
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let paragraphs = Paragraphs::new(root);
    let body = odf::body(root, DocumentApp::Doc)?;
    let mut targets = touched.iter().copied().peekable();
    for (index, p) in units(body).enumerate() {
        if targets.next_if_eq(&index).is_some() {
            let id = ids[index];
            let value = paragraph(after, id)?;
            if paragraphs.read(p) != after.paragraph_format(id)?
                || text::read(p, value.len())? != value
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if targets.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

// Formatting ranges are relative to the document after all text and structural edits.
pub(in crate::odf) fn write_properties(
    parts: &Parts,
    before: &Model,
    after: &Model,
    out: &mut Parts,
    ids: &[ObjectId],
) -> Result<()> {
    let mut touched = Vec::new();
    for (index, &id) in ids.iter().enumerate() {
        if matches!(after.object(id)?, eoc_model::Object::Paragraph(_))
            && changed(before, after, id)?
        {
            touched.try_reserve(1).map_err(|_| Error::Limit)?;
            touched.push(index);
        }
    }
    if touched.is_empty() {
        return Ok(());
    }
    let source = out.text(CONTENT)?;
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let sheet = if parts.contains(STYLES) {
        Some(xml::parse(parts.text(STYLES)?)?)
    } else {
        None
    };
    let body = odf::body(root, DocumentApp::Doc)?;
    let restricted = runs::restricted(body);
    let mut styles = Styles::new(root, sheet.as_ref().map(|s| s.root_element()));
    let mut edits = Edits::default();
    let mut targets = touched.iter().copied().peekable();
    for (index, p) in units(body).enumerate() {
        if targets.next_if_eq(&index).is_none() {
            continue;
        }
        if runs::intersects(&restricted, p) || protected(p)? {
            return Err(Error::Unrepresentable);
        }
        let id = ids[index];
        patch_paragraph(p, after.paragraph_format(id)?, &mut styles, &mut edits)?;
        let formats = after.text_formats(id)?;
        if !formats.is_empty() {
            patch_text(p, paragraph(after, id)?, formats, &mut styles, &mut edits)?;
        }
    }
    if targets.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    styles.finish(&mut edits)?;
    let content = edits.apply(source)?;
    verify(&content, after, &touched, ids)?;
    out.set(CONTENT, content)
}

#[cfg(test)]
mod tests;
