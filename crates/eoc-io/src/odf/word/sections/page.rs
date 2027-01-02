use eoc_model::{Column, NumberFormat, Orientation, Page, Section, SectionBreak};
use roxmltree::Node;

use super::super::flow::{points, twips};
use super::child;
use crate::odf::{STYLE, SVG, text::FO};
use crate::{Error, Result};

fn length<T: TryFrom<i64>>(value: Option<&str>, default: T) -> Result<T> {
    match value {
        Some(raw) => T::try_from(twips(raw)?).map_err(|_| Error::Unsupported),
        None => Ok(default),
    }
}

fn offset(layout: Node<'_, '_>, key: &str, margin: &mut i32, distance: &mut u32) -> Result<()> {
    let Some(style) = child(layout, STYLE, key)? else {
        return Ok(());
    };
    let Some(properties) = child(style, STYLE, "header-footer-properties")? else {
        return Ok(());
    };
    let height = properties
        .attribute((SVG, "height"))
        .or_else(|| properties.attribute((FO, "min-height")));
    *distance = u32::try_from(*margin).map_err(|_| Error::Unsupported)?;
    *margin = margin
        .checked_add(length(height, 0i32)?)
        .ok_or(Error::Limit)?;
    Ok(())
}

fn columns(node: Node<'_, '_>, width: u32, remaining: &mut usize) -> Result<Vec<Column>> {
    let count = node
        .attribute((FO, "column-count"))
        .unwrap_or("1")
        .parse::<u32>()
        .map_err(|_| Error::InvalidPackage)?;
    if count == 0 {
        return Err(Error::InvalidPackage);
    }
    if count > 65_536 {
        return Err(Error::Limit);
    }
    *remaining = remaining
        .checked_sub(count as usize * size_of::<Column>())
        .ok_or(Error::Limit)?;
    let mut parts = Vec::new();
    let mut total = 0u64;
    for col in node
        .children()
        .filter(|c| c.has_tag_name((STYLE, "column")))
    {
        if parts.len() >= count as usize {
            return Err(Error::InvalidPackage);
        }
        let weight = col
            .attribute((STYLE, "rel-width"))
            .and_then(|v| v.strip_suffix('*'))
            .and_then(|v| v.parse::<u32>().ok())
            .filter(|&n| n > 0)
            .ok_or(Error::InvalidPackage)?;
        let start = length(col.attribute((FO, "start-indent")), 0u32)?;
        let end = length(col.attribute((FO, "end-indent")), 0u32)?;
        parts.push((weight, start, end));
        total += u64::from(weight);
    }
    let mut result = Vec::new();
    if parts.is_empty() {
        if count == 1 {
            return Ok(result);
        }
        let gap = length(node.attribute((FO, "column-gap")), 0u32)?;
        let free = gap
            .checked_mul(count - 1)
            .and_then(|n| width.checked_sub(n))
            .ok_or(Error::Unsupported)?;
        for i in 0..count {
            result.push(Column {
                width: free / count + u32::from(i < free % count),
                gap_after: if i + 1 == count { 0 } else { gap },
            });
        }
        return Ok(result);
    }
    if parts.len() != count as usize || parts[0].1 != 0 {
        return Err(Error::Unsupported);
    }
    let mut weight = 0u128;
    let mut previous = 0;
    let sum = u128::from(total);
    for (index, &(relative, start, end)) in parts.iter().enumerate() {
        weight += u128::from(relative);
        let edge = ((weight * u128::from(width) + sum / 2) / sum) as u32;
        let size = (edge - previous)
            .checked_sub(start)
            .and_then(|w| w.checked_sub(end))
            .ok_or(Error::Unsupported)?;
        let gap_after = match parts.get(index + 1) {
            Some(&(_, next, _)) => end.checked_add(next).ok_or(Error::Limit)?,
            None => 0,
        };
        result.push(Column {
            width: size,
            gap_after,
        });
        previous = edge;
    }
    Ok(result)
}

/// The columns of this width and whether a line separates them.
pub(super) fn read_columns(
    node: Node<'_, '_>,
    width: u32,
    remaining: &mut usize,
) -> Result<(Vec<Column>, bool)> {
    let line = child(node, STYLE, "column-sep")?
        .is_some_and(|c| c.attribute((STYLE, "style")) != Some("none"));
    Ok((columns(node, width, remaining)?, line))
}

