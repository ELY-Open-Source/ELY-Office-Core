use eoc_model::{
    Column, DocumentGrid, GridKind, LineNumbers, LineRestart, NumberFormat, Orientation, Page,
    Section, SectionBreak, Theme,
};
use roxmltree::Node;

use super::{Flags, decimal, flag, on, one};
use crate::{Error, Result, xml};

const MAX_COLUMNS: usize = 45;

// ST_TwipsMeasure also admits universal measures in Strict documents.
pub(in crate::word) fn measure<T: TryFrom<i64>>(raw: Option<&str>, default: T) -> Result<T> {
    let Some(value) = raw.map(str::trim_ascii) else {
        return Ok(default);
    };
    let twips = if let Ok(number) = value.parse::<i64>() {
        number
    } else {
        let (number, unit) = value
            .split_at_checked(value.len().saturating_sub(2))
            .ok_or(Error::InvalidPackage)?;
        let scale = match unit {
            "pt" => 20.0,
            "in" => 1440.0,
            "mm" => 1440.0 / 25.4,
            "cm" => 1440.0 / 2.54,
            "pi" | "pc" => 240.0,
            _ => return Err(Error::InvalidPackage),
        };
        if !number
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'.' | b'-'))
        {
            return Err(Error::InvalidPackage);
        }
        let n = number.parse::<f64>().map_err(|_| Error::InvalidPackage)?;
        (scale * n).round() as i64
    };
    T::try_from(twips).map_err(|_| Error::InvalidPackage)
}

fn integer(raw: &str) -> Result<u32> {
    raw.trim_ascii().parse().map_err(|_| Error::InvalidPackage)
}

/// The page that Word 16.0.20625 takes where a file names no size and no margins.
fn unnamed(mirror: bool) -> Page {
    Page {
        width: 12240,
        height: 15840,
        left: 1800,
        right: 1800,
        mirror,
        ..Page::default()
    }
}

/// The section of text behind which the file has no section properties.
pub(super) fn implied(flags: Flags) -> Section {
    Section {
        page: unnamed(flags.mirror),
        different_even: flags.even,
        ..Section::default()
    }
}

fn dimensions(node: Node<'_, '_>, w: &str, mirror: bool) -> Result<Page> {
    let mut page = unnamed(mirror);
    if let Some(size) = one(node, w, "pgSz")? {
        page.width = measure(size.attribute((w, "w")), page.width)?;
        page.height = measure(size.attribute((w, "h")), page.height)?;
        page.orientation = match size.attribute((w, "orient")) {
            None | Some("portrait") => Orientation::Portrait,
            Some("landscape") => Orientation::Landscape,
            _ => return Err(Error::InvalidPackage),
        };
    }
    if let Some(margins) = one(node, w, "pgMar")? {
        let attr = |name: &str| margins.attribute((w, name));
        page.top = measure(attr("top"), page.top)?;
        page.bottom = measure(attr("bottom"), page.bottom)?;
        page.left = measure(attr("left"), page.left)?;
        page.right = measure(attr("right"), page.right)?;
        page.header = measure(attr("header"), page.header)?;
        page.footer = measure(attr("footer"), page.footer)?;
        page.gutter = measure(attr("gutter"), page.gutter)?;
    }
    Ok(page)
}

fn columns(node: Node<'_, '_>, w: &str, page: Page) -> Result<Vec<Column>> {
    let mut result = Vec::new();
    if !on(node.attribute((w, "equalWidth")), true)? {
        for col in xml::children(node).filter(|n| n.has_tag_name((w, "col"))) {
            if result.len() == MAX_COLUMNS {
                return Err(Error::Limit);
            }
            let width = measure(col.attribute((w, "w")), 0u32)?;
            let gap_after = measure(col.attribute((w, "space")), 0u32)?;
            result.push(Column { width, gap_after });
        }
        return Ok(result);
    }
    let count = node
        .attribute((w, "num"))
        .map(integer)
        .transpose()?
        .unwrap_or(1);
    if count == 0 {
        return Err(Error::InvalidPackage);
    }
    if count > MAX_COLUMNS as u32 {
        return Err(Error::Limit);
    }
    if count == 1 {
        return Ok(result);
    }
    let gap = measure(node.attribute((w, "space")), 720u32)?;
    let (content, _) = page.content_size()?;
    let free = gap
        .checked_mul(count - 1)
        .and_then(|n| content.checked_sub(n))
        .ok_or(Error::InvalidPackage)?;
    for index in 0..count {
        result.push(Column {
            width: free / count + u32::from(index < free % count),
            gap_after: if index + 1 == count { 0 } else { gap },
        });
    }
    Ok(result)
}

// ECMA-376-1 §17.6.5. charSpace is a signed adjustment in 1/4096 pt, not a twip count.
fn grid(node: Node<'_, '_>, w: &str) -> Result<DocumentGrid> {
    let kind = match node.attribute((w, "type")) {
        None => None,
        Some("default") => Some(GridKind::Default),
        Some("lines") => Some(GridKind::Lines),
        Some("linesAndChars") => Some(GridKind::LinesAndChars),
        Some("snapToChars") => Some(GridKind::SnapToChars),
        _ => return Err(Error::InvalidPackage),
    };
    Ok(DocumentGrid {
        kind,
        line_pitch: decimal(node.attribute((w, "linePitch")))?,
        char_space: decimal(node.attribute((w, "charSpace")))?,
    })
}

