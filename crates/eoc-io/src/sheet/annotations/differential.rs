use super::*;
use crate::sheet::styles::{
    Colors, rule_borders, rule_borders_xml, rule_fill, rule_fill_xml, stated_color,
};
use crate::sheet::{Face, constraints::flag, strings};
use crate::xml::Edits;
use eoc_model::{ConditionalStyle, Format, RuleBorders, RuleSettings, SheetColor};
use std::collections::BTreeMap;

/// The look that a differential format gives to a cell. What Excel does not use in a rule is left out.
fn parse_style(node: Node<'_, '_>, colors: &Colors) -> Result<ConditionalStyle> {
    let mut style = ConditionalStyle::default();
    for item in node.children().filter(Node::is_element) {
        match item.tag_name().name() {
            "font" => font(item, colors, &mut style)?,
            "numFmt" => {
                let code = item.attribute("formatCode").ok_or(Error::InvalidXml)?;
                style.number_format = Some(strings::decode(code)?);
            }
            "fill" => style.fill = rule_fill(item, colors)?,
            "border" => *style.borders = rule_borders(item, colors)?,
            _ => {}
        }
    }
    Ok(style)
}

fn font(node: Node<'_, '_>, colors: &Colors, style: &mut ConditionalStyle) -> Result<()> {
    for part in node.children().filter(Node::is_element) {
        let set = || -> Result<Option<bool>> { Ok(Some(flag(part, "val")?.unwrap_or(true))) };
        match part.tag_name().name() {
            "b" => style.font.bold = set()?,
            "i" => style.font.italic = set()?,
            "u" => style.font.underline = Some(Face::line(part)?),
            "strike" => style.font.strike = Some(Face::crossed(part)?),
            "color" => match colors.stated(part, [0; 3])? {
                SheetColor::Rgb(rgb) => style.font.color_rgb = Some(rgb),
                theme => style.font_theme = Some(theme),
            },
            _ => {}
        }
    }
    Ok(())
}

fn encode(style: &ConditionalStyle, ns: &str, number: u32) -> Result<String> {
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
    if *font != Format::default() || style.font_theme.is_some() {
        xml.push_str("<font>");
        for (name, setting) in [("b", font.bold), ("i", font.italic)] {
            if let Some(value) = setting {
                xml.push_str(&format!(r#"<{name} val="{}"/>"#, u8::from(value)));
            }
        }
        xml.push_str(&Face::line_elements(font)?);
        let color = style.font_theme.or(font.color_rgb.map(SheetColor::Rgb));
        if let Some(color) = color {
            xml.push_str(&stated_color("color", color));
        }
        xml.push_str("</font>");
    }
    if let Some(code) = &style.number_format {
        let code = strings::encode(code)?;
        xml.push_str(&format!(
            r#"<numFmt numFmtId="{number}" formatCode="{code}"/>"#
        ));
    }
    if let Some(fill) = &style.fill {
        xml.push_str(&rule_fill_xml(fill)?);
    }
    if *style.borders != RuleBorders::default() {
        xml.push_str(&rule_borders_xml(&style.borders)?);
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
    colors: Colors,
    /// The first number that no number format of the style sheet has.
    number: u32,
    added_count: u32,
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
        let numbers = root.into_iter().flat_map(|root| root.descendants());
        let numbers = numbers.filter_map(|n| n.attribute("numFmtId")?.parse::<u32>().ok());
        let mut registry = Self {
            colors: Colors::numbered(root)?,
            number: numbers.max().unwrap_or(0).max(163) + 1,
            ..Self::default()
        };
        if let Some(root) = root
            && let Some(list) = child(root, "dxfs")?
        {
            for dxf in children(list, "dxf") {
                let style = match parse_style(dxf, &registry.colors) {
                    Err(Error::Limit) => return Err(Error::Limit),
                    style => style.ok(),
                };
                registry.register(style)?;
            }
        }
        Ok(registry)
    }

    pub(super) fn colors(&self) -> &Colors {
        &self.colors
    }

    /// The look of a rule that holds its own differential format.
    pub(super) fn stated(&self, dxf: Node<'_, '_>) -> Result<ConditionalStyle> {
        parse_style(dxf, &self.colors)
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
                let number = registry.number + registry.added_count;
                registry.added_count += u32::from(value.number_format.is_some());
                registry.added.push_str(&encode(value, ns, number)?);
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