pub(super) fn read(layout: Node<'_, '_>, remaining: &mut usize) -> Result<Section> {
    let mut section = Section::default();
    let page = &mut section.page;
    match layout.attribute((STYLE, "page-usage")) {
        Some("left") => section.start = SectionBreak::EvenPage,
        Some("right") => section.start = SectionBreak::OddPage,
        Some("mirrored") => page.mirror = true,
        Some("all") | None => {}
        _ => return Err(Error::InvalidPackage),
    }
    let Some(props) = child(layout, STYLE, "page-layout-properties")? else {
        return Ok(section);
    };
    let value = |name| props.attribute((FO, name));
    let margin = |name| value(name).or_else(|| value("margin"));
    page.width = length(value("page-width"), page.width)?;
    page.height = length(value("page-height"), page.height)?;
    page.left = length(margin("margin-left"), page.left)?;
    page.right = length(margin("margin-right"), page.right)?;
    page.top = length(margin("margin-top"), page.top)?;
    page.bottom = length(margin("margin-bottom"), page.bottom)?;
    page.gutter = length(props.attribute((STYLE, "margin-gutter")), 0u32)?;
    page.orientation = match props.attribute((STYLE, "print-orientation")) {
        None | Some("portrait") => Orientation::Portrait,
        Some("landscape") => Orientation::Landscape,
        _ => return Err(Error::InvalidPackage),
    };
    offset(layout, "header-style", &mut page.top, &mut page.header)?;
    offset(layout, "footer-style", &mut page.bottom, &mut page.footer)?;
    section.number_format = match props.attribute((STYLE, "num-format")) {
        None | Some("1") => NumberFormat::Decimal,
        Some("a") => NumberFormat::LowerLetter,
        Some("A") => NumberFormat::UpperLetter,
        Some("i") => NumberFormat::LowerRoman,
        Some("I") => NumberFormat::UpperRoman,
        _ => return Err(Error::Unsupported),
    };
    section.number_start = match props.attribute((STYLE, "first-page-number")) {
        Some("continue") | None => None,
        Some(value) => Some(value.parse().map_err(|_| Error::InvalidPackage)?),
    };
    if let Some(cols) = child(props, STYLE, "columns")? {
        let (width, _) = page.content_size()?;
        (section.columns, section.separator) = read_columns(cols, width, remaining)?;
    }
    Ok(section)
}

pub(super) fn column_xml(section: &Section) -> Result<String> {
    let count = section.columns.len();
    if count == 0 && !section.separator {
        return Ok(String::new());
    }
    if count > 65_536 {
        return Err(Error::Limit);
    }
    let mut value = format!(r#"<style:columns fo:column-count="{}">"#, count.max(1));
    if section.separator {
        value.push_str(r#"<style:column-sep style:style="solid"/>"#);
    }
    let (mut free, _) = section.page.content_size()?;
    for (i, col) in section.columns.iter().enumerate() {
        let last = i + 1 == count;
        if last && col.gap_after != 0 {
            return Err(Error::Unrepresentable);
        }
        let gap = if last {
            free.checked_sub(col.width).ok_or(Error::Unrepresentable)?
        } else {
            col.gap_after
        };
        let gross = col.width.checked_add(gap).ok_or(Error::Limit)?;
        free = free.checked_sub(gross).ok_or(Error::Unrepresentable)?;
        value.push_str(&format!(r#"<style:column style:rel-width="{gross}*" fo:start-indent="0pt" fo:end-indent="{}"/>"#, points(gap)));
    }
    value.push_str("</style:columns>");
    Ok(value)
}

fn margin(key: &str, edge: i32, distance: u32, present: bool) -> Result<(String, String)> {
    if !present {
        if distance != Page::default().header {
            return Err(Error::Unrepresentable);
        }
        return Ok((points(edge), String::new()));
    }
    let height = u32::try_from(edge)
        .ok()
        .and_then(|v| v.checked_sub(distance))
        .ok_or(Error::Unrepresentable)?;
    Ok((
        points(distance),
        format!(
            r#"<style:{key}-style><style:header-footer-properties svg:height="{}"/></style:{key}-style>"#,
            points(height)
        ),
    ))
}

pub(super) fn xml(section: &Section, name: &str, version: &str, regular: bool) -> Result<String> {
    if section.grid.is_some() || section.borders.is_some() || section.line_numbers.is_some() {
        return Err(Error::Unrepresentable);
    }
    let p = section.page;
    let usage = match (regular, section.start, p.mirror) {
        (true, _, true) | (_, SectionBreak::NextPage, true) => "mirrored",
        (true, _, false) | (_, SectionBreak::NextPage, false) => "all",
        (_, SectionBreak::OddPage, false) => "right",
        (_, SectionBreak::EvenPage, false) => "left",
        _ => return Err(Error::Unrepresentable),
    };
    let gutter = match (version, p.gutter) {
        (_, 0) => String::new(),
        ("1.4", gap) => format!(r#" style:margin-gutter="{}""#, points(gap)),
        _ => return Err(Error::Unrepresentable),
    };
    let format = match section.number_format {
        NumberFormat::Decimal => "1",
        NumberFormat::UpperRoman => "I",
        NumberFormat::LowerRoman => "i",
        NumberFormat::UpperLetter => "A",
        NumberFormat::LowerLetter => "a",
        _ => return Err(Error::Unrepresentable),
    };
    let start = if regular { None } else { section.number_start };
    let number = start
        .map(|v| format!(r#" style:first-page-number="{v}""#))
        .unwrap_or_default();
    let has_data = |header: &eoc_model::HeaderFooter| {
        header.odd.is_some() || header.first.is_some() || header.even.is_some()
    };
    let (top, header) = margin("header", p.top, p.header, has_data(&section.header))?;
    let (bottom, footer) = margin("footer", p.bottom, p.footer, has_data(&section.footer))?;
    let orientation = match p.orientation {
        Orientation::Portrait => "portrait",
        Orientation::Landscape => "landscape",
    };
    Ok(format!(
        r#"<style:page-layout xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:svg="{SVG}" style:name="{name}" style:page-usage="{usage}"><style:page-layout-properties fo:page-width="{}" fo:page-height="{}" style:print-orientation="{orientation}" fo:margin-left="{}" fo:margin-right="{}" fo:margin-top="{top}" fo:margin-bottom="{bottom}" style:num-format="{format}"{gutter}{number}>{}</style:page-layout-properties>{header}{footer}</style:page-layout>"#,
        points(p.width),
        points(p.height),
        points(p.left),
        points(p.right),
        column_xml(section)?,
    ))
}
