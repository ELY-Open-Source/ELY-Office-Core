use super::super::book::OF;
use super::validation::Titles;
use super::*;
use crate::Parts;
use crate::odf::{OFFICE, STYLES, add_styles, read_rgb, text::FO, write_rgb};
use crate::xml::{Edits, escape, parse};
use eoc_model::{
    ConditionalRule, ConditionalStyle, Format, RuleBorders, RuleFill, RulePattern, SheetColor,
};

fn flag(raw: Option<&str>, on: &str) -> Result<Option<bool>> {
    match raw {
        None => Ok(None),
        Some("normal") => Ok(Some(false)),
        Some(value) if value == on => Ok(Some(true)),
        _ => Err(Error::Unrepresentable),
    }
}

fn read_style(node: Node<'_, '_>) -> Result<ConditionalStyle> {
    if node.attributes().any(|a| {
        a.namespace() != Some(STYLE) || !matches!(a.name(), "family" | "name" | "display-name")
    }) {
        return Err(Error::Unrepresentable);
    }
    let mut style = ConditionalStyle::default();
    let mut cell = false;
    let mut text = false;
    for props in node.children().filter(Node::is_element) {
        if props.children().any(|c| c.is_element()) {
            return Err(Error::Unrepresentable);
        }
        if !cell && props.has_tag_name((STYLE, "table-cell-properties")) {
            cell = true;
            if props
                .attributes()
                .any(|a| a.namespace() != Some(FO) || a.name() != "background-color")
            {
                return Err(Error::Unrepresentable);
            }
            let color = props.attribute((FO, "background-color"));
            style.fill = color.map(read_rgb).transpose()?.map(RuleFill::from);
        } else if !text && props.has_tag_name((STYLE, "text-properties")) {
            text = true;
            if props.attributes().any(|a| {
                a.namespace() != Some(FO)
                    || !matches!(a.name(), "font-weight" | "font-style" | "color")
            }) {
                return Err(Error::Unrepresentable);
            }
            style.font.bold = flag(props.attribute((FO, "font-weight")), "bold")?;
            style.font.italic = flag(props.attribute((FO, "font-style")), "italic")?;
            style.font.color_rgb = props.attribute((FO, "color")).map(read_rgb).transpose()?;
        } else {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(style)
}

pub(super) fn read(
    node: Node<'_, '_>,
    range: CellRange,
    titles: &Titles<'_>,
    priority: u32,
    catalog: &Catalog<'_, '_>,
) -> Result<SheetRule> {
    if node.attributes().any(|a| {
        a.namespace() != Some(STYLE)
            || !matches!(
                a.name(),
                "apply-style-name" | "base-cell-address" | "condition"
            )
    }) || node.children().any(|c| c.is_element())
    {
        return Err(Error::Unrepresentable);
    }
    let name = node
        .attribute((STYLE, "apply-style-name"))
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unrepresentable)?;
    let style = read_style(catalog.common_cell(name)?.ok_or(Error::Unrepresentable)?)?;
    let (condition, formulas) = validation::test(node, range, titles)?;
    let rule = SheetRule::conditional(
        range,
        ConditionalRule {
            priority,
            stop_if_true: true,
            condition,
            style,
        },
        formulas,
    );
    rule.valid_settings()
        .then_some(rule)
        .ok_or(Error::Unrepresentable)
}

fn properties(style: &ConditionalStyle) -> Result<String> {
    let mut xml = String::new();
    let fill = match &style.fill {
        None => None,
        Some(RuleFill::Plain {
            pattern: None | Some(RulePattern::Solid),
            ink: None,
            paper: Some(SheetColor::Rgb(rgb)),
        }) => Some(*rgb),
        Some(_) => return Err(Error::Unrepresentable),
    };
    if style.font_theme.is_some()
        || *style.borders != RuleBorders::default()
        || style.number_format.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(color) = fill {
        xml = format!(
            r#"<style:table-cell-properties fo:background-color="{}"/>"#,
            write_rgb(color)
        );
    }
    let font = &style.font;
    if font != &Format::default() {
        if *font
            != (Format {
                bold: font.bold,
                italic: font.italic,
                color_rgb: font.color_rgb,
                ..Format::default()
            })
        {
            return Err(Error::Unrepresentable);
        }
        xml.push_str("<style:text-properties");
        for (name, enabled, value) in [
            ("font-weight", font.bold, "bold"),
            ("font-style", font.italic, "italic"),
        ] {
            if let Some(on) = enabled {
                xml.push_str(&format!(
                    r#" fo:{name}="{}""#,
                    if on { value } else { "normal" }
                ));
            }
        }
        if let Some(color) = font.color_rgb {
            xml.push_str(&format!(r#" fo:color="{}""#, write_rgb(color)));
        }
        xml.push_str("/>");
    }
    Ok(xml)
}

#[derive(Default)]
pub(in crate::odf::sheet) struct Styles {
    names: BTreeMap<ConditionalStyle, String>,
    next: u32,
    xml: String,
}

impl Styles {
    pub(super) fn map(
        &mut self,
        rule: &SheetRule,
        model: &Model,
        catalog: &Catalog<'_, '_>,
    ) -> Result<String> {
        let RuleSettings::Conditional(settings) = &rule.settings else {
            return Err(Error::Unrepresentable);
        };
        let condition = escape(&validation::expression(rule)?)?;
        let id = rule.range.table;
        let sheet = model.sheet(id).ok_or(Error::Unrepresentable)?;
        let base = crate::chart::reference(
            CellRange {
                row_count: 1,
                column_count: 1,
                ..rule.range
            },
            &[(id, &sheet.name)],
            true,
        )?;
        let base = escape(&base)?;
        let name = match self.names.get(&settings.style) {
            Some(name) => name,
            None => {
                let name = loop {
                    self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
                    let name = format!("ecf{}", self.next);
                    if !catalog.taken(&name) {
                        break name;
                    }
                };
                let props = properties(&settings.style)?;
                append(
                    &mut self.xml,
                    &format!(
                        r#"<style:style xmlns:style="{STYLE}" xmlns:fo="{FO}" style:name="{name}" style:family="table-cell">{props}</style:style>"#
                    ),
                )?;
                self.names.entry(settings.style.clone()).or_insert(name)
            }
        };
        Ok(format!(
            r#"<style:map xmlns:style="{STYLE}" xmlns:of="{OF}" style:condition="{condition}" style:apply-style-name="{name}" style:base-cell-address="{base}"/>"#
        ))
    }

    pub(in crate::odf::sheet) fn save(self, out: &mut Parts, version: &str) -> Result<()> {
        if self.xml.is_empty() {
            return Ok(());
        }
        let group = || {
            format!(
                r#"<office:styles xmlns:office="{OFFICE}">{}</office:styles>"#,
                self.xml
            )
        };
        let xml = if out.contains(STYLES) {
            let raw = out.text(STYLES)?;
            let doc = parse(raw)?;
            let root = doc.root_element();
            let mut edits = Edits::default();
            let mut groups = root
                .children()
                .filter(|n| n.has_tag_name((OFFICE, "styles")));
            if let Some(existing) = groups.next() {
                if groups.next().is_some() {
                    return Err(Error::InvalidPackage);
                }
                edits.append(existing, self.xml)?;
            } else if let Some(next) = root.children().find(|n| {
                n.has_tag_name((OFFICE, "automatic-styles"))
                    || n.has_tag_name((OFFICE, "master-styles"))
            }) {
                let at = next.range().start;
                edits.replace(at..at, group());
            } else {
                edits.append(root, group())?;
            }
            edits.apply(raw)?
        } else {
            format!(
                r#"<office:document-styles xmlns:office="{OFFICE}" office:version="{version}">{}</office:document-styles>"#,
                group()
            )
        };
        parse(&xml)?;
        add_styles(out, xml)
    }
}
