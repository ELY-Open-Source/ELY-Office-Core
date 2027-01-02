//! ECMA-376-1 §§17.4.43, 17.4.54–57, 17.4.64 and 17.4.72. Width preferences are independent of the grid.
use eoc_model::{
    Alignment, AnchorAlign, FloatingTable, HorizontalOrigin, PreferredWidth, VerticalOrigin,
};
use roxmltree::Node;

use crate::word::sections::{measure, one};
use crate::{Conformance, Error, Result, xml};

pub(super) type Margins = [Option<u32>; 4];

fn percentage(raw: &str) -> Result<PreferredWidth> {
    let Some(raw) = raw.strip_suffix('%') else {
        return raw
            .parse::<u32>()
            .map(PreferredWidth::Percent)
            .map_err(|_| Error::InvalidPackage);
    };
    let (whole, digits) = raw.split_once('.').unwrap_or((raw, ""));
    if whole.is_empty()
        || !whole
            .bytes()
            .chain(digits.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(Error::InvalidPackage);
    }
    let digits = digits.trim_end_matches('0');
    let mut value = u64::from(whole.parse::<u32>().map_err(|_| Error::InvalidPackage)?);
    for d in digits.bytes().chain(std::iter::repeat(b'0')).take(6) {
        value = value * 10 + u64::from(d - b'0');
    }
    if value.is_multiple_of(20_000) {
        Ok(PreferredWidth::Percent(
            u32::try_from(value / 20_000).map_err(|_| Error::InvalidPackage)?,
        ))
    } else {
        Ok(PreferredWidth::MillionthsOfPercent(
            u32::try_from(value).map_err(|_| Error::InvalidPackage)?,
        ))
    }
}

fn preferred(node: Node<'_, '_>, w: &str) -> Result<PreferredWidth> {
    let raw = node.attribute((w, "w")).unwrap_or("0").trim_ascii();
    // MS-OI29500 §2.1.185: an explicit percent sign takes precedence over the type.
    if raw.ends_with('%') {
        return percentage(raw);
    }
    match node.attribute((w, "type")).unwrap_or("dxa") {
        "auto" => Ok(PreferredWidth::Auto),
        "nil" => Ok(PreferredWidth::Nil),
        "dxa" => Ok(PreferredWidth::Twips(measure(Some(raw), 0u32)?)),
        "pct" => percentage(raw),
        _ => Err(Error::InvalidPackage),
    }
}

pub(super) fn width(pr: Node<'_, '_>, w: &str, key: &str) -> Result<Option<PreferredWidth>> {
    one(pr, w, key)?.map(|node| preferred(node, w)).transpose()
}

/// Word leaves an indent out of account unless it is a length.
pub(super) fn indent(pr: Node<'_, '_>, w: &str) -> Result<Option<i32>> {
    let Some(node) = one(pr, w, "tblInd")? else {
        return Ok(None);
    };
    if !indent_type(node, w) {
        return Ok(None);
    }
    let value = measure(node.attribute((w, "w")), 0i32)?;
    Ok(Some(value.clamp(-31680, 31680)))
}

pub(super) fn indent_type(node: Node<'_, '_>, w: &str) -> bool {
    let share = |raw: &str| raw.trim_ascii().ends_with('%');
    matches!(node.attribute((w, "type")), None | Some("dxa"))
        && !node.attribute((w, "w")).is_some_and(share)
}

