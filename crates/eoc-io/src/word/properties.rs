mod defaults;
mod direct;
pub(crate) use defaults::write as write_defaults;
pub(super) use direct::{run as read_format, usual as read_style_format};
pub(super) mod styles;
pub(super) use direct::{common_font, complex_values, font_size, record};

use eoc_model::{CharacterStyle, Script, Strike, StyleId, StyleKind};
use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU32;
use std::ops::Range;

use super::undrawn::W14;
use eoc_model::{Alignment, Format, Model, Object, ObjectId, ParagraphFormat, TextFormat};
use roxmltree::Node;

use super::{
    SPACE, Segment, collect, model_text, prefix, preserves_space, runs, whitespace, wrapper,
    xml_space,
};
use crate::xml::{self, Edits};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

pub(super) fn paragraph(p: Node<'_, '_>, w: &str) -> ParagraphFormat {
    xml::children(p)
        .find(|n| n.has_tag_name((w, "pPr")))
        .map(|pr| paragraph_format(pr, w))
        .unwrap_or_default()
}

pub(super) fn paragraph_format(pr: Node<'_, '_>, w: &str) -> ParagraphFormat {
    let value = |name: &str| {
        xml::children(pr)
            .find(|n| n.has_tag_name((w, name)))
            .and_then(|n| n.attribute((w, "val")))
    };
    let heading_level = value("outlineLvl")
        .and_then(|v| v.trim_ascii().parse::<u32>().ok())
        .filter(|&n| n < 9)
        .and_then(|n| NonZeroU32::new(n + 1));
    let alignment = match value("jc") {
        Some("start" | "left") => Some(Alignment::Start),
        Some("end" | "right") => Some(Alignment::End),
        Some("center") => Some(Alignment::Center),
        Some("both") => Some(Alignment::Justify),
        Some("distribute") => Some(Alignment::Distribute),
        _ => None,
    };
    ParagraphFormat {
        heading_level,
        alignment,
    }
}

/// The style that these properties name, or the default one when they name none.
pub(super) fn paragraph_style(
    model: &Model,
    pr: Node<'_, '_>,
    w: &str,
    default: Option<StyleId>,
) -> Result<Option<StyleId>> {
    if direct::child(pr, w, "pStyle").is_none() {
        return Ok(default);
    }
    direct::style(model, pr, w, StyleKind::Paragraph)
}

fn raw<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn unique<'a, 'i>(parent: Node<'a, 'i>, w: &str, name: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut matches = parent.children().filter(|n| n.has_tag_name((w, name)));
    let first = matches.next();
    if matches.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(first)
}

