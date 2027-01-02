//! Data bars and icon sets, ISO/IEC 29500-1 §18.3.1.28 and §18.3.1.49 with MS-XLSX §2.3.1.3.
use eoc_model::{BarAxis, DataBar, DrawnRule, IconRule, IconSet, RuleDrawing, SheetColor};

use super::*;
use crate::sheet::styles::{Colors, stated_color};

/// The rule of the extension list that completes this one.
fn extension<'a, 'i>(node: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let Some(list) = child(node, "extLst")? else {
        return Ok(None);
    };
    let id = list.descendants().find(|n| n.has_tag_name((X14, "id")));
    let Some(id) = id.and_then(|n| n.text()).map(str::trim) else {
        return Ok(None);
    };
    let sheet = node.document().root_element();
    let lists = sheet.children().filter(|n| n.has_tag_name("extLst"));
    Ok(lists
        .flat_map(|list| list.descendants())
        .find(|n| n.has_tag_name((X14, "cfRule")) && n.attribute("id").map(str::trim) == Some(id)))
}

fn part<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|n| n.is_element() && n.tag_name().name() == name)
}

fn paint(node: Node<'_, '_>, name: &str, colors: &Colors) -> Result<Option<SheetColor>> {
    let node = part(node, name);
    node.map(|node| colors.stated(node, [0; 3])).transpose()
}

fn length(node: Node<'_, '_>, name: &str, usual: u8) -> Result<u8> {
    let value = node.attribute(name).map(str::parse::<u8>).transpose();
    Ok(value.map_err(|_| Error::Unsupported)?.unwrap_or(usual))
}

fn limits<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "cfvo")
}

fn bar(node: Node<'_, '_>, colors: &Colors) -> Result<DataBar> {
    let source = child(node, "dataBar")?.ok_or(Error::Unsupported)?;
    let mut ends = limits(source);
    let (Some(low), Some(high), None) = (ends.next(), ends.next(), ends.next()) else {
        return Err(Error::Unsupported);
    };
    let color = paint(source, "color", colors)?.ok_or(Error::Unsupported)?;
    let mut bar = DataBar {
        low: limit(low)?,
        high: limit(high)?,
        color,
        shows_value: flag(source, "showValue")?.unwrap_or(true),
        lengths: [
            length(source, "minLength", 10)?,
            length(source, "maxLength", 90)?,
        ],
        gradient: true,
        border: None,
        negative: None,
        negative_border: None,
        axis: BarAxis::None,
        axis_color: SheetColor::default(),
        right_to_left: None,
    };
    let Some(more) = extension(node)?.and_then(|rule| part(rule, "dataBar")) else {
        return Ok(bar);
    };
    // Only automatic limits have no form in the rule itself.
    let automatic = |end: Option<Node<'_, '_>>| {
        end.is_some_and(|n| matches!(n.attribute("type"), Some("autoMin" | "autoMax")))
    };
    let mut ends = limits(more);
    if automatic(ends.next()) {
        bar.low = ScaleValue::Automatic;
    }
    if automatic(ends.next()) {
        bar.high = ScaleValue::Automatic;
    }
    bar.lengths = [
        length(more, "minLength", 10)?,
        length(more, "maxLength", 90)?,
    ];
    bar.gradient = flag(more, "gradient")?.unwrap_or(true);
    if let Some(color) = paint(more, "fillColor", colors)? {
        bar.color = color;
    }
    if flag(more, "border")? == Some(true) {
        bar.border = Some(paint(more, "borderColor", colors)?.unwrap_or(bar.color));
    }
    if flag(more, "negativeBarColorSameAsPositive")? != Some(true) {
        bar.negative =
            Some(paint(more, "negativeFillColor", colors)?.unwrap_or([255, 0, 0].into()));
    }
    bar.negative_border = bar.border;
    if bar.border.is_some()
        && flag(more, "negativeBarBorderColorSameAsPositive")? == Some(false)
        && let Some(color) = paint(more, "negativeBorderColor", colors)?
    {
        bar.negative_border = Some(color);
    }
    bar.axis = match more.attribute("axisPosition") {
        None | Some("automatic") => BarAxis::Automatic,
        Some("middle") => BarAxis::Middle,
        Some("none") => BarAxis::None,
        Some(_) => return Err(Error::Unsupported),
    };
    bar.axis_color = paint(more, "axisColor", colors)?.unwrap_or_default();
    bar.right_to_left = match more.attribute("direction") {
        None | Some("context") => None,
        Some("leftToRight") => Some(false),
        Some("rightToLeft") => Some(true),
        Some(_) => return Err(Error::Unsupported),
    };
    Ok(bar)
}

