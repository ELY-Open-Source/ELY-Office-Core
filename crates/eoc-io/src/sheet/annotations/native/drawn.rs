//! Data bars and icon sets, ISO/IEC 29500-1 §18.3.1.28 and §18.3.1.49 with MS-XLSX §2.3.1.3.
use eoc_model::{BarAxis, DataBar, DrawnRule, IconRule, IconSet, RuleDrawing};

use super::*;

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

fn paint(node: Node<'_, '_>, name: &str) -> Result<Option<[u8; 3]>> {
    part(node, name)
        .map(|n| differential::rgb(n).ok_or(Error::Unsupported))
        .transpose()
}

fn length(node: Node<'_, '_>, name: &str, usual: u8) -> Result<u8> {
    let value = node.attribute(name).map(str::parse::<u8>).transpose();
    Ok(value.map_err(|_| Error::Unsupported)?.unwrap_or(usual))
}

fn limits<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children()
        .filter(|n| n.is_element() && n.tag_name().name() == "cfvo")
}

fn bar(node: Node<'_, '_>) -> Result<DataBar> {
    let source = child(node, "dataBar")?.ok_or(Error::Unsupported)?;
    let mut ends = limits(source);
    let (Some(low), Some(high), None) = (ends.next(), ends.next(), ends.next()) else {
        return Err(Error::Unsupported);
    };
    let rgb = paint(source, "color")?.ok_or(Error::Unsupported)?;
    let mut bar = DataBar {
        low: limit(low)?,
        high: limit(high)?,
        rgb,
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
        axis_rgb: [0; 3],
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
    if let Some(rgb) = paint(more, "fillColor")? {
        bar.rgb = rgb;
    }
    if flag(more, "border")? == Some(true) {
        bar.border = Some(paint(more, "borderColor")?.unwrap_or(bar.rgb));
    }
    if flag(more, "negativeBarColorSameAsPositive")? != Some(true) {
        bar.negative = Some(paint(more, "negativeFillColor")?.unwrap_or([255, 0, 0]));
    }
    bar.negative_border = bar.border;
    if bar.border.is_some()
        && flag(more, "negativeBarBorderColorSameAsPositive")? == Some(false)
        && let Some(rgb) = paint(more, "negativeBorderColor")?
    {
        bar.negative_border = Some(rgb);
    }
    bar.axis = match more.attribute("axisPosition") {
        None | Some("automatic") => BarAxis::Automatic,
        Some("middle") => BarAxis::Middle,
        Some("none") => BarAxis::None,
        Some(_) => return Err(Error::Unsupported),
    };
    bar.axis_rgb = paint(more, "axisColor")?.unwrap_or_default();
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

pub(super) fn read(node: Node<'_, '_>) -> Result<RuleSettings> {
    let bars = node.attribute("type") == Some("dataBar");
    let extended = node.tag_name().namespace() == Some(X14);
    let drawing = if bars && extended {
        RuleDrawing::Extension
    } else if bars {
        RuleDrawing::Bar(bar(node)?)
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
