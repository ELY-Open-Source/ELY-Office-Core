use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Range;

use eoc_model::{
    Alignment, Format, Model, ModelError, ObjectId, ParagraphFlow, ParagraphFormat, Script,
    TextFormat,
};
use roxmltree::Node;

use super::{CONTENT, OFFICE, TEXT, flow, paragraph, protected, runs, text, units};
use crate::odf::{self, STYLE, STYLES, SVG};
use crate::xml::{self, Edits};
use crate::{DocumentApp, Error, FileFormat, MAX_EXPANDED_BYTES, Parts, Result, held};
use text::FO;

mod direct;
pub(super) mod language;
mod lines;
mod lists;
pub(super) use direct::Direct;
pub(in crate::odf) use direct::checked_text;
pub(crate) use language::valid as valid_language;

pub(super) fn text_properties(props: Node<'_, '_>) -> Result<Format> {
    Ok(checked_text(props, false)?.0)
}

pub(in crate::odf) fn alignment(props: Node<'_, '_>) -> Option<Alignment> {
    match props.attribute((FO, "text-align"))? {
        "start" | "left" => Some(Alignment::Start),
        "end" | "right" => Some(Alignment::End),
        "center" => Some(Alignment::Center),
        "justify" => Some(Alignment::Justify),
        _ => None,
    }
}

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
            .and_then(alignment);
        ParagraphFormat {
            heading_level,
            alignment,
        }
    }

    pub(super) fn flow(&self, p: Node<'_, '_>) -> Result<ParagraphFlow> {
        let Some(props) = p
            .attribute((TEXT, "style-name"))
            .and_then(|name| self.automatic.get(name).copied().flatten())
            .and_then(|style| paragraph_properties(style).ok().flatten())
        else {
            return Ok(ParagraphFlow::default());
        };
        flow::read_text(props)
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

pub(in crate::odf) fn attributes(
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

pub(in crate::odf) fn align_name(value: Alignment) -> Result<&'static str> {
    Ok(match value {
        Alignment::Start => "start",
        Alignment::End => "end",
        Alignment::Center => "center",
        Alignment::Justify => "justify",
        Alignment::Distribute => return Err(Error::Unrepresentable),
    })
}

fn simple_alignment(style: Node<'_, '_>, props: Node<'_, '_>) -> bool {
    style.attributes().all(|a| {
        a.namespace() == Some(STYLE) && matches!(a.name(), "name" | "family" | "parent-style-name")
    }) && style.children().filter(Node::is_element).eq([props])
        && props.attributes().len() == 1
        && props.has_attribute((FO, "text-align"))
        && !props.has_children()
}

fn clone_style(
    style: Node<'_, '_>,
    name: &str,
    paragraph: Option<(&flow::Value, &flow::Value)>,
    clear: Option<&Format>,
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
    if let Some(old) = clear {
        direct::clear(style, old, &mut edits)?;
    }
    if let Some((original, desired)) = paragraph
        && original != desired
    {
        if let Some(props) = paragraph_properties(style)? {
            desired.patch(original, props, &mut edits)?;
        } else {
            let props = desired.xml();
            if let Some(first) = style.first_element_child() {
                let at = first.range().start;
                edits.replace(at..at, props);
            } else {
                edits.append(style, props)?;
            }
        }
    }
    edits.apply_node(style)
}

pub(super) type TextAttributes = BTreeMap<String, String>;

pub(super) const TEXT_NAMESPACES: [(&str, &str); 3] =
    [(FO, "fo"), (STYLE, "style"), (TEXT, "text")];

// ODF 1.2 §20.416 and 1.3/1.4 §20.426 define only the constant condition "none".
pub(super) fn hidden_condition(props: Node<'_, '_>) -> bool {
    props.attribute((TEXT, "display")).map(str::trim_ascii) == Some("condition")
        && props.attribute((TEXT, "condition")).map(str::trim_ascii) == Some("none")
}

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
                TEXT => "text",
                _ => return None,
            };
            Some((format!("{prefix}:{}", attr.name()), attr.value().to_owned()))
        })
        .collect()
}

pub(in crate::odf) fn quoted_family(family: &str) -> Result<String> {
    if family.trim().is_empty()
        || family.contains([',', '\\', '\r', '\n', '\t'])
        || (family.contains('\'') && family.contains('"'))
    {
        return Err(Error::Unrepresentable);
    }
    let quote = if family.contains('\'') { '"' } else { '\'' };
    Ok(format!("{quote}{family}{quote}"))
}

