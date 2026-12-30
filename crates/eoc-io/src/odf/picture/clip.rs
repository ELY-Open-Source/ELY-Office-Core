use std::collections::BTreeSet;

use eoc_model::{Crop, Drawing};
use roxmltree::Node;

use super::{DRAW, GraphicStyles, OFFICE, PRESENTATION, placement::Attributes, slides};
use crate::odf::{STYLE, text::FO};
use crate::xml::{Edits, escape};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(super) fn style_key<'a>(frame: Node<'a, '_>) -> (&'static str, &'a str) {
    if let Some(name) = frame.attribute((PRESENTATION, "style-name")) {
        ("presentation", name)
    } else {
        (
            "graphic",
            frame.attribute((DRAW, "style-name")).unwrap_or(""),
        )
    }
}

pub(super) fn properties<'a, 'i>(style: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut values = style
        .children()
        .filter(|n| n.has_tag_name((STYLE, "graphic-properties")));
    let first = values.next();
    if values.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(first)
}

fn inherited<'a>(graphics: &GraphicStyles<'a, '_>, family: &str, name: &str) -> Result<&'a str> {
    let mut name = name;
    let mut seen = BTreeSet::new();
    loop {
        let Some(style) = graphics.get(&(family, name)) else {
            return if name.is_empty() {
                Ok("auto")
            } else {
                Err(Error::Unrepresentable)
            };
        };
        let style = style.ok_or(Error::Unrepresentable)?;
        if !seen.insert(name) {
            return Err(Error::Unrepresentable);
        }
        if let Some(clip) = properties(style)?.and_then(|n| n.attribute((FO, "clip"))) {
            return Ok(clip.trim());
        }
        if name.is_empty() {
            return Ok("auto");
        }
        name = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
    }
}

fn inset(value: &str, extent: u64) -> Result<u32> {
    if matches!(value, "auto" | "0") {
        return Ok(0);
    }
    if extent == 0 || value.ends_with("px") {
        return Err(Error::Unrepresentable);
    }
    let length = slides::scaled_emu(value, Crop::SCALE)?;
    if length < 0 {
        return Err(Error::Unrepresentable);
    }
    let extent = i128::from(extent);
    u32::try_from((length + extent / 2) / extent).map_err(|_| Error::Unrepresentable)
}

pub(super) fn read(
    frame: Node<'_, '_>,
    graphics: &GraphicStyles<'_, '_>,
    width: u64,
    height: u64,
) -> Result<Crop> {
    let (family, name) = style_key(frame);
    let value = inherited(graphics, family, name)?;
    if value == "auto" {
        return Ok(Crop::default());
    }
    let rect = value
        .strip_prefix("rect")
        .map(str::trim_start)
        .and_then(|s| s.strip_prefix('('))
        .and_then(|s| s.strip_suffix(')'))
        .ok_or(Error::Unrepresentable)?;
    let fields: Vec<_> = if rect.contains(',') {
        rect.split(',').map(str::trim).take(5).collect()
    } else {
        rect.split_ascii_whitespace().take(5).collect()
    };
    let [top, right, bottom, left] = fields.as_slice() else {
        return Err(Error::Unrepresentable);
    };
    Crop::new(
        inset(left, width)?,
        inset(top, height)?,
        inset(right, width)?,
        inset(bottom, height)?,
    )
    .map_err(|_| Error::Unrepresentable)
}

fn distance(inset: u32, extent: u64) -> String {
    // Keep sub-EMU offsets so a small frame can round-trip all five digits of a crop.
    const DECIMALS: u128 = 100_000_000_000;
    let divisor = u128::from(Crop::SCALE) * 360_000;
    let n = (u128::from(inset) * u128::from(extent) * DECIMALS + divisor / 2) / divisor;
    format!("{}.{:011}cm", n / DECIMALS, n % DECIMALS)
}

fn rectangle(drawing: &Drawing, crop: Crop) -> String {
    if crop == Crop::default() {
        return "auto".to_owned();
    }
    format!(
        "rect({}, {}, {}, {})",
        distance(crop.top(), drawing.height_emu),
        distance(crop.right(), drawing.width_emu),
        distance(crop.bottom(), drawing.height_emu),
        distance(crop.left(), drawing.width_emu),
    )
}