fn icons(node: Node<'_, '_>) -> Result<IconRule> {
    let source = child(node, "iconSet")?.ok_or(Error::Unsupported)?;
    let name = source.attribute("iconSet").unwrap_or("3TrafficLights1");
    let limits = limits(source)
        .map(|node| Ok((limit(node)?, flag(node, "gte")?.unwrap_or(true))))
        .collect::<Result<Vec<_>>>()?;
    let own: Vec<_> = source
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "cfIcon")
        .collect();
    let mut icons = if own.is_empty() {
        let set = IconSet::named(name).ok_or(Error::Unsupported)?;
        let count = name
            .as_bytes()
            .first()
            .map_or(0, |digit| digit.wrapping_sub(b'0'));
        if usize::from(count) != limits.len() {
            return Err(Error::Unsupported);
        }
        (0..count).map(|index| Some((set, index))).collect()
    } else {
        own.into_iter()
            .map(|icon| {
                let name = icon.attribute("iconSet").ok_or(Error::Unsupported)?;
                if name == "NoIcons" {
                    return Ok(None);
                }
                let set = IconSet::named(name).ok_or(Error::Unsupported)?;
                let index = icon.attribute("iconId").ok_or(Error::Unsupported)?;
                let index = index.parse().map_err(|_| Error::Unsupported)?;
                Ok(Some((set, index)))
            })
            .collect::<Result<Vec<_>>>()?
    };
    if flag(source, "reverse")? == Some(true) {
        icons.reverse();
    }
    Ok(IconRule {
        icons,
        limits,
        shows_value: flag(source, "showValue")?.unwrap_or(true),
    })
}

pub(super) fn read(node: Node<'_, '_>, colors: &Colors) -> Result<RuleSettings> {
    let bars = node.attribute("type") == Some("dataBar");
    let extended = node.tag_name().namespace() == Some(X14);
    let drawing = if bars && extended {
        RuleDrawing::Extension
    } else if bars {
        RuleDrawing::Bar(bar(node, colors)?)
    } else {
        RuleDrawing::Icons(icons(node)?)
    };
    let priority = match node.attribute("priority") {
        Some(value) => value.parse().map_err(|_| Error::Unsupported)?,
        None if drawing == RuleDrawing::Extension => 1,
        None => return Err(Error::Unsupported),
    };
    Ok(RuleSettings::Drawn(DrawnRule {
        priority,
        stop_if_true: flag(node, "stopIfTrue")?.unwrap_or(false),
        drawing,
    }))
}

/// Icon sets that only the extension of 2009 knows.
const NEWER: [IconSet; 3] = [IconSet::Stars3, IconSet::Triangles3, IconSet::Boxes5];

/// A new rule as the file states it: in the sheet itself, in the extension of 2009, or in both.
#[derive(Default)]
pub(super) struct Written {
    pub rule: Option<String>,
    pub extension: Option<String>,
}

struct Limits<'a> {
    formulas: std::slice::Iter<'a, String>,
    extension: bool,
}

