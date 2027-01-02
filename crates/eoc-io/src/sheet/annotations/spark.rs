//! [MS-XLSX] 2.6.23. The look of a sparkline group.
use eoc_model::{SheetColor, SparkGaps, SparkKind, SparkLimit, SparkLook, SparkNumber};

use super::*;
use crate::sheet::constraints::flag;
use crate::sheet::styles::Colors;
use crate::xml::finite_number;

fn finite(text: &str) -> Result<SparkNumber> {
    SparkNumber::new(finite_number(text)?).ok_or(Error::InvalidXml)
}

fn color(group: Node<'_, '_>, name: &str) -> Result<Option<SheetColor>> {
    let node = group.children().find(|n| n.has_tag_name((X14, name)));
    node.map(stated).transpose()
}

/// The color that an element states. One of the theme stays one.
pub(super) fn stated(node: Node<'_, '_>) -> Result<SheetColor> {
    if let Some(slot) = node.attribute("theme") {
        let slot = slot.parse().map_err(|_| Error::InvalidXml)?;
        let tint = finite(node.attribute("tint").unwrap_or("0"))?;
        return Ok(SheetColor::Theme { slot, tint });
    }
    let rgb = Colors::default().resolve(Some(node), [0; 3])?;
    Ok(SheetColor::Rgb(rgb))
}

/// The attributes that state a color in the file.
pub(super) fn attributes(color: SheetColor) -> String {
    match color {
        SheetColor::Rgb([r, g, b]) => format!(r#"rgb="FF{r:02X}{g:02X}{b:02X}""#),
        SheetColor::Theme { slot, tint } if tint.get() == 0. => format!(r#"theme="{slot}""#),
        SheetColor::Theme { slot, tint } => {
            format!(r#"theme="{slot}" tint="{}""#, tint.get())
        }
    }
}

fn limit(group: Node<'_, '_>, kind: &str, value: &str) -> Result<SparkLimit> {
    Ok(match group.attribute(kind) {
        None | Some("individual") => SparkLimit::Own,
        Some("group") => SparkLimit::Group,
        // Without its number a fixed end has nothing to hold on to.
        Some("custom") => match group.attribute(value) {
            Some(number) => SparkLimit::Fixed(finite(number)?),
            None => SparkLimit::Own,
        },
        Some(_) => return Err(Error::InvalidXml),
    })
}

pub(super) fn look(group: Node<'_, '_>) -> Result<SparkLook> {
    let on = |key| flag(group, key).map(|value| value.unwrap_or(false));
    let usual = SparkLook::default();
    let point = |key, name| -> Result<Option<SheetColor>> {
        if !on(key)? {
            return Ok(None);
        }
        Ok(Some(color(group, name)?.unwrap_or_default()))
    };
    Ok(SparkLook {
        kind: match group.attribute("type") {
            None | Some("line") => SparkKind::Line,
            Some("column") => SparkKind::Column,
            Some("stacked") => SparkKind::WinLoss,
            Some(_) => return Err(Error::InvalidXml),
        },
        gaps: match group.attribute("displayEmptyCellsAs") {
            None | Some("zero") => SparkGaps::Zero,
            Some("gap") => SparkGaps::Gap,
            Some("span") => SparkGaps::Connect,
            Some(_) => return Err(Error::InvalidXml),
        },
        weight: group
            .attribute("lineWeight")
            .map_or(Ok(usual.weight), finite)?,
        low: limit(group, "minAxisType", "manualMin")?,
        high: limit(group, "maxAxisType", "manualMax")?,
        axis: on("displayXAxis")?,
        backwards: on("rightToLeft")?,
        hidden_cells: on("displayHidden")?,
        series: color(group, "colorSeries")?.unwrap_or(usual.series),
        axis_color: color(group, "colorAxis")?.unwrap_or_default(),
        highest: point("high", "colorHigh")?,
        lowest: point("low", "colorLow")?,
        first: point("first", "colorFirst")?,
        last: point("last", "colorLast")?,
        negative: point("negative", "colorNegative")?,
        markers: point("markers", "colorMarkers")?,
    })
}