fn attribute(
    node: Node<'_, '_>,
    ns: &str,
    key: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(attr) = node.attribute_node((ns, key)) {
        edits.replace(attr.range_value(), escape(value)?);
        return Ok(());
    }
    let raw = &node.document().input_text()[node.range()];
    let at = node.range().start
        + raw
            .find([' ', '\t', '\r', '\n', '/', '>'])
            .ok_or(Error::InvalidXml)?;
    let (prefix, declaration) = if let Some(prefix) = node.lookup_prefix(ns) {
        (prefix.to_owned(), String::new())
    } else {
        let prefix = (0..=u16::MAX)
            .map(|n| format!("eoc{n}"))
            .find(|p| node.lookup_namespace_uri(Some(p)).is_none())
            .ok_or(Error::Limit)?;
        let declaration = format!(r#" xmlns:{prefix}="{ns}""#);
        (prefix, declaration)
    };
    edits.replace(
        at..at,
        format!(r#"{declaration} {prefix}:{key}="{}""#, escape(value)?),
    );
    Ok(())
}

fn clone_style(
    style: Node<'_, '_>,
    name: &str,
    clip: &str,
    props: &str,
    layout: Option<&Attributes>,
) -> Result<String> {
    if style.descendants().filter(Node::is_element).any(|n| {
        n.attributes()
            .any(|attr| matches!(attr.name(), "id" | "display-name" | "href"))
    }) {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    attribute(style, STYLE, "name", name, &mut edits)?;
    if let Some(node) = properties(style)? {
        if let Some(layout) = layout {
            layout.patch(node, &mut edits)?;
        } else {
            attribute(node, FO, "clip", clip, &mut edits)?;
        }
    } else if let Some(first) = style.first_element_child() {
        let at = first.range().start;
        edits.replace(at..at, props.to_owned());
    } else {
        edits.append(style, props.to_owned())?;
    }
    edits.apply_node(style)
}

pub(super) struct Styles {
    names: BTreeSet<String>,
    next: u32,
    pub(super) xml: String,
}

impl Styles {
    pub(super) fn new(root: Node<'_, '_>, sheet: Option<Node<'_, '_>>) -> Self {
        let names = [Some(root), sheet]
            .into_iter()
            .flatten()
            .flat_map(|node| node.descendants())
            .flat_map(|n| n.attributes())
            .filter(|attr| matches!(attr.name(), "name" | "style-name" | "parent-style-name"))
            .map(|a| a.value().to_owned())
            .collect();
        Self {
            names,
            next: 0,
            xml: String::new(),
        }
    }

    pub(super) fn define(
        &mut self,
        graphics: &GraphicStyles<'_, '_>,
        frame: Option<Node<'_, '_>>,
        drawing: &Drawing,
        crop: Crop,
        mut layout: Option<Attributes>,
    ) -> Result<String> {
        let (family, old) = frame.map(style_key).unwrap_or(("graphic", ""));
        if layout.is_none()
            && frame.is_none()
            && crop == Crop::default()
            && inherited(graphics, family, old)? == "auto"
        {
            return Ok(String::new());
        }
        let name = loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let value = format!("eocPicture{}", self.next);
            if !self.names.contains(&value) {
                break value;
            }
        };
        let clip = rectangle(drawing, crop);
        let props = if let Some(attributes) = &mut layout {
            attributes.set(FO, "clip", clip.as_str());
            format!(
                r#"<style:graphic-properties xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:draw="{DRAW}"{}/>"#,
                attributes.xml()?
            )
        } else {
            format!(
                r#"<style:graphic-properties xmlns:style="{STYLE}" xmlns:fo="{FO}" fo:clip="{clip}"/>"#
            )
        };
        let xml = if let Some(Some(style)) = graphics.get(&(family, old))
            && style
                .parent_element()
                .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")))
        {
            clone_style(*style, &name, &clip, &props, layout.as_ref())?
        } else {
            let parent = if old.is_empty() {
                String::new()
            } else {
                format!(r#" style:parent-style-name="{}""#, escape(old)?)
            };
            format!(
                r#"<style:style xmlns:style="{STYLE}" style:family="{family}" style:name="{name}"{parent}>{props}</style:style>"#
            )
        };
        if xml.len() > MAX_EXPANDED_BYTES - self.xml.len() {
            return Err(Error::Limit);
        }
        self.xml.try_reserve(xml.len()).map_err(|_| Error::Limit)?;
        self.xml.push_str(&xml);
        Ok(name)
    }
}

pub(super) fn assign(frame: Node<'_, '_>, name: &str, edits: &mut Edits) -> Result<()> {
    let ns = if frame.has_attribute((PRESENTATION, "style-name")) {
        PRESENTATION
    } else {
        DRAW
    };
    attribute(frame, ns, "style-name", name, edits)
}