impl Limits<'_> {
    fn write(
        &mut self,
        out: &mut String,
        value: &ScaleValue,
        equal: bool,
        low: bool,
    ) -> Result<()> {
        let (kind, text) = match value {
            ScaleValue::Minimum => ("min", None),
            ScaleValue::Maximum => ("max", None),
            ScaleValue::Automatic if self.extension => {
                (if low { "autoMin" } else { "autoMax" }, None)
            }
            ScaleValue::Automatic => (if low { "min" } else { "max" }, None),
            ScaleValue::Percent(n) => ("percent", Some(n.to_string())),
            ScaleValue::Percentile(n) => ("percentile", Some(n.to_string())),
            ScaleValue::Number(n) => ("num", Some(crate::xml::escape(n)?)),
            ScaleValue::Formula => {
                let text = self.formulas.next().ok_or(Error::Unrepresentable)?;
                ("formula", Some(formula_xml(text)?))
            }
        };
        let gte = if equal { "" } else { r#" gte="0""# };
        out.push_str(&match (text, self.extension) {
            (None, true) => format!(r#"<x14:cfvo type="{kind}"{gte}/>"#),
            (None, false) => format!(r#"<cfvo type="{kind}"{gte}/>"#),
            (Some(text), true) => {
                let space = xml::space(&text);
                format!(r#"<x14:cfvo type="{kind}"{gte}><xm:f{space}>{text}</xm:f></x14:cfvo>"#)
            }
            (Some(text), false) => {
                let text = text.replace('\n', "&#10;").replace('\t', "&#9;");
                format!(r#"<cfvo type="{kind}" val="{text}"{gte}/>"#)
            }
        });
        Ok(())
    }
}

fn scope(attributes: &str, content: &str, ranges: &str) -> String {
    format!(
        r#"<x14:conditionalFormatting xmlns:x14="{X14}" xmlns:xm="{XM}"><x14:cfRule {attributes}>{content}</x14:cfRule><xm:sqref>{ranges}</xm:sqref></x14:conditionalFormatting>"#
    )
}

fn main(ns: &str, ranges: &str, attributes: &str, content: &str) -> String {
    format!(
        r#"<conditionalFormatting xmlns="{ns}" sqref="{ranges}"><cfRule {attributes}>{content}</cfRule></conditionalFormatting>"#
    )
}

fn write_bar(bar: &DataBar, formulas: &[String]) -> Result<[String; 2]> {
    let mut out = [String::new(), String::new()];
    for (extension, out) in [false, true].into_iter().zip(&mut out) {
        let mut limits = Limits {
            formulas: formulas.iter(),
            extension,
        };
        limits.write(out, &bar.low, true, true)?;
        limits.write(out, &bar.high, true, false)?;
    }
    let [low, high] = bar.lengths;
    let value = if bar.shows_value {
        ""
    } else {
        r#" showValue="0""#
    };
    let color = stated_color("color", bar.color);
    out[0] = format!(
        r#"<dataBar minLength="{low}" maxLength="{high}"{value}>{}{color}</dataBar>"#,
        out[0]
    );
    let mut attributes = format!(r#"minLength="{low}" maxLength="{high}""#);
    let mut colors = String::new();
    let mut paint = |name: &str, color: SheetColor| {
        colors.push_str(&stated_color(&format!("x14:{name}"), color));
    };
    if let Some(color) = bar.border {
        attributes.push_str(r#" border="1""#);
        paint("borderColor", color);
    }
    if !bar.gradient {
        attributes.push_str(r#" gradient="0""#);
    }
    if let Some(right) = bar.right_to_left {
        let way = if right { "rightToLeft" } else { "leftToRight" };
        attributes.push_str(&format!(r#" direction="{way}""#));
    }
    match bar.negative {
        Some(color) => paint("negativeFillColor", color),
        None => attributes.push_str(r#" negativeBarColorSameAsPositive="1""#),
    }
    if let Some(color) = bar
        .negative_border
        .filter(|_| bar.negative_border != bar.border)
    {
        attributes.push_str(r#" negativeBarBorderColorSameAsPositive="0""#);
        paint("negativeBorderColor", color);
    }
    let axis = match bar.axis {
        BarAxis::Automatic => "automatic",
        BarAxis::Middle => "middle",
        BarAxis::None => "none",
    };
    attributes.push_str(&format!(r#" axisPosition="{axis}""#));
    paint("axisColor", bar.axis_color);
    out[1] = format!("<x14:dataBar {attributes}>{}{colors}</x14:dataBar>", out[1]);
    Ok(out)
}

/// The set whose icons stand in their own order or turned around, and whether they are turned.
fn plain_set(icons: &IconRule) -> Option<(IconSet, bool)> {
    let (set, first) = (*icons.icons.first()?)?;
    let turned = first != 0;
    let count = icons.icons.len() as u8;
    let own = (0..count).map(|at| Some((set, if turned { count - 1 - at } else { at })));
    let name = IconSet::NAMES.iter().find(|entry| entry.0 == set)?.1;
    let whole = name.as_bytes()[0] == b'0' + count;
    (whole && own.eq(icons.icons.iter().copied())).then_some((set, turned))
}

fn write_icons(icons: &IconRule, formulas: &[String]) -> Result<(bool, String)> {
    let plain = plain_set(icons);
    let extension = plain.is_none_or(|(set, _)| NEWER.contains(&set));
    let mut limits = Limits {
        formulas: formulas.iter(),
        extension,
    };
    let mut content = String::new();
    for (index, (value, equal)) in icons.limits.iter().enumerate() {
        limits.write(&mut content, value, *equal, index == 0)?;
    }
    let mut attributes = String::new();
    if let Some((set, turned)) = plain {
        attributes.push_str(&format!(r#" iconSet="{}""#, name(set)?));
        if turned {
            attributes.push_str(r#" reverse="1""#);
        }
    } else {
        attributes.push_str(r#" custom="1""#);
        for icon in &icons.icons {
            let (set, index) = match icon {
                Some((set, index)) => (name(*set)?, *index),
                None => ("NoIcons", 0),
            };
            content.push_str(&format!(
                r#"<x14:cfIcon iconSet="{set}" iconId="{index}"/>"#
            ));
        }
    }
    if !icons.shows_value {
        attributes.push_str(r#" showValue="0""#);
    }
    let prefix = if extension { "x14:" } else { "" };
    let element = format!("<{prefix}iconSet{attributes}>{content}</{prefix}iconSet>");
    Ok((extension, element))
}

fn name(set: IconSet) -> Result<&'static str> {
    let known = IconSet::NAMES.iter().find(|entry| entry.0 == set);
    known.map(|entry| entry.1).ok_or(Error::Unrepresentable)
}

pub(super) fn write(
    rule: &DrawnRule,
    formulas: &[String],
    ranges: &str,
    ns: &str,
    id: &str,
) -> Result<Written> {
    let place = rule.priority;
    let stop = if rule.stop_if_true {
        r#" stopIfTrue="1""#
    } else {
        ""
    };
    match &rule.drawing {
        RuleDrawing::Extension => Ok(Written::default()),
        RuleDrawing::Bar(bar) => {
            let [own, more] = write_bar(bar, formulas)?;
            // The identifier of Excel for the part of a rule that the extension completes.
            let link = format!(
                r#"<extLst><ext uri="{{B025F937-C7B1-47D3-B67F-A62EFF666E3E}}" xmlns:x14="{X14}"><x14:id>{id}</x14:id></ext></extLst>"#
            );
            let attributes = format!(r#"type="dataBar" priority="{place}"{stop}"#);
            Ok(Written {
                rule: Some(main(ns, ranges, &attributes, &(own + &link))),
                extension: Some(scope(
                    &format!(r#"type="dataBar" id="{id}""#),
                    &more,
                    ranges,
                )),
            })
        }
        RuleDrawing::Icons(icons) => {
            let (extension, content) = write_icons(icons, formulas)?;
            let attributes = format!(r#"type="iconSet" priority="{place}"{stop}"#);
            Ok(if extension {
                let attributes = format!(r#"{attributes} id="{id}""#);
                Written {
                    extension: Some(scope(&attributes, &content, ranges)),
                    rule: None,
                }
            } else {
                Written {
                    rule: Some(main(ns, ranges, &attributes, &content)),
                    extension: None,
                }
            })
        }
    }
}