pub(in crate::odf) fn text_attributes(format: &Format) -> Result<TextAttributes> {
    if held::refuses(format, FileFormat::Odt(Default::default())) {
        return Err(Error::Unrepresentable);
    }
    let mut attributes = BTreeMap::new();
    let mut scripts = |key: &str, value: &str| {
        attributes.insert(format!("fo:{key}"), value.to_owned());
        attributes.insert(format!("style:{key}-asian"), value.to_owned());
        attributes.insert(format!("style:{key}-complex"), value.to_owned());
    };
    if let Some(family) = &format.font_family {
        scripts("font-family", &quoted_family(family)?);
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
    if let Some(hidden) = format.hidden {
        attributes.insert(
            "text:display".into(),
            if hidden { "none" } else { "true" }.into(),
        );
    }
    if let Some([r, g, b]) = format.color_rgb {
        attributes.insert("fo:color".into(), format!("#{r:02X}{g:02X}{b:02X}"));
        attributes.insert("style:use-window-font-color".into(), "false".into());
    }
    if let Some([r, g, b]) = format.highlight_rgb {
        attributes.insert(
            "fo:background-color".into(),
            format!("#{r:02X}{g:02X}{b:02X}"),
        );
    }
    if let Some(script) = format.script {
        let position = match script {
            Script::Baseline => "0% 100%",
            Script::Subscript => "sub",
            Script::Superscript => "super",
        };
        attributes.insert("style:text-position".into(), position.into());
    }
    if let Some(tag) = format.language.as_deref() {
        language::write(tag, &mut attributes)?;
    }
    lines::write(format, &mut attributes);
    Ok(attributes)
}

/// Attributes of slide text, which also holds a second language and the space between letters.
pub(in crate::odf) fn slide_attributes(format: &Format) -> Result<TextAttributes> {
    let (first, second) =
        held::languages(format.language.as_deref(), format.alt_language.as_deref());
    let mut attributes = text_attributes(&Format {
        language: first.map(str::to_owned),
        spacing: None,
        ..format.clone()
    })?;
    if let Some(twips) = format.spacing {
        let value = format!("{:.2}pt", f64::from(twips) / 20.);
        attributes.insert("fo:letter-spacing".into(), value);
    }
    if let Some(tag) = second {
        language::write_other(tag, &mut attributes)?;
    }
    Ok(attributes)
}

pub(in crate::odf) fn text_xml_attributes(attrs: &TextAttributes) -> Result<String> {
    let mut result = String::new();
    if attrs.contains_key("text:display") {
        result.push_str(&format!(r#" xmlns:text="{TEXT}""#));
    }
    for (key, value) in attrs {
        result.push_str(&format!(r#" {key}="{}""#, xml::escape(value)?));
    }
    Ok(result)
}

fn charge(budget: &mut usize, size: usize) -> Result<()> {
    *budget = budget.checked_sub(size).ok_or(Error::Limit)?;
    Ok(())
}

type ParagraphKey<'a> = (Option<&'a str>, flow::Value, bool);

pub(super) struct Styles<'a, 'i> {
    root: Node<'a, 'i>,
    paragraphs: Paragraphs<'a, 'i>,
    direct: Direct<'a, 'i>,
    common: BTreeMap<&'a str, bool>,
    reserved: BTreeSet<&'a str>,
    next: usize,
    text: BTreeMap<TextAttributes, String>,
    characters: BTreeMap<&'a str, Option<Node<'a, 'i>>>,
    cleared: BTreeMap<usize, String>,
    aligned: BTreeMap<ParagraphKey<'a>, String>,
    additions: String,
    budget: usize,
}

impl<'a, 'i> Styles<'a, 'i> {
    pub(super) fn new(root: Node<'a, 'i>, sheet: Option<Node<'a, 'i>>) -> Result<Self> {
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
        Ok(Self {
            root,
            paragraphs: Paragraphs::new(root),
            direct: Direct::new(root, sheet)?,
            common,
            reserved,
            next: 0,
            text: characters
                .iter()
                .filter_map(|(&name, &node)| Some((reusable_text(node?)?, name.to_owned())))
                .collect(),
            characters,
            cleared: BTreeMap::new(),
            aligned: BTreeMap::new(),
            additions: String::new(),
            budget: MAX_EXPANDED_BYTES,
        })
    }

    pub(super) fn name(&mut self) -> String {
        loop {
            self.next += 1;
            let name = format!("EOC{}", self.next);
            if !self.reserved.contains(name.as_str()) {
                return name;
            }
        }
    }

    pub(super) fn add(&mut self, style: &str) -> Result<()> {
        charge(&mut self.budget, style.len())?;
        self.additions
            .try_reserve(style.len())
            .map_err(|_| Error::Limit)?;
        self.additions.push_str(style);
        Ok(())
    }

    pub(super) fn character(&mut self, format: &Format) -> Result<String> {
        let attrs = text_attributes(format)?;
        if let Some(name) = self.text.get(&attrs) {
            charge(&mut self.budget, name.len())?;
            return Ok(name.clone());
        }
        let name = self.name();
        let properties = text_xml_attributes(&attrs)?;
        self.add(&format!(r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="{name}" style:family="text"><style:text-properties{properties}/></style:style>"#))?;
        self.text.insert(attrs, name.clone());
        Ok(name)
    }

    fn clear_span(&mut self, span: Node<'_, '_>, edits: &mut Edits) -> Result<()> {
        if !span.has_tag_name((TEXT, "span"))
            || span.has_attribute((TEXT, "class-names"))
            || span.has_attribute((TEXT, "cond-style-name"))
        {
            return Err(Error::Unrepresentable);
        }
        if self.direct.removable(span) {
            return attributes(span, TEXT, "text", &[("style-name", None)], edits);
        }
        let name = span
            .attribute((TEXT, "style-name"))
            .ok_or(Error::Unrepresentable)?;
        let style = self
            .characters
            .get(name)
            .copied()
            .flatten()
            .ok_or(Error::Unrepresentable)?;
        let key = style.range().start;
        let replacement = if let Some(name) = self.cleared.get(&key) {
            name.clone()
        } else {
            let name = self.name();
            self.add(&clone_style(
                style,
                &name,
                None,
                Some(self.direct.original(span)?),
            )?)?;
            self.cleared.insert(key, name.clone());
            name
        };
        attributes(
            span,
            TEXT,
            "text",
            &[("style-name", Some(&replacement))],
            edits,
        )
    }

    fn paragraph_style(
        &mut self,
        p: Node<'a, 'i>,
        old: &flow::Value,
        desired: flow::Value,
        clear: bool,
    ) -> Result<Option<String>> {
        if p.has_attribute((TEXT, "class-names")) || p.has_attribute((TEXT, "cond-style-name")) {
            return Err(Error::Unrepresentable);
        }
        let source = p.attribute((TEXT, "style-name"));
        let key = (source, desired, clear);
        if let Some(name) = self.aligned.get(&key) {
            return Ok(Some(name.clone()));
        }
        let name = self.name();
        let style = if let Some(base) = source.and_then(|s| self.paragraphs.automatic.get(s)) {
            let base = base.ok_or(Error::Unrepresentable)?;
            if !clear
                && key.1 == flow::Value::default()
                && let Some(props) = paragraph_properties(base)?
                && simple_alignment(base, props)
            {
                return Ok(base
                    .attribute((STYLE, "parent-style-name"))
                    .map(str::to_owned));
            }
            let stripped = clear.then(|| self.direct.original(p)).transpose()?;
            clone_style(base, &name, Some((old, &key.1)), stripped)?
        } else {
            let parent = match source {
                None => String::new(),
                Some(name) if self.common.get(name) == Some(&true) => {
                    format!(r#" style:parent-style-name="{}""#, xml::escape(name)?)
                }
                Some(_) => return Err(Error::Unrepresentable),
            };
            format!(
                r#"<style:style xmlns:style="{STYLE}" style:name="{name}" style:family="paragraph"{parent}>{}</style:style>"#,
                key.1.xml()
            )
        };
        self.add(&style)?;
        self.aligned.insert(key, name.clone());
        Ok(Some(name))
    }

    pub(super) fn finish(self, edits: &mut Edits) -> Result<()> {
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

pub(super) struct Selected {
    pub(super) bytes: Range<usize>,
    pub(super) name: String,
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
    if selected.is_empty() {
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
    if let [span] = selected
        && span.bytes.start <= bytes.start
        && bytes.end <= span.bytes.end
        && parent.has_tag_name((TEXT, "span"))
        && parent.attributes().len() == 0
        && parent.first_child() == Some(node)
        && parent.last_child() == Some(node)
    {
        return attributes(
            parent,
            TEXT,
            "text",
            &[("style-name", Some(&span.name))],
            edits,
        );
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
) -> Result<bool> {
    let mut clear = BTreeSet::new();
    let changes = styles
        .direct
        .changes(p, value, formats, &mut styles.budget, &mut clear)?;
    let clear_paragraph = clear.remove(&p.range().start);
    if !clear.is_empty() {
        for span in p.descendants().filter(|n| clear.contains(&n.range().start)) {
            styles.clear_span(span, edits)?;
        }
    }
    if changes.is_empty() {
        return Ok(clear_paragraph);
    }
    let formats = &changes;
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
    wrap(p, value, &selected, &mut styles.budget, edits)?;
    Ok(clear_paragraph)
}

pub(super) fn wrap(
    p: Node<'_, '_>,
    value: &str,
    selected: &[Selected],
    budget: &mut usize,
    edits: &mut Edits,
) -> Result<()> {
    let decoded = text::decode(p, value.len(), |node, _, _, bytes| {
        let bytes = bytes.start.min(value.len())..bytes.end.min(value.len());
        if !bytes.is_empty() {
            let first = selected.partition_point(|s| s.bytes.end <= bytes.start);
            let last = selected.partition_point(|s| s.bytes.start < bytes.end);
            if first < last {
                patch_leaf(node, value, bytes, &selected[first..last], budget, edits)?;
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
    let formats = after.text_formats(id)?;
    let props = after.paragraph_properties(id)?;
    let baseline = before.paragraph_properties(origin).ok();
    let flow_changed = baseline.map_or_else(
        || props.flow != ParagraphFlow::default(),
        |previous| previous.flow != props.flow,
    );
    let previous = baseline.map_or(&[][..], |props| props.characters.as_slice());
    Ok(flow_changed
        || old != after.paragraph_format(id)?
        || before.text_formats(origin).unwrap_or_default() != formats
        || (!formats.is_empty() && before.object(origin).ok() != Some(after.object(id)?))
        || language::covered(before, previous)? != language::covered(after, &props.characters)?)
}

fn patch_paragraph<'a, 'i>(
    p: Node<'a, 'i>,
    new: ParagraphFormat,
    flow: &ParagraphFlow,
    clear: bool,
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
    let source = styles.paragraphs.flow(p)?;
    flow::check_version(styles.root, &source, flow)?;
    let previous = flow::Value::text(&source, old.alignment.map(align_name).transpose()?)?;
    let desired = flow::Value::text(flow, new.alignment.map(align_name).transpose()?)?;
    if previous != desired || clear {
        style = styles.paragraph_style(p, &previous, desired, clear)?;
        changes.push(("style-name", style.as_deref()));
    }
    attributes(p, TEXT, "text", &changes, edits)
}

fn verify(
    source: &str,
    sheet: Option<Node<'_, '_>>,
    after: &Model,
    touched: &[usize],
    ids: &[ObjectId],
    renamed: &BTreeMap<usize, String>,
) -> Result<()> {
    let doc = xml::parse(source)?;
    let root = doc.root_element();
    let paragraphs = Paragraphs::new(root);
    let direct = Direct::new(root, sheet)?;
    let mut budget = MAX_EXPANDED_BYTES;
    let body = odf::body(root, DocumentApp::Doc)?;
    let lists = flow::lists::Lists::new(body, sheet)?;
    let mut targets = touched.iter().copied().peekable();
    for (index, p) in units(body).enumerate() {
        if targets.next_if_eq(&index).is_some() {
            let id = ids[index];
            let value = paragraph(after, id)?;
            let mut flow = paragraphs.flow(p)?;
            flow.numbering = lists.read(p)?;
            let mut expected = after.paragraph_properties(id)?.flow.clone();
            if let Some(name) = renamed.get(&index) {
                expected
                    .numbering
                    .as_mut()
                    .ok_or(Error::Unrepresentable)?
                    .instance
                    .clone_from(name);
            }
            if paragraphs.read(p) != after.paragraph_format(id)?
                || flow != expected
                || text::read(p, value.len())? != value
                || direct.read(p, value, &mut budget)? != after.text_formats(id)?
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
pub(crate) fn write_properties(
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
    let mut styles = Styles::new(root, sheet.as_ref().map(|s| s.root_element()))?;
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
        let formats = after.text_formats(id)?;
        let clear = patch_text(p, paragraph(after, id)?, formats, &mut styles, &mut edits)?;
        patch_paragraph(
            p,
            after.paragraph_format(id)?,
            &after.paragraph_properties(id)?.flow,
            clear,
            &mut styles,
            &mut edits,
        )?;
    }
    if targets.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let renamed = lists::write(
        body,
        sheet.as_ref().map(|s| s.root_element()),
        after,
        ids,
        &touched,
        &mut styles,
        &mut edits,
    )?;
    styles.finish(&mut edits)?;
    let content = edits.apply(source)?;
    verify(
        &content,
        sheet.as_ref().map(|s| s.root_element()),
        after,
        &touched,
        ids,
        &renamed,
    )?;
    out.set(CONTENT, content)
}

#[cfg(test)]
mod tests;