pub(super) fn render_indent(w: &str, indent: i32) -> String {
    format!(r#"<w:tblInd xmlns:w="{w}" w:w="{indent}" w:type="dxa"/>"#)
}

/// None also stands for the values that only paragraphs have.
pub(super) fn table_alignment(raw: &str, class: Conformance) -> Option<Alignment> {
    match raw {
        "center" => Some(Alignment::Center),
        "start" => Some(Alignment::Start),
        "end" => Some(Alignment::End),
        "left" if class == Conformance::Transitional => Some(Alignment::Start),
        "right" if class == Conformance::Transitional => Some(Alignment::End),
        _ => None,
    }
}

pub(super) fn render_alignment(w: &str, alignment: Alignment) -> Result<String> {
    let transitional = w == Conformance::Transitional.word();
    let value = match (alignment, transitional) {
        (Alignment::Center, _) => "center",
        (Alignment::Start, true) => "left",
        (Alignment::End, true) => "right",
        (Alignment::Start, false) => "start",
        (Alignment::End, false) => "end",
        (Alignment::Justify | Alignment::Distribute, _) => return Err(Error::Unrepresentable),
    };
    Ok(format!(r#"<w:jc xmlns:w="{w}" w:val="{value}"/>"#))
}

pub(super) fn margins(
    pr: Node<'_, '_>,
    class: Conformance,
    key: &str,
    output: &mut Margins,
) -> Result<()> {
    let w = class.word();
    let Some(node) = one(pr, w, key)? else {
        return Ok(());
    };
    let mut seen = [false; 4];
    for side in xml::children(node).filter(Node::is_element) {
        let index = match side.tag_name().name() {
            "top" => 0,
            "end" => 1,
            "bottom" => 2,
            "start" => 3,
            "right" if class == Conformance::Transitional => 1,
            "left" if class == Conformance::Transitional => 3,
            _ => continue,
        };
        if std::mem::replace(&mut seen[index], true) {
            return Err(Error::InvalidPackage);
        }
        match preferred(side, w)? {
            PreferredWidth::Twips(n) => output[index] = Some(n),
            PreferredWidth::Nil => output[index] = Some(0),
            PreferredWidth::Auto
            | PreferredWidth::Percent(_)
            | PreferredWidth::MillionthsOfPercent(_) => {}
        }
    }
    Ok(())
}

pub(super) fn inherit_margins(target: &mut Margins, source: Margins) {
    for (dest, value) in target.iter_mut().zip(source) {
        if value.is_some() {
            *dest = value;
        }
    }
}

fn alignment(raw: Option<&str>, horizontal: bool) -> Result<Option<AnchorAlign>> {
    Ok(match raw {
        None => None,
        Some("center") => Some(AnchorAlign::Center),
        Some("inside") => Some(AnchorAlign::Inside),
        Some("outside") => Some(AnchorAlign::Outside),
        Some("left" | "start") if horizontal => Some(AnchorAlign::Start),
        Some("right" | "end") if horizontal => Some(AnchorAlign::End),
        Some("top") if !horizontal => Some(AnchorAlign::Start),
        Some("bottom") if !horizontal => Some(AnchorAlign::End),
        Some("inline") if !horizontal => None,
        Some(_) => return Err(Error::InvalidPackage),
    })
}

const DISTANCES: [&str; 4] = [
    "topFromText",
    "rightFromText",
    "bottomFromText",
    "leftFromText",
];

pub(super) fn floating(pr: Node<'_, '_>, w: &str) -> Result<Option<FloatingTable>> {
    let overlap = one(pr, w, "tblOverlap")?;
    let Some(node) = one(pr, w, "tblpPr")? else {
        return Ok(None);
    };
    if node.attributes().len() == 0 {
        return Ok(None);
    }
    let attr = |name| node.attribute((w, name));
    let horizontal = match attr("horzAnchor") {
        Some("page") => HorizontalOrigin::Page,
        Some("margin") => HorizontalOrigin::Margin,
        None | Some("text") => HorizontalOrigin::Column,
        _ => return Err(Error::InvalidPackage),
    };
    let vertical = match attr("vertAnchor") {
        Some("page") => VerticalOrigin::Page,
        None | Some("margin") => VerticalOrigin::Margin,
        Some("text") => VerticalOrigin::Paragraph,
        _ => return Err(Error::InvalidPackage),
    };
    let align_x = alignment(attr("tblpXSpec"), true)?;
    let align_y = alignment(attr("tblpYSpec"), false)?;
    let offset = |name| -> Result<i32> {
        let value = measure(attr(name), 0i32)?;
        // Word limits tables to 22 inches from their reference.
        Ok(value.clamp(-31680, 31680))
    };
    let x = offset("tblpX")?;
    let y = offset("tblpY")?;
    // MS-OI29500 §2.1.162: Word stores each actual offset plus one and reserves a zero pair.
    if x == 0
        && y == 0
        && align_x.is_none()
        && align_y.is_none()
        && horizontal == HorizontalOrigin::Column
        && vertical != VerticalOrigin::Paragraph
    {
        return Ok(None);
    }
    let mut distances = [0; 4];
    for (field, key) in distances.iter_mut().zip(DISTANCES) {
        *field = offset(key)?.max(0) as u32;
    }
    let allow_overlap = match overlap {
        None => true,
        Some(n) => match n.attribute((w, "val")) {
            Some("overlap") => true,
            Some("never") => false,
            _ => return Err(Error::InvalidPackage),
        },
    };
    let actual = |value: i32, align: Option<AnchorAlign>| match (align, value) {
        (Some(_), _) => 0,
        (None, 1..) => value - 1,
        (None, _) => value,
    };
    Ok(Some(FloatingTable {
        horizontal,
        vertical,
        x: actual(x, align_x),
        y: actual(y, align_y),
        align_x,
        align_y,
        distances,
        allow_overlap,
    }))
}

fn decimal(value: u64) -> String {
    let integer = value / 1_000_000;
    let remainder = value % 1_000_000;
    if remainder == 0 {
        return format!("{integer}%");
    }
    let fraction = format!("{remainder:06}");
    format!("{integer}.{}%", fraction.trim_end_matches('0'))
}

pub(super) fn render_width(w: &str, name: &str, value: PreferredWidth) -> String {
    let (kind, raw) = match value {
        PreferredWidth::Auto => ("auto", "0".into()),
        PreferredWidth::Nil => ("nil", "0".into()),
        PreferredWidth::Twips(n) => ("dxa", n.to_string()),
        PreferredWidth::Percent(n) if w == Conformance::Transitional.word() => {
            ("pct", n.to_string())
        }
        PreferredWidth::Percent(n) => ("pct", decimal(u64::from(n) * 20_000)),
        PreferredWidth::MillionthsOfPercent(n) => ("pct", decimal(u64::from(n))),
    };
    format!(r#"<w:{name} xmlns:w="{w}" w:w="{raw}" w:type="{kind}"/>"#)
}

pub(super) const SIDES: [(usize, &str); 4] = [(0, "top"), (3, "start"), (2, "bottom"), (1, "end")];

pub(super) fn render_margins(w: &str, key: &str, sides: Margins) -> Option<String> {
    let mut inner = String::new();
    for (index, name) in SIDES {
        if let Some(value) = sides[index] {
            inner.push_str(&render_width(w, name, PreferredWidth::Twips(value)));
        }
    }
    (!inner.is_empty()).then(|| format!(r#"<w:{key} xmlns:w="{w}">{inner}</w:{key}>"#))
}

fn axis(name: &str, position: i32, align: Option<AnchorAlign>) -> Result<String> {
    let Some(align) = align else {
        if !(0..=32766).contains(&position) {
            return Err(Error::Unrepresentable);
        }
        return Ok(format!(r#" w:{name}="{}""#, position + 1));
    };
    let value = match align {
        AnchorAlign::Center => "center",
        AnchorAlign::Inside => "inside",
        AnchorAlign::Outside => "outside",
        AnchorAlign::Start if name == "tblpX" => "left",
        AnchorAlign::End if name == "tblpX" => "right",
        AnchorAlign::Start => "top",
        AnchorAlign::End => "bottom",
    };
    Ok(format!(r#" w:{name}Spec="{value}""#))
}

pub(super) fn render_position(w: &str, table: FloatingTable) -> Result<String> {
    let horizontal = match table.horizontal {
        HorizontalOrigin::Column => "text",
        HorizontalOrigin::Margin => "margin",
        HorizontalOrigin::Page => "page",
        _ => return Err(Error::Unrepresentable),
    };
    let vertical = match table.vertical {
        VerticalOrigin::Paragraph => "text",
        VerticalOrigin::Margin => "margin",
        VerticalOrigin::Page => "page",
        _ => return Err(Error::Unrepresentable),
    };
    let mut xml =
        format!(r#"<w:tblpPr xmlns:w="{w}" w:horzAnchor="{horizontal}" w:vertAnchor="{vertical}""#);
    xml.push_str(&axis("tblpX", table.x, table.align_x)?);
    xml.push_str(&axis("tblpY", table.y, table.align_y)?);
    for (key, value) in DISTANCES.into_iter().zip(table.distances) {
        if value > 32767 {
            return Err(Error::Unrepresentable);
        }
        if value != 0 {
            xml.push_str(&format!(r#" w:{key}="{value}""#));
        }
    }
    xml.push_str("/>");
    Ok(xml)
}

pub(super) fn render_overlap(w: &str, allow: bool) -> String {
    let value = if allow { "overlap" } else { "never" };
    format!(r#"<w:tblOverlap xmlns:w="{w}" w:val="{value}"/>"#)
}