pub(super) fn grid_name(kind: &GridKind) -> &'static str {
    match kind {
        GridKind::Default => "default",
        GridKind::Lines => "lines",
        GridKind::LinesAndChars => "linesAndChars",
        GridKind::SnapToChars => "snapToChars",
    }
}

/// Whether Word shows these numbers. It counts in 16 bits and allows a distance of 22 inches.
pub(super) fn holds(numbers: LineNumbers) -> bool {
    numbers.start < 65_534 && numbers.distance.is_none_or(|twips| twips <= 31_680)
}

/// Nothing for a section that states no step, for which Word shows no numbers. Word keeps 16 bits
/// of each value.
fn line_numbers(node: Node<'_, '_>, w: &str) -> Result<Option<LineNumbers>> {
    let attr = |key| node.attribute((w, key));
    let count = |key| -> Result<i64> {
        let value = attr(key).map(|value| value.trim_ascii().parse::<i64>());
        let value = value.transpose().map_err(|_| Error::InvalidPackage)?;
        Ok(value.unwrap_or(0))
    };
    let every = count("countBy")? as u16;
    if every == 0 {
        return Ok(None);
    }
    Ok(Some(LineNumbers {
        every,
        start: u32::from(count("start")? as u16),
        distance: u32::try_from(measure(attr("distance"), 0i64)? as i16)
            .ok()
            .filter(|&twips| twips > 0),
        restart: match attr("restart") {
            None | Some("newPage") => LineRestart::Page,
            Some("newSection") => LineRestart::Section,
            Some("continuous") => LineRestart::Never,
            _ => return Err(Error::InvalidPackage),
        },
    }))
}

pub(super) fn read(
    node: Node<'_, '_>,
    w: &str,
    flags: Flags,
    theme: Option<&Theme>,
) -> Result<Section> {
    let mut section = Section {
        notes: super::notes::read(node, w)?,
        vertical_alignment: match one(node, w, "vAlign")? {
            None => eoc_model::PageAlignment::Top,
            Some(align) => match align.attribute((w, "val")) {
                Some("top") => eoc_model::PageAlignment::Top,
                Some("center") => eoc_model::PageAlignment::Center,
                Some("bottom") => eoc_model::PageAlignment::Bottom,
                Some("both") => eoc_model::PageAlignment::Justify,
                _ => return Err(Error::InvalidPackage),
            },
        },
        page: dimensions(node, w, flags.mirror)?,
        different_first: flag(node, w, "titlePg")?,
        different_even: flags.even,
        grid: one(node, w, "docGrid")?.map(|n| grid(n, w)).transpose()?,
        borders: one(node, w, "pgBorders")?
            .and_then(|node| crate::word::flow::page_borders(node, w, theme)),
        line_numbers: match one(node, w, "lnNumType")? {
            Some(node) => line_numbers(node, w)?,
            None => None,
        },
        ..Section::default()
    };
    if let Some(kind) = one(node, w, "type")? {
        section.start = match kind.attribute((w, "val")) {
            Some("continuous") => SectionBreak::Continuous,
            Some("nextPage") | None => SectionBreak::NextPage,
            Some("nextColumn") => SectionBreak::NextColumn,
            Some("oddPage") => SectionBreak::OddPage,
            Some("evenPage") => SectionBreak::EvenPage,
            _ => return Err(Error::InvalidPackage),
        };
    }
    if let Some(num) = one(node, w, "pgNumType")? {
        section.number_start = num.attribute((w, "start")).map(integer).transpose()?;
        section.number_format = match num.attribute((w, "fmt")) {
            Some(name) => NumberFormat::from_word(name).ok_or(Error::Unsupported)?,
            None => NumberFormat::Decimal,
        };
    }
    if let Some(cols) = one(node, w, "cols")? {
        section.columns = columns(cols, w, section.page)?;
        section.separator = on(cols.attribute((w, "sep")), false)?;
    }
    section.validate()?;
    Ok(section)
}

pub(super) fn break_name(value: SectionBreak) -> &'static str {
    match value {
        SectionBreak::NextPage => "nextPage",
        SectionBreak::Continuous => "continuous",
        SectionBreak::NextColumn => "nextColumn",
        SectionBreak::OddPage => "oddPage",
        SectionBreak::EvenPage => "evenPage",
    }
}

pub(super) fn restart_name(value: LineRestart) -> &'static str {
    match value {
        LineRestart::Page => "newPage",
        LineRestart::Section => "newSection",
        LineRestart::Never => "continuous",
    }
}

pub(super) fn format_name(value: NumberFormat) -> &'static str {
    value.word()
}

pub(super) fn columns_xml(section: &Section, w: &str) -> Result<String> {
    let count = section.columns.len();
    if count > MAX_COLUMNS {
        return Err(Error::Limit);
    }
    let mut value = format!(
        r#"<w:cols xmlns:w="{w}" w:equalWidth="{}" w:num="{}" w:sep="{}">"#,
        u8::from(count == 0),
        count.max(1),
        u8::from(section.separator),
    );
    for col in &section.columns {
        value.push_str(&format!(
            r#"<w:col w:w="{}" w:space="{}"/>"#,
            col.width, col.gap_after
        ));
    }
    value.push_str("</w:cols>");
    Ok(value)
}
