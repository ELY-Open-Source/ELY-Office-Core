use super::*;
use crate::sheet::Face;
use crate::xml::Edits;
use eoc_model::{ConditionalStyle, Format, RuleSettings};
use std::collections::BTreeMap;

pub(super) fn rgb(node: Node<'_, '_>) -> Option<[u8; 3]> {
    if node.attributes().len() != 1 || node.children().any(|n| n.is_element()) {
        return None;
    }
    let hex = node.attribute("rgb")?;
    if hex.len() != 8 {
        return None;
    }
    let [a, r, g, b] = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
    matches!(a, 0 | 255).then_some([r, g, b])
}

pub(super) fn color([r, g, b]: [u8; 3]) -> String {
    format!("FF{r:02X}{g:02X}{b:02X}")
}

fn parse_style(node: Node<'_, '_>) -> Option<ConditionalStyle> {
    let mut style = ConditionalStyle::default();
    let ns = node.tag_name().namespace();
    if node.attributes().len() != 0 {
        return None;
    }
    let mut font = false;
    for item in node.children().filter(Node::is_element) {
        if item.tag_name().namespace() != ns || item.attributes().len() != 0 {
            return None;
        }
        match item.tag_name().name() {
            "font" if !font => {
                font = true;
                for p in item.children().filter(Node::is_element) {
                    if p.tag_name().namespace() != ns {
                        return None;
                    }
                    let target = match p.tag_name().name() {
                        "b" => &mut style.font.bold,
                        "i" => &mut style.font.italic,
                        "color" if style.font.color_rgb.is_none() => {
                            style.font.color_rgb = Some(rgb(p)?);
                            continue;
                        }
                        "u" if style.font.underline.is_none() => {
                            style.font.underline = Some(Face::line(p).ok()?);
                            continue;
                        }
                        "strike" if style.font.strike.is_none() => {
                            style.font.strike = Some(Face::crossed(p).ok()?);
                            continue;
                        }
                        _ => return None,
                    };
                    if target.is_some()
                        || p.attributes()
                            .any(|a| a.namespace().is_some() || a.name() != "val")
                        || p.children().any(|n| n.is_element())
                    {
                        return None;
                    }
                    *target = Some(
                        super::super::constraints::flag(p, "val")
                            .ok()?
                            .unwrap_or(true),
                    );
                }
            }
            "fill" if style.fill_rgb.is_none() => {
                let mut inner = item.children().filter(Node::is_element);
                let pattern = inner.next()?;
                if inner.next().is_some()
                    || pattern.tag_name().namespace() != ns
                    || pattern.tag_name().name() != "patternFill"
                    || pattern
                        .attributes()
                        .any(|a| a.namespace().is_some() || a.name() != "patternType")
                    || !matches!(pattern.attribute("patternType"), None | Some("solid"))
                {
                    return None;
                }
                let mut colors = pattern.children().filter(Node::is_element);
                let value = colors.next()?;
                if colors.next().is_some()
                    || value.tag_name().namespace() != ns
                    || !(value.tag_name().name() == "bgColor"
                        || (value.tag_name().name() == "fgColor"
                            && pattern.attribute("patternType") == Some("solid")))
                {
                    return None;
                }
                style.fill_rgb = Some(rgb(value)?);
            }
            _ => return None,
        }
    }
    Some(style)
}