fn attr_prefix(parent: Node<'_, '_>, w: &str) -> (String, String) {
    if let Some(name) = parent
        .namespaces()
        .filter(|ns| ns.uri() == w)
        .find_map(|ns| ns.name())
    {
        return (name.to_owned(), String::new());
    }
    let mut name = "w".to_owned();
    let mut index = 0;
    while parent.lookup_namespace_uri(Some(&name)).is_some() {
        index += 1;
        name = format!("w{index}");
    }
    let declaration = format!(r#" xmlns:{name}="{w}""#);
    (name, declaration)
}

struct Property {
    name: &'static str,
    value: Option<String>,
    /// One more attribute with a value of its own, such as the color of an underline.
    second: Option<(&'static str, Option<String>)>,
}

impl Property {
    fn set(name: &'static str, value: impl Into<String>) -> Self {
        Self {
            name,
            value: Some(value.into()),
            second: None,
        }
    }

    /// The namespace of the element and its attributes.
    fn namespace<'a>(&self, w: &'a str) -> &'a str {
        if self.name == "ligatures" { W14 } else { w }
    }

    /// Whether the element states nothing and can go.
    fn empty(&self) -> bool {
        self.value.is_none()
            && self
                .second
                .as_ref()
                .is_none_or(|(_, value)| value.is_none())
    }

    /// Attributes with what they have to be.
    fn pairs(&self) -> Vec<(&'static str, Option<&str>)> {
        let first = self.keys().iter().map(|&key| (key, self.value.as_deref()));
        let second = self
            .second
            .iter()
            .map(|(key, value)| (*key, value.as_deref()));
        first.chain(second).collect()
    }

    fn keys(&self) -> &'static [&'static str] {
        match self.name {
            "shd" => &["fill"],
            "rFonts" => &["ascii", "hAnsi", "eastAsia", "cs"],
            _ => &["val"],
        }
    }

    fn conflicts(&self) -> &'static [&'static str] {
        match self.name {
            "rFonts" => &[
                "asciiTheme",
                "hAnsiTheme",
                "eastAsiaTheme",
                "cstheme",
                "csTheme",
            ],
            "color" | "u" => &["themeColor", "themeTint", "themeShade"],
            _ => &[],
        }
    }

    fn same(&self, old: Option<&str>, value: &str) -> bool {
        match self.name {
            "caps" | "smallCaps" | "strike" | "dstrike" => match old {
                Some("0" | "false" | "off") => value == "0",
                _ => value == "1",
            },
            "b" | "bCs" | "i" | "iCs" | "vanish" | "rtl" => match old {
                Some("1" | "true" | "on") | None => value == "1",
                Some("0" | "false" | "off") => value == "0",
                _ => false,
            },
            "color" => old.is_some_and(|s| s.eq_ignore_ascii_case(value)),
            "sz" | "szCs" => {
                old.and_then(|s| s.trim_ascii().parse::<u32>().ok()) == value.parse::<u32>().ok()
            }
            _ => old == Some(value),
        }
    }

    fn escaped(&self, value: &str) -> Result<String> {
        if self.name == "lang" && (value.is_empty() || value.contains(char::is_whitespace)) {
            return Err(Error::Unrepresentable);
        }
        xml::escape(value)
    }

    fn update(&self, node: Node<'_, '_>, w: &str, edits: &mut Edits) -> Result<()> {
        if !node.children().all(whitespace) {
            return Err(Error::Unrepresentable);
        }
        if self.empty() {
            if self.name == "lang" && node.attributes().len() > 1 {
                let val = node
                    .attribute_node((w, "val"))
                    .ok_or(Error::Unrepresentable)?;
                edits.replace(val.range(), String::new());
                return Ok(());
            }
            if node.attributes().any(|a| {
                a.namespace() != Some(w)
                    || !(self.pairs().iter().any(|(key, _)| *key == a.name())
                        || self.name == "u" && self.conflicts().contains(&a.name())
                        || self.name == "shd" && a.name() == "val" && a.value() == "clear")
            }) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(node.range(), String::new());
            return Ok(());
        }
        let (name, declaration) = attr_prefix(node, w);
        let mut add = String::new();
        for (key, value) in self.pairs() {
            let attr = node.attribute_node((w, key));
            let Some(value) = value else {
                if let Some(attr) = attr {
                    edits.replace(attr.range(), String::new());
                }
                continue;
            };
            if self.same(attr.as_ref().map(|a| a.value()), value) {
                continue;
            }
            let escaped = self.escaped(value)?;
            if let Some(attr) = attr {
                edits.replace(attr.range_value(), escaped);
            } else {
                add.push_str(&format!(r#" {name}:{key}="{escaped}""#));
            }
        }
        if !add.is_empty() {
            let end = raw(node)
                .find(|c| xml_space(c) || c == '/' || c == '>')
                .ok_or(Error::InvalidXml)?;
            let at = node.range().start + end;
            edits.replace(at..at, declaration + &add);
        }
        // The theme color of a line stays as long as the line keeps its color.
        let colored = |(key, value): &(&str, Option<&str>)| {
            *key == "color" && node.attribute((w, "color")) == *value
        };
        if self.name == "u" && self.pairs().iter().any(colored) {
            return Ok(());
        }
        for &key in self.conflicts() {
            if let Some(attr) = node.attribute_node((w, key)) {
                edits.replace(attr.range(), String::new());
            }
        }
        Ok(())
    }

    fn create(&self, parent: Node<'_, '_>, w: &str) -> Result<String> {
        let own = self.namespace(w);
        let (name, declaration) = attr_prefix(parent, own);
        let element = if own == w {
            prefix(parent, w)?
        } else {
            format!("{name}:")
        };
        let mut result = format!("<{element}{}{declaration}", self.name);
        for (key, value) in self.pairs() {
            if let Some(value) = value {
                result.push_str(&format!(r#" {name}:{key}="{}""#, self.escaped(value)?));
            }
        }
        if self.name == "shd" {
            result.push_str(&format!(r#" {name}:val="clear""#));
        }
        result.push_str("/>");
        Ok(result)
    }
}

// Insert missing properties in schema order without moving existing children.
const PARAGRAPH_ORDER: &[&str] = &[
    "pStyle",
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "framePr",
    "widowControl",
    "numPr",
    "suppressLineNumbers",
    "pBdr",
    "shd",
    "tabs",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];
const RUN_ORDER: &[&str] = &[
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
    "ligatures",
    "rPrChange",
];

pub(super) fn update_format(
    parent: Node<'_, '_>,
    existing: Option<Node<'_, '_>>,
    w: &str,
    before: &Format,
    after: &Format,
) -> Result<String> {
    render(
        parent,
        existing,
        w,
        "rPr",
        &direct::changes(before, after)?,
        None,
    )
}

fn render(
    parent: Node<'_, '_>,
    existing: Option<Node<'_, '_>>,
    w: &str,
    name: &str,
    properties: &[Property],
    mark: Option<&Format>,
) -> Result<String> {
    let mut tail = String::new();
    let mut edits = Edits::default();
    let order = if name == "style" {
        styles::ORDER
    } else if name == "pPr" {
        PARAGRAPH_ORDER
    } else {
        RUN_ORDER
    };
    for property in properties {
        if let Some(pr) = existing {
            let own = property.namespace(w);
            if let Some(child) = unique(pr, own, property.name)? {
                property.update(child, own, &mut edits)?;
                continue;
            }
            if property.empty() {
                continue;
            }
            let pos = order
                .iter()
                .position(|&s| s == property.name)
                .ok_or(Error::Unrepresentable)?;
            let next = pr.children().find(|n| {
                n.tag_name().namespace() == Some(w)
                    && order[pos + 1..].contains(&n.tag_name().name())
            });
            if let Some(next) = next {
                let at = next.range().start;
                edits.replace(at..at, property.create(pr, w)?);
                continue;
            }
        }
        if !property.empty() {
            tail.push_str(&property.create(existing.unwrap_or(parent), w)?);
        }
    }
    if let Some(mark) = mark {
        let previous = existing
            .map(|pr| unique(pr, w, "rPr"))
            .transpose()?
            .flatten();
        let values = previous
            .map(|pr| direct::run(pr, w))
            .transpose()?
            .unwrap_or_default();
        let changes = direct::changes(&values, mark)?;
        if !changes.is_empty() {
            let replacement = render(
                existing.unwrap_or(parent),
                previous,
                w,
                "rPr",
                &changes,
                None,
            )?;
            if let Some(node) = previous {
                edits.replace(node.range(), replacement);
            } else if let Some(next) = existing.and_then(|pr| {
                pr.children().find(|n| {
                    n.tag_name().namespace() == Some(w)
                        && matches!(n.tag_name().name(), "sectPr" | "pPrChange")
                })
            }) {
                let at = next.range().start;
                edits.replace(at..at, replacement);
            } else {
                tail.push_str(&replacement);
            }
        }
    }
    if let Some(pr) = existing {
        if !tail.is_empty() {
            edits.append(pr, tail)?;
        }
        edits.apply_node(pr)
    } else {
        let prefix = prefix(parent, w)?;
        Ok(format!("<{prefix}{name}>{tail}</{prefix}{name}>"))
    }
}

pub(super) fn align_name(value: Alignment) -> &'static str {
    match value {
        Alignment::Start => "start",
        Alignment::End => "end",
        Alignment::Center => "center",
        Alignment::Justify => "both",
        Alignment::Distribute => "distribute",
    }
}

fn paragraph_changes(old: ParagraphFormat, new: ParagraphFormat) -> Result<Vec<Property>> {
    let mut changes = Vec::new();
    if old.alignment != new.alignment {
        let value = new.alignment.map(|v| align_name(v).to_owned());
        changes.push(Property {
            name: "jc",
            value,
            second: None,
        });
    }
    if old.heading_level != new.heading_level {
        if new.heading_level.is_some_and(|level| level.get() > 9) {
            return Err(Error::Unrepresentable);
        }
        changes.push(Property {
            name: "outlineLvl",
            value: new.heading_level.map(|level| (level.get() - 1).to_string()),
            second: None,
        });
    }
    Ok(changes)
}

fn patch_paragraph(
    p: Node<'_, '_>,
    w: &str,
    new: ParagraphFormat,
    style: Option<Option<String>>,
    mark: Option<&Format>,
    edits: &mut Edits,
) -> Result<()> {
    let mut changes = paragraph_changes(paragraph(p, w), new)?;
    if let Some(value) = style {
        changes.insert(
            0,
            Property {
                name: "pStyle",
                value,
                second: None,
            },
        );
    }
    if changes.is_empty() && mark.is_none() {
        return Ok(());
    }
    let existing = unique(p, w, "pPr")?;
    let updated = render(p, existing, w, "pPr", &changes, mark)?;
    if let Some(pr) = existing {
        edits.replace(pr.range(), updated);
    } else if let Some(first) = p.first_child() {
        let at = first.range().start;
        edits.replace(at..at, updated);
    } else {
        edits.append(p, updated)?;
    }
    Ok(())
}

pub(super) fn render_format(parent: Node<'_, '_>, w: &str, format: &Format) -> Result<String> {
    let mut xml = String::new();
    for property in run_properties(format)? {
        let element = property.create(parent, w)?;
        xml.try_reserve(element.len()).map_err(|_| Error::Limit)?;
        xml.push_str(&element);
    }
    Ok(xml)
}

/// Whether a run can state this format.
pub(crate) fn writes(format: &Format) -> bool {
    run_properties(format).is_ok()
}

fn run_properties(format: &Format) -> Result<Vec<Property>> {
    if crate::held::refuses(
        format,
        crate::FileFormat::Docx(crate::Conformance::Transitional),
    ) {
        return Err(Error::Unrepresentable);
    }
    let mut changes = Vec::new();
    if let Some(family) = &format.font_family {
        if family.trim().is_empty() || family.contains(['\t', '\n', '\r']) {
            return Err(Error::Unrepresentable);
        }
        changes.push(Property::set("rFonts", family));
    }
    for (value, names) in [(format.bold, ["b", "bCs"]), (format.italic, ["i", "iCs"])] {
        if let Some(value) = value {
            for name in names {
                changes.push(Property::set(name, if value { "1" } else { "0" }));
            }
        }
    }
    if let Some(value) = format.snap_to_grid {
        changes.push(Property::set("snapToGrid", if value { "1" } else { "0" }));
    }
    if let Some(value) = format.hidden {
        changes.push(Property::set("vanish", if value { "1" } else { "0" }));
    }
    if let Some([r, g, b]) = format.color_rgb {
        changes.push(Property::set("color", format!("{r:02X}{g:02X}{b:02X}")));
    }
    if format
        .width_percent
        .is_some_and(|w| !(1..=600).contains(&w))
        || format.kern.is_some_and(|value| value > i32::MAX as u32)
    {
        return Err(Error::Unrepresentable);
    }
    for (name, value) in [
        ("spacing", format.spacing.map(i64::from)),
        ("w", format.width_percent.map(i64::from)),
        ("kern", format.kern.map(i64::from)),
        ("position", format.position.map(i64::from)),
    ] {
        if let Some(n) = value {
            changes.push(Property::set(name, n.to_string()));
        }
    }
    if let Some(size) = format.font_size_hundredths_pt {
        let half_points = size.get() / 50;
        if !size.get().is_multiple_of(50) || !(2..=3277).contains(&half_points) {
            return Err(Error::Unrepresentable);
        }
        for name in ["sz", "szCs"] {
            changes.push(Property::set(name, half_points.to_string()));
        }
    }
    if let Some(rgb) = format.highlight_rgb {
        changes.push(direct::highlight(rgb));
    }
    for (name, value) in [
        ("caps", format.caps),
        ("smallCaps", format.small_caps),
        ("rtl", format.rtl),
    ] {
        if let Some(value) = value {
            changes.push(Property::set(name, if value { "1" } else { "0" }));
        }
    }
    if let Some(ligatures) = format.ligatures {
        changes.push(Property::set(
            "ligatures",
            direct::ligatures_name(ligatures),
        ));
    }
    if let Some(emphasis) = format.emphasis {
        changes.push(Property::set("em", direct::emphasis_name(emphasis)));
    }
    if let Some(strike) = format.strike {
        // Word keeps one of the two, and a run states both to turn off what its style has.
        for (name, kind) in [("strike", Strike::Single), ("dstrike", Strike::Double)] {
            let on = strike == kind;
            changes.push(Property::set(name, if on { "1" } else { "0" }));
        }
    }
    if format.underline.is_some() || format.underline_rgb.is_some() {
        let value = format.underline.map(direct::underline_name);
        let value = value
            .map(|name| name.ok_or(Error::Unrepresentable))
            .transpose()?;
        let hex = |[r, g, b]: [u8; 3]| format!("{r:02X}{g:02X}{b:02X}");
        changes.push(Property {
            name: "u",
            value: value.map(str::to_owned),
            second: Some(("color", format.underline_rgb.map(hex))),
        });
    }
    if let Some(script) = format.script {
        changes.push(Property::set(
            "vertAlign",
            match script {
                Script::Baseline => "baseline",
                Script::Superscript => "superscript",
                Script::Subscript => "subscript",
            },
        ));
    }
    if let Some(language) = &format.language {
        changes.push(Property::set("lang", language));
    }
    Ok(changes)
}

fn shell<'a>(node: Node<'a, '_>) -> Result<(&'a str, &'a str)> {
    let source = node.document().input_text();
    let first = node.first_child().ok_or(Error::Unrepresentable)?;
    let last = node.last_child().ok_or(Error::Unrepresentable)?;
    Ok((
        &source[node.range().start..first.range().start],
        &source[last.range().end..node.range().end],
    ))
}

fn space_header(node: Node<'_, '_>, header: &str) -> Result<String> {
    let mut edits = Edits::default();
    if let Some(space) = node.attribute_node(SPACE) {
        let range = space.range_value();
        let base = node.range().start;
        edits.replace(range.start - base..range.end - base, "preserve".into());
    } else {
        let at = header.len() - 1;
        edits.replace(at..at, r#" xml:space="preserve""#.into());
    }
    edits.apply(header)
}

fn charge(budget: &mut usize, count: usize) -> Result<()> {
    *budget = budget.checked_sub(count).ok_or(Error::Limit)?;
    Ok(())
}

pub(super) fn format_bytes(format: &Format) -> usize {
    format.font_family.as_ref().map_or(0, String::len)
        + format.language.as_ref().map_or(0, String::len)
}

pub(super) struct Split {
    pub(super) at: usize,
    pub(super) properties: String,
}

fn split_text(
    segment: &Segment<'_, '_>,
    splits: &[Split],
    restart: &str,
    budget: &mut usize,
) -> Result<String> {
    let node = segment.node;
    let child = node
        .first_child()
        .filter(Node::is_text)
        .ok_or(Error::Unrepresentable)?;
    let (header, footer) = shell(node)?;
    let input = raw(child);
    if node.last_child() != Some(child) || input.contains('<') || !footer.starts_with("</") {
        return Err(Error::Unrepresentable);
    }
    let decoded = child.text().ok_or(Error::InvalidXml)?;
    let preserve = preserves_space(node)?;
    let visible = if preserve {
        decoded
    } else {
        decoded.trim_matches(xml_space)
    };
    if visible.len() != segment.bytes.len() {
        return Err(Error::Unrepresentable);
    }
    let margin = decoded.find(visible).ok_or(Error::Unrepresentable)?;
    let mut offset = runs::raw_offset(input, decoded, margin).ok_or(Error::Unrepresentable)?;
    let mut start = 0;
    let mut output = String::new();
    let spaced = if preserve {
        String::new()
    } else {
        space_header(node, header)?
    };
    for index in 0..=splits.len() {
        let end = splits
            .get(index)
            .map_or(visible.len(), |split| split.at - segment.bytes.start);
        let part = visible.get(start..end).ok_or(Error::Unrepresentable)?;
        let len =
            runs::raw_offset(&input[offset..], part, part.len()).ok_or(Error::Unrepresentable)?;
        let next = offset + len;
        let exposed = !preserve && (part.starts_with(xml_space) || part.ends_with(xml_space));
        let mut push = |open: &str, body: &str| -> Result<()> {
            charge(budget, open.len() + body.len() + footer.len())?;
            output.push_str(open);
            output.push_str(body);
            output.push_str(footer);
            Ok(())
        };
        // Keep discarded margins separate when a split exposes a visible space.
        if exposed && start == 0 && offset != 0 {
            push(header, &input[..offset])?;
        }
        let left = if !exposed && start == 0 { 0 } else { offset };
        let right = if !exposed && end == visible.len() {
            input.len()
        } else {
            next
        };
        push(if exposed { &spaced } else { header }, &input[left..right])?;
        if exposed && end == visible.len() && next < input.len() {
            push(header, &input[next..])?;
        }
        if let Some(split) = splits.get(index) {
            charge(budget, restart.len())?;
            output.push_str(restart);
            output.push_str(&split.properties);
        }
        offset = next;
        start = end;
    }
    Ok(output)
}

struct SpanSource<'a> {
    model: &'a Model,
    formats: &'a [TextFormat],
    characters: &'a [CharacterStyle],
}

fn named(model: &Model, id: StyleId) -> Result<String> {
    Ok(model
        .named_style(id)?
        .ok_or(Error::Unrepresentable)?
        .key
        .clone())
}

fn patch_run(
    p: Node<'_, '_>,
    run: Node<'_, '_>,
    w: &str,
    segments: &[Segment<'_, '_>],
    source: &SpanSource<'_>,
    budget: &mut usize,
    edits: &mut Edits,
) -> Result<()> {
    let pr = unique(run, w, "rPr")?;
    let start = segments[0].bytes.start;
    let end = segments[segments.len() - 1].bytes.end;
    let original = pr.map_or("", raw);
    let mut splits: Vec<Split> = Vec::new();
    let mut transition = |at, properties: &str| -> Result<()> {
        let previous = splits.last().map_or(original, |s| s.properties.as_str());
        if previous != properties {
            charge(budget, properties.len())?;
            splits.push(Split {
                at,
                properties: properties.to_owned(),
            });
        }
        Ok(())
    };
    let current = pr
        .map(|pr| direct::run(pr, w))
        .transpose()?
        .unwrap_or_default();
    let current_style = pr
        .map(|pr| direct::style(source.model, pr, w, StyleKind::Character))
        .transpose()?
        .flatten();
    let mut at = start;
    while at < end {
        let mut next = end;
        let format = source
            .formats
            .get(source.formats.partition_point(|f| f.bytes.end <= at))
            .filter(|f| {
                if f.bytes.start > at {
                    next = next.min(f.bytes.start);
                    false
                } else {
                    next = next.min(f.bytes.end);
                    true
                }
            });
        let style = source
            .characters
            .get(source.characters.partition_point(|c| c.bytes.end <= at))
            .filter(|c| {
                if c.bytes.start > at {
                    next = next.min(c.bytes.start);
                    false
                } else {
                    next = next.min(c.bytes.end);
                    true
                }
            })
            .map(|c| c.style);
        let empty = Format::default();
        let target = format.map_or(&empty, |f| &f.format);
        if &current == target && style == current_style {
            transition(at, original)?;
        } else {
            let changes = look_changes(pr, w, source.model, (Some(target), style))?;
            let text = render(run, pr, w, "rPr", &changes, None)?;
            transition(at, &text)?;
        }
        at = next;
    }
    if splits.is_empty() {
        return Ok(());
    }
    if pr.is_some() && pr != run.first_element_child() || !reachable(p, run, w)? {
        return Err(Error::Unrepresentable);
    }
    let whole = splits.len() == 1 && splits[0].at == start;
    let simple =
        |n: Node<'_, '_>| Some(n) == pr || n.has_tag_name((w, "t")) || super::simple_content(n, w);
    if !whole && !run.children().all(simple) {
        return Err(Error::Unrepresentable);
    }
    let mut splits = splits.as_slice();
    if let Some(first) = splits.first().filter(|s| s.at == start) {
        let at = run
            .first_child()
            .ok_or(Error::Unrepresentable)?
            .range()
            .start;
        edits.replace(pr.map_or(at..at, |n| n.range()), first.properties.clone());
        splits = &splits[1..];
    }
    split_run(run, w, segments, splits, budget, edits)
}

/// Whether text of the paragraph itself stands in a branch for some programs. A box in a run does not.
fn branches(p: Node<'_, '_>, w: &str) -> Result<bool> {
    if !p.descendants().any(wrapper) {
        return Ok(false);
    }
    let text = collect(p, w)?.segments;
    Ok(text.iter().any(|segment| {
        let mut outer = segment.node.ancestors().take_while(|n| *n != p);
        outer.any(wrapper)
    }))
}

/// Whether a run can change its look where it stands in the paragraph.
fn reachable(p: Node<'_, '_>, run: Node<'_, '_>, w: &str) -> Result<bool> {
    for node in run.ancestors().skip(1).take_while(|n| *n != p) {
        let name = node.tag_name().name();
        if node.tag_name().namespace() != Some(w)
            || !matches!(
                name,
                "hyperlink" | "fldSimple" | "sdt" | "sdtContent" | "smartTag"
            )
            || name == "sdt" && super::controls::content_locked(node, w)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A complex field that begins and ends in one paragraph.
struct Field<'a, 'i> {
    /// Runs with its marks and its instruction, but without visible text.
    marks: Vec<Node<'a, 'i>>,
    result: Range<usize>,
}

fn whole_fields<'a, 'i>(
    p: Node<'a, 'i>,
    w: &str,
    segments: &[Segment<'_, '_>],
) -> Vec<Field<'a, 'i>> {
    let run = |n: Node<'a, 'i>| n.parent_element().filter(|r| r.has_tag_name((w, "r")));
    let shown = |r: &Node<'_, '_>| segments.iter().any(|s| s.node.parent_element() == Some(*r));
    let mut open = Vec::new();
    let mut found = Vec::new();
    for mark in (p.descendants()).filter(|n| n.has_tag_name((w, "fldChar")) && xml::selected(*n)) {
        match mark.attribute((w, "fldCharType")) {
            Some("begin") => open.push((mark, None)),
            Some("separate") => {
                if let Some((_, middle)) = open.last_mut() {
                    *middle = Some(mark);
                }
            }
            Some("end") => {
                let Some((begin, Some(middle))) = open.pop() else {
                    continue;
                };
                let (Some(first), Some(last), Some(end)) = (run(begin), run(middle), run(mark))
                else {
                    continue;
                };
                let code = first.range().start..last.range().end;
                let inside = |r: &Node<'_, '_>| {
                    r.has_tag_name((w, "r"))
                        && code.start <= r.range().start
                        && r.range().end <= code.end
                };
                let marks = p.descendants().filter(inside).chain([end]);
                let marks = marks.filter(|r| !shown(r)).collect();
                let mut text = segments.iter().filter(|s| {
                    let at = s.node.range().start;
                    middle.range().end <= at && at < mark.range().start && !s.bytes.is_empty()
                });
                if let Some(first) = text.next() {
                    let end = text.next_back().unwrap_or(first).bytes.end;
                    let result = first.bytes.start..end;
                    found.push(Field { marks, result });
                }
            }
            _ => {}
        }
    }
    found
}

/// The one look that all text of this range has, or none when it has several.
fn uniform<'s>(
    source: &SpanSource<'s>,
    bytes: &Range<usize>,
) -> Option<(Option<&'s Format>, Option<StyleId>)> {
    let whole = |r: &Range<usize>| r.start <= bytes.start && bytes.end <= r.end;
    let touches = |r: &Range<usize>| r.start < bytes.end && bytes.start < r.end;
    let format = source.formats.iter().find(|f| touches(&f.bytes));
    let style = source.characters.iter().find(|c| touches(&c.bytes));
    (format.is_none_or(|f| whole(&f.bytes)) && style.is_none_or(|c| whole(&c.bytes)))
        .then(|| (format.map(|f| &f.format), style.map(|c| c.style)))
}

/// The marks of a field take the change that its whole result gets, because Word gives a new result
/// the look of its instruction.
fn patch_marks(
    p: Node<'_, '_>,
    w: &str,
    segments: &[Segment<'_, '_>],
    source: &SpanSource<'_>,
    edits: &mut Edits,
) -> Result<()> {
    let mut done = BTreeSet::new();
    for field in whole_fields(p, w, segments) {
        let Some((format, style)) = uniform(source, &field.result) else {
            continue;
        };
        let text =
            (segments.iter()).find(|s| !s.bytes.is_empty() && s.bytes.start >= field.result.start);
        let run = text.and_then(|s| s.node.parent_element());
        let pr = run.map(|run| unique(run, w, "rPr")).transpose()?.flatten();
        let changes = look_changes(pr, w, source.model, (format, style))?;
        if changes.is_empty() {
            continue;
        }
        for mark in field.marks {
            if !done.insert(mark.range().start) {
                continue;
            }
            let pr = unique(mark, w, "rPr")?;
            let first = mark.first_element_child();
            if pr.is_some() && pr != first || !reachable(p, mark, w)? {
                return Err(Error::Unrepresentable);
            }
            let at = first.ok_or(Error::Unrepresentable)?.range().start;
            let text = render(mark, pr, w, "rPr", &changes, None)?;
            edits.replace(pr.map_or(at..at, |n| n.range()), text);
        }
    }
    Ok(())
}

/// What has to change in the properties of a run to give it this look.
fn look_changes(
    pr: Option<Node<'_, '_>>,
    w: &str,
    model: &Model,
    (format, style): (Option<&Format>, Option<StyleId>),
) -> Result<Vec<Property>> {
    let current = pr.map(|pr| direct::run(pr, w)).transpose()?;
    let old = pr.map(|pr| direct::style(model, pr, w, StyleKind::Character));
    let empty = Format::default();
    let mut changes = direct::changes(&current.unwrap_or_default(), format.unwrap_or(&empty))?;
    if old.transpose()?.flatten() != style {
        let value = style.map(|id| named(model, id)).transpose()?;
        let property = Property {
            name: "rStyle",
            value,
            second: None,
        };
        changes.insert(0, property);
    }
    Ok(changes)
}

pub(super) fn split_run(
    run: Node<'_, '_>,
    w: &str,
    segments: &[Segment<'_, '_>],
    mut splits: &[Split],
    budget: &mut usize,
    edits: &mut Edits,
) -> Result<()> {
    if splits.is_empty() {
        return Ok(());
    }
    if run.descendants().any(|n| {
        n.attributes().any(|a| {
            matches!(
                a.name(),
                "id" | "ref" | "href" | "link" | "embed" | "target"
            )
        })
    }) {
        return Err(Error::Unrepresentable);
    }
    let (header, footer) = shell(run)?;
    let restart = format!("{footer}{header}");
    for segment in segments {
        if segment.bytes.is_empty() {
            continue;
        }
        if let Some(first) = splits.first().filter(|s| s.at == segment.bytes.start) {
            let at = segment.node.range().start;
            charge(budget, restart.len())?;
            edits.replace(at..at, format!("{restart}{}", first.properties));
            splits = &splits[1..];
        }
        let count = splits.partition_point(|s| s.at < segment.bytes.end);
        if count > 0 {
            if !segment.node.has_tag_name((w, "t")) {
                return Err(Error::Unrepresentable);
            }
            let fragment = split_text(segment, &splits[..count], &restart, budget)?;
            edits.replace(segment.node.range(), fragment);
            splits = &splits[count..];
        }
    }
    if !splits.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn patch_text(
    p: Node<'_, '_>,
    w: &str,
    text: &str,
    source: &SpanSource<'_>,
    budget: &mut usize,
    edits: &mut Edits,
) -> Result<()> {
    let paragraph = collect(p, w)?;
    if paragraph.text != text
        || source
            .formats
            .last()
            .is_some_and(|f| f.bytes.end > text.len())
    {
        return Err(Error::Unrepresentable);
    }
    for group in paragraph
        .segments
        .chunk_by(|a, b| a.node.parent_element() == b.node.parent_element())
    {
        let start = group[0].bytes.start;
        let end = group[group.len() - 1].bytes.end;
        if start == end {
            continue;
        }
        let run = group[0].node.parent_element().ok_or(Error::InvalidXml)?;
        if !run.has_tag_name((w, "r")) {
            return Err(Error::Unrepresentable);
        }
        patch_run(p, run, w, group, source, budget, edits)?;
    }
    patch_marks(p, w, &paragraph.segments, source, edits)
}

pub(super) struct Difference {
    paragraph: bool,
    mark: bool,
    style: bool,
    text: bool,
}
impl Difference {
    pub(super) fn any(&self) -> bool {
        self.paragraph || self.style || self.text || self.mark
    }
}

/// What differs in a paragraph that both states have, apart from its text.
pub(super) fn paragraph_difference(
    before: &Model,
    after: &Model,
    id: ObjectId,
) -> Result<Difference> {
    Ok(Difference {
        text: false,
        ..difference(before, Some(id), after, id)?
    })
}

/// Writes the style and the format of a paragraph into its properties.
pub(super) fn write_paragraph(
    p: Node<'_, '_>,
    w: &str,
    model: &Model,
    (style, format): (Option<StyleId>, ParagraphFormat),
    edits: &mut Edits,
) -> Result<()> {
    let style = style.map(|id| named(model, id)).transpose()?;
    patch_paragraph(p, w, format, Some(style), None, edits)
}

pub(super) fn difference(
    before: &Model,
    source: Option<ObjectId>,
    after: &Model,
    id: ObjectId,
) -> Result<Difference> {
    let format = after.paragraph_format(id)?;
    let style = after.object_style(id)?;
    let runs = after.text_formats(id)?;
    let characters = &after.paragraph_properties(id)?.characters;
    let mark = &after.paragraph_properties(id)?.mark;
    Ok(if let Some(original) = source {
        Difference {
            paragraph: before.paragraph_format(original)? != format,
            mark: &before.paragraph_properties(original)?.mark != mark,
            style: before.object_style(original)? != style,
            text: before.text_formats(original)? != runs
                || before.paragraph_properties(original)?.characters != *characters,
        }
    } else {
        Difference {
            paragraph: format != ParagraphFormat::default(),
            mark: *mark != Format::default(),
            style: style.is_some(),
            text: !runs.is_empty() || !characters.is_empty(),
        }
    })
}

// Formatting ranges refer to the text after all replacements, including inserted runs.
pub(super) fn write_changed(
    source: &str,
    class: Conformance,
    model: &Model,
    units: &[ObjectId],
    changes: &BTreeMap<ObjectId, Difference>,
) -> Result<String> {
    let document = xml::parse(source)?;
    let body = super::body(document.root_element(), class)?;
    let w = class.word();
    let mut paragraphs = super::paragraphs(body, w);
    let mut edits = Edits::default();
    let mut budget = MAX_EXPANDED_BYTES;
    for &id in units {
        if matches!(model.object(id)?, Object::Table(_)) {
            continue;
        }
        let p = paragraphs.next().ok_or(Error::Unrepresentable)?;
        if matches!(model.object(id)?, Object::Drawing(_) | Object::Equation(_)) {
            continue;
        }
        let Some(diff) = changes.get(&id) else {
            continue;
        };
        // Fields and open changes do not stand in the way of another format of the paragraph.
        let tracked = |n| super::review::tracked(n, w) && !super::boxes::inside(n, p);
        if p.ancestors().any(wrapper)
            || diff.text && (branches(p, w)? || p.descendants().any(tracked))
        {
            return Err(Error::Unrepresentable);
        }
        if diff.paragraph || diff.style || diff.mark {
            let style = if diff.style {
                Some(
                    model
                        .object_style(id)?
                        .map(|id| named(model, id))
                        .transpose()?,
                )
            } else {
                None
            };
            let mark = diff.mark.then_some(&model.paragraph_properties(id)?.mark);
            patch_paragraph(p, w, model.paragraph_format(id)?, style, mark, &mut edits)?;
        }
        if diff.text {
            let spans = SpanSource {
                model,
                formats: model.text_formats(id)?,
                characters: &model.paragraph_properties(id)?.characters,
            };
            patch_text(
                p,
                w,
                model_text(model, id)?,
                &spans,
                &mut budget,
                &mut edits,
            )?;
        }
    }
    if paragraphs.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    edits.apply(source)
}

#[cfg(test)]
mod tests;
