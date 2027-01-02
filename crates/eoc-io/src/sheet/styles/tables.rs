//! Table styles that a workbook defines itself: names with parts, each of which points to a differential format.
use std::sync::Arc;

use eoc_model::{EMU_PER_LOGICAL_PX, StyleColor, StyleLine, StylePart, TableStyle, TableStyles};

use super::look::{Colors, line};
use super::*;
use crate::sheet::Face;
use crate::sheet::constraints::flag;
use crate::xml::finite_number;

/// The parts by the numbers of Excel.
const PARTS: [&str; 28] = [
    "wholeTable",
    "headerRow",
    "totalRow",
    "firstColumn",
    "lastColumn",
    "firstRowStripe",
    "secondRowStripe",
    "firstColumnStripe",
    "secondColumnStripe",
    "firstHeaderCell",
    "lastHeaderCell",
    "firstTotalCell",
    "lastTotalCell",
    "firstSubtotalColumn",
    "secondSubtotalColumn",
    "thirdSubtotalColumn",
    "firstSubtotalRow",
    "secondSubtotalRow",
    "thirdSubtotalRow",
    "blankRow",
    "firstColumnSubheading",
    "secondColumnSubheading",
    "thirdColumnSubheading",
    "firstRowSubheading",
    "secondRowSubheading",
    "thirdRowSubheading",
    "pageFieldLabels",
    "pageFieldValues",
];
const STRIPES: std::ops::Range<usize> = 5..9;

fn color(node: Option<Node<'_, '_>>, colors: &Colors) -> Result<Option<StyleColor>> {
    let Some(node) = node else { return Ok(None) };
    // A theme color follows the theme, and every other one is settled now.
    if let Some(slot) = node.attribute("theme") {
        let slot = slot.parse().map_err(|_| Error::InvalidXml)?;
        let tint = node.attribute("tint").map_or(Ok(0.), finite_number)?;
        if slot < 12 {
            return Ok(Some(StyleColor::Theme { slot, tint }));
        }
    }
    Ok(Some(StyleColor::Rgb(colors.resolve(Some(node), [0; 3])?)))
}

fn part(format: Node<'_, '_>, colors: &Colors) -> Result<StylePart> {
    let mut part = StylePart::default();
    if let Some(font) = child(format, "font")? {
        let stated = |name| -> Result<Option<bool>> {
            let Some(node) = child(font, name)? else {
                return Ok(None);
            };
            Ok(Some(flag(node, "val")?.unwrap_or(true)))
        };
        part.bold = stated("b")?;
        part.italic = stated("i")?;
        part.underline = child(font, "u")?.map(Face::line).transpose()?;
        part.strike = child(font, "strike")?.map(Face::crossed).transpose()?;
        part.font = color(child(font, "color")?, colors)?;
    }
    if let Some(fill) = child(format, "fill")?
        && let Some(pattern) = child(fill, "patternFill")?
        && pattern.attribute("patternType") != Some("none")
    {
        // A solid differential fill states its color as that of the background.
        let solid = matches!(pattern.attribute("patternType"), None | Some("solid"));
        let [back, front] = [child(pattern, "bgColor")?, child(pattern, "fgColor")?];
        let shown = if solid {
            back.or(front)
        } else {
            front.or(back)
        };
        part.fill = color(shown, colors)?;
    }
    if let Some(border) = child(format, "border")? {
        let names = ["left", "top", "bottom", "right", "vertical", "horizontal"];
        for (edge, name) in names.into_iter().enumerate() {
            let strict = match name {
                "left" => "start",
                "right" => "end",
                name => name,
            };
            let node = child(border, name)?.or(child(border, strict)?);
            let Some(found) = line(node, colors)? else {
                continue;
            };
            let ink = node.map(|node| child(node, "color")).transpose()?.flatten();
            part.lines[edge] = Some(StyleLine {
                pixels: found.width_emu / EMU_PER_LOGICAL_PX as u32,
                style: found.style,
                color: color(ink, colors)?.unwrap_or(StyleColor::Rgb(found.rgb)),
            });
        }
    }
    Ok(part)
}

/// A style with a part that cannot be read is left out, and its tables are named as not drawn.
pub(in crate::sheet) fn read(root: Option<Node<'_, '_>>, colors: &Colors) -> Result<TableStyles> {
    let mut styles = TableStyles::new();
    let Some(root) = root else { return Ok(styles) };
    let Some(list) = child(root, "tableStyles")? else {
        return Ok(styles);
    };
    let formats: Vec<_> = child(root, "dxfs")?
        .into_iter()
        .flat_map(|list| children(list, "dxf"))
        .collect();
    for node in children(list, "tableStyle") {
        let Some(name) = node.attribute("name") else {
            continue;
        };
        let style = || -> Result<TableStyle> {
            let mut style = TableStyle::default();
            for element in children(node, "tableStyleElement") {
                let name = element.attribute("type").ok_or(Error::InvalidXml)?;
                let place = PARTS.iter().position(|part| *part == name);
                let place = place.ok_or(Error::InvalidXml)?;
                let number = |key: &str| {
                    let value = element.attribute(key).map(str::parse::<u32>);
                    value.transpose().map_err(|_| Error::InvalidXml)
                };
                if STRIPES.contains(&place) {
                    let size = number("size")?.unwrap_or(1);
                    if !(1..=9).contains(&size) {
                        return Err(Error::InvalidXml);
                    }
                    style.bands[place - STRIPES.start] = size;
                }
                if let Some(index) = number("dxfId")? {
                    let format = formats.get(index as usize).ok_or(Error::InvalidXml)?;
                    style.parts[place] = Some(part(*format, colors)?);
                }
            }
            Ok(style)
        };
        match style() {
            Ok(style) => {
                styles.insert(name.to_owned(), Arc::new(style));
            }
            Err(Error::Limit) => return Err(Error::Limit),
            Err(code) => eprintln!("stage=table_style code={code:?}"),
        }
    }
    Ok(styles)
}