fn encode(style: &ConditionalStyle, ns: &str) -> Result<String> {
    let font = &style.font;
    if *font
        != (Format {
            bold: font.bold,
            italic: font.italic,
            color_rgb: font.color_rgb,
            underline: font.underline,
            strike: font.strike,
            ..Format::default()
        })
    {
        return Err(Error::Unrepresentable);
    }
    let mut xml = format!(r#"<dxf xmlns="{ns}">"#);
    if *font != Format::default() {
        xml.push_str("<font>");
        for (name, setting) in [("b", font.bold), ("i", font.italic)] {
            if let Some(value) = setting {
                xml.push_str(&format!(r#"<{name} val="{}"/>"#, u8::from(value)));
            }
        }
        xml.push_str(&Face::line_elements(font)?);
        if let Some(value) = font.color_rgb {
            xml.push_str(&format!(r#"<color rgb="{}"/>"#, color(value)));
        }
        xml.push_str("</font>");
    }
    if let Some(fill) = style.fill_rgb {
        xml.push_str(&format!(
            r#"<fill><patternFill><bgColor rgb="{}"/></patternFill></fill>"#,
            color(fill)
        ));
    }
    xml.push_str("</dxf>");
    Ok(xml)
}

// The source index is stable even when the corresponding differential style is opaque.
#[derive(Default)]
pub(in crate::sheet) struct Differentials {
    count: u32,
    values: BTreeMap<u32, ConditionalStyle>,
    indices: BTreeMap<ConditionalStyle, u32>,
    added: String,
}

impl Differentials {
    fn register(&mut self, value: Option<ConditionalStyle>) -> Result<()> {
        let index = self.count;
        self.count = index.checked_add(1).ok_or(Error::Limit)?;
        if let Some(style) = value {
            if self.values.len() >= crate::MAX_EXPANDED_BYTES / (2 * size_of::<ConditionalStyle>())
            {
                return Err(Error::Limit);
            }
            self.indices.entry(style.clone()).or_insert(index);
            self.values.insert(index, style);
        }
        Ok(())
    }

    pub(in crate::sheet) fn read(root: Option<Node<'_, '_>>) -> Result<Self> {
        let mut registry = Self::default();
        if let Some(root) = root
            && let Some(list) = child(root, "dxfs")?
        {
            for dxf in children(list, "dxf") {
                registry.register(parse_style(dxf))?;
            }
        }
        Ok(registry)
    }

    pub(super) fn style(&self, index: u32) -> Result<&ConditionalStyle> {
        // A dangling source index must not bind to a later addition to the style sheet.
        if index >= self.count {
            return Err(Error::Unrepresentable);
        }
        self.values.get(&index).ok_or(Error::Unsupported)
    }

    pub(super) fn index(&self, style: &ConditionalStyle) -> Result<u32> {
        self.indices
            .get(style)
            .copied()
            .ok_or(Error::Unrepresentable)
    }

    pub(in crate::sheet) fn output(
        root: Option<Node<'_, '_>>,
        ns: &str,
        model: &Model,
    ) -> Result<Self> {
        let mut registry = Self::read(root)?;
        for &id in model.order() {
            let Object::Table(sheet) = model.object(id)? else {
                continue;
            };
            for rule in &sheet.annotations().rules {
                let RuleSettings::Conditional(options) = &rule.settings else {
                    continue;
                };
                let value = &options.style;
                if *value == ConditionalStyle::default() || registry.indices.contains_key(value) {
                    continue;
                }
                registry.added.push_str(&encode(value, ns)?);
                if registry.added.len() > crate::MAX_EXPANDED_BYTES {
                    return Err(Error::Limit);
                }
                registry.register(Some(value.clone()))?;
            }
        }
        Ok(registry)
    }

    pub(in crate::sheet) fn changed(&self) -> bool {
        !self.added.is_empty()
    }

    pub(in crate::sheet) fn apply(self, xml: String) -> Result<String> {
        if !self.changed() {
            return Ok(xml);
        }
        let tree = xml::parse(&xml)?;
        let root = tree.root_element();
        let ns = root.tag_name().namespace().ok_or(Error::InvalidXml)?;
        let mut edits = Edits::default();
        if let Some(list) = child(root, "dxfs")? {
            if list
                .children()
                .filter(Node::is_element)
                .any(|n| !n.has_tag_name((ns, "dxf")))
            {
                return Err(Error::Unrepresentable);
            }
            if let Some(count) = list.attribute_node("count") {
                edits.replace(count.range_value(), self.count.to_string());
            }
            edits.append(list, self.added)?;
        } else {
            let list = format!(
                r#"<dxfs xmlns="{ns}" count="{}">{}</dxfs>"#,
                self.count, self.added
            );
            if let Some(next) = root.children().find(|n| {
                n.tag_name().namespace() == Some(ns)
                    && matches!(n.tag_name().name(), "tableStyles" | "colors" | "extLst")
            }) {
                let at = next.range().start;
                edits.replace(at..at, list);
            } else {
                edits.append(root, list)?;
            }
        }
        let result = edits.apply(&xml)?;
        let check = xml::parse(&result)?;
        let actual = Self::read(Some(check.root_element()))?;
        if actual.count != self.count || actual.values != self.values {
            return Err(Error::Unrepresentable);
        }
        Ok(result)
    }
}
