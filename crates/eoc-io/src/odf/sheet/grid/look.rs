//! ODF 1.4 Part 3 §§17.18, 20.183, 20.221 and 20.299–20.384. Cells have solid backgrounds only.
use std::cell::Cell;

use eoc_model::{
    BorderLine, CellAlignment, CellBorders, CellFill, CellHorizontal, CellLook, CellVertical,
    LineStyle,
};

use super::font::Face;
use super::styles::{Catalog, Change};
use super::*;
use crate::odf::STYLE;
use crate::odf::slides::{cm, scaled_emu};
use crate::odf::text::FO;

pub(super) fn color(value: &str) -> Result<[u8; 3]> {
    let digits = value
        .trim()
        .strip_prefix('#')
        .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or(Error::InvalidXml)?;
    let [_, r, g, b] = u32::from_str_radix(digits, 16)
        .map_err(|_| Error::InvalidXml)?
        .to_be_bytes();
    Ok([r, g, b])
}

const LINES: [(&str, LineStyle); 8] = [
    ("solid", LineStyle::Solid),
    ("dotted", LineStyle::Dotted),
    ("dashed", LineStyle::Dashed),
    ("double", LineStyle::Double),
    ("groove", LineStyle::Groove),
    ("ridge", LineStyle::Ridge),
    ("inset", LineStyle::Inset),
    ("outset", LineStyle::Outset),
];

// The three parts of an XSL border may come in any order.
fn line(value: &str) -> Result<Option<BorderLine>> {
    let mut width = None;
    let mut style = None;
    let mut rgb = [0; 3];
    for part in value.split_ascii_whitespace() {
        match part {
            "none" | "hidden" => return Ok(None),
            "thin" => width = Some(9525),
            "medium" => width = Some(19_050),
            "thick" => width = Some(28_575),
            // Written by office programs beside the XSL styles.
            "fine-dashed" => style = Some(LineStyle::Dashed),
            "dash-dot" => style = Some(LineStyle::DashDot),
            "dash-dot-dot" => style = Some(LineStyle::DashDotDot),
            "double-thin" => style = Some(LineStyle::Double),
            _ if part.starts_with('#') => rgb = color(part)?,
            _ if part.starts_with(|c: char| c.is_ascii_digit() || c == '.') => {
                width = Some(u32::try_from(scaled_emu(part, 1)?).map_err(|_| Error::InvalidXml)?);
            }
            _ => {
                let (_, kind) = LINES
                    .iter()
                    .find(|(name, _)| *name == part)
                    .ok_or(Error::InvalidXml)?;
                style = Some(*kind);
            }
        }
    }
    // XSL gives a border without a style no line, and one without a width the medium width.
    Ok(style
        .map(|style| BorderLine {
            width_emu: width.unwrap_or(19_050),
            style,
            rgb,
        })
        .filter(|line| line.width_emu > 0))
}

fn degrees(value: &str) -> Result<i32> {
    let value = value.trim();
    let end = value
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(end);
    let number = crate::xml::finite_number(number)?;
    let degrees = match unit {
        "" | "deg" => number,
        "grad" => number * 0.9,
        "rad" => number.to_degrees(),
        _ => return Err(Error::InvalidXml),
    };
    Ok(degrees.rem_euclid(360.).round() as i32 % 360)
}

/// The rotation angle of a cell, whose quarter turns are kept apart from the other angles.
pub(super) fn angle(reading: Option<CellReading>, look: &CellLook) -> i16 {
    match reading.map(CellReading::direction) {
        Some(CellDirection::BottomToTop) => 90,
        Some(CellDirection::TopToBottom) => 270,
        _ => look.alignment.rotation.rem_euclid(360),
    }
}

/// The quarter turn that a rotation angle stands for.
pub(super) fn quarter(angle: &str) -> Option<CellDirection> {
    match degrees(angle) {
        Ok(90) => Some(CellDirection::BottomToTop),
        Ok(270) => Some(CellDirection::TopToBottom),
        _ => None,
    }
}

fn flag(value: Option<&str>) -> Result<bool> {
    match value.map(str::trim) {
        Some("true" | "1") => Ok(true),
        None | Some("false" | "0") => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

/// An unreadable value stays in the file and counts as absent.
pub(super) fn known<T>(value: Result<T>, absent: T, unread: &Cell<bool>) -> Result<T> {
    match value {
        Err(Error::Limit) => Err(Error::Limit),
        Err(_) => {
            unread.set(true);
            Ok(absent)
        }
        value => value,
    }
}

fn alignment(
    catalog: &Catalog<'_, '_>,
    name: Option<&str>,
    unread: &Cell<bool>,
) -> Result<CellAlignment> {
    let cell = |key| catalog.property(CELL, name, STYLE, key);
    let aligned = catalog.paragraph(name, FO, "text-align")?.map(str::trim);
    let horizontal = if known(flag(cell("repeat-content")?), false, unread)? {
        CellHorizontal::Fill
    } else if cell("text-align-source")? == Some("value-type") {
        CellHorizontal::General
    } else {
        match aligned {
            None => CellHorizontal::General,
            Some("start" | "left") => CellHorizontal::Left,
            Some("end" | "right") => CellHorizontal::Right,
            Some("center") => CellHorizontal::Center,
            Some("justify") => CellHorizontal::Justify,
            _ => known(Err(Error::InvalidXml), CellHorizontal::General, unread)?,
        }
    };
    let vertical = match cell("vertical-align")? {
        None | Some("automatic" | "bottom") => CellVertical::Bottom,
        Some("top") => CellVertical::Top,
        Some("middle") => CellVertical::Center,
        _ => known(Err(Error::InvalidXml), CellVertical::Bottom, unread)?,
    };
    // A percentage refers to the parent style, where a worksheet cell has no indent.
    let indent = match catalog.paragraph(name, FO, "margin-left")?.map(str::trim) {
        Some(value) if !value.ends_with('%') => {
            let indent = scaled_emu(value, 1)
                .and_then(|v| u32::try_from(v.max(0)).map_err(|_| Error::InvalidXml));
            known(indent, 0, unread)?
        }
        _ => 0,
    };
    let angle = known(
        cell("rotation-angle")?.map(degrees).transpose(),
        None,
        unread,
    )?;
    Ok(CellAlignment {
        horizontal,
        vertical,
        indent_emu: indent,
        rotation: match angle.unwrap_or(0) {
            90 | 270 => 0,
            n if n > 180 => (n - 360) as i16,
            n => n as i16,
        },
        stacked: cell("direction")? == Some("ttb"),
        shrink: known(flag(cell("shrink-to-fit")?), false, unread)?,
    })
}

/// Also tells whether a value could not be read.
pub(super) fn read(catalog: &Catalog<'_, '_>, name: Option<&str>) -> Result<(CellLook, bool)> {
    let unread = Cell::new(false);
    let fill = match catalog
        .property(CELL, name, FO, "background-color")?
        .map(str::trim)
    {
        None | Some("transparent") => None,
        Some(value) => known(
            color(value).map(|rgb| Some(CellFill::Solid(rgb))),
            None,
            &unread,
        )?,
    };
    // Within one style a side takes precedence over the shorthand. A nearer style beats both.
    let side = |key| -> Result<Option<BorderLine>> {
        let value = catalog.either(name, FO, key, "border")?;
        known(value.map_or(Ok(None), line), None, &unread)
    };
    let diagonal = |key| -> Result<Option<BorderLine>> {
        let value = catalog.property(CELL, name, STYLE, key)?;
        known(value.map_or(Ok(None), line), None, &unread)
    };
    let look = CellLook {
        font: super::font::read(catalog, name, &unread)?.against(&catalog.plain),
        fill,
        borders: CellBorders {
            left: side("border-left")?,
            top: side("border-top")?,
            right: side("border-right")?,
            bottom: side("border-bottom")?,
            down: diagonal("diagonal-tl-br")?,
            up: diagonal("diagonal-bl-tr")?,
        },
        alignment: alignment(catalog, name, &unread)?,
        check_box: false,
    };
    Ok((look, unread.get()))
}

fn encode_line(line: Option<BorderLine>) -> Result<String> {
    let Some(line) = line else {
        return Ok("none".into());
    };
    let (name, _) = LINES
        .iter()
        .find(|(_, style)| *style == line.style)
        .ok_or(Error::Unrepresentable)?;
    let [r, g, b] = line.rgb;
    let width = cm(line.width_emu.into());
    Ok(format!("{width} {name} #{r:02x}{g:02x}{b:02x}"))
}

/// Attributes that turn the old look into the new one. Everything else in the style stays.
pub(super) fn changes(plain: &Face, old: &CellLook, new: &CellLook) -> Result<Vec<Change>> {
    if new.check_box {
        return Err(Error::Unrepresentable);
    }
    let mut out = super::font::changes(&plain.with(&old.font)?, &plain.with(&new.font)?)?;
    if old.fill != new.fill {
        let value = match &new.fill {
            None => "transparent".to_owned(),
            Some(CellFill::Solid([r, g, b])) => format!("#{r:02x}{g:02x}{b:02x}"),
            Some(_) => return Err(Error::Unrepresentable),
        };
        out.push((FO, "background-color", Some(value)));
    }
    let (a, b) = (&old.borders, &new.borders);
    for (ns, key, widths, before, after) in [
        (FO, "border-left", "border-line-width-left", a.left, b.left),
        (FO, "border-top", "border-line-width-top", a.top, b.top),
        (
            FO,
            "border-right",
            "border-line-width-right",
            a.right,
            b.right,
        ),
        (
            FO,
            "border-bottom",
            "border-line-width-bottom",
            a.bottom,
            b.bottom,
        ),
        (
            STYLE,
            "diagonal-tl-br",
            "diagonal-tl-br-widths",
            a.down,
            b.down,
        ),
        (STYLE, "diagonal-bl-tr", "diagonal-bl-tr-widths", a.up, b.up),
    ] {
        if before == after {
            continue;
        }
        out.push((ns, key, Some(encode_line(after)?)));
        let parts = after
            .filter(|line| line.style == LineStyle::Double)
            .map(|line| {
                let part = cm(i128::from(line.width_emu) / 3);
                format!("{part} {part} {part}")
            });
        out.push((STYLE, widths, parts));
    }
    let (a, b) = (&old.alignment, &new.alignment);
    if a.horizontal != b.horizontal {
        let value = match b.horizontal {
            CellHorizontal::General | CellHorizontal::Fill => None,
            CellHorizontal::Left => Some("start"),
            CellHorizontal::Center => Some("center"),
            CellHorizontal::Right => Some("end"),
            CellHorizontal::Justify => Some("justify"),
            CellHorizontal::CenterAcross | CellHorizontal::Distributed => {
                return Err(Error::Unrepresentable);
            }
        };
        let source = if value.is_some() { "fix" } else { "value-type" };
        out.push((STYLE, "text-align-source", Some(source.into())));
        if let Some(value) = value {
            out.push((FO, "text-align", Some(value.into())));
        }
        if (a.horizontal == CellHorizontal::Fill) != (b.horizontal == CellHorizontal::Fill) {
            let repeat = b.horizontal == CellHorizontal::Fill;
            out.push((STYLE, "repeat-content", Some(repeat.to_string())));
        }
    }
    if a.vertical != b.vertical {
        let value = match b.vertical {
            CellVertical::Top => "top",
            CellVertical::Center => "middle",
            CellVertical::Bottom => "bottom",
            CellVertical::Justify | CellVertical::Distributed => {
                return Err(Error::Unrepresentable);
            }
        };
        out.push((STYLE, "vertical-align", Some(value.into())));
    }
    if a.indent_emu != b.indent_emu {
        out.push((FO, "margin-left", Some(cm(b.indent_emu.into()))));
    }
    if a.stacked != b.stacked {
        let value = if b.stacked { "ttb" } else { "ltr" };
        out.push((STYLE, "direction", Some(value.into())));
    }
    if a.shrink != b.shrink {
        out.push((STYLE, "shrink-to-fit", Some(b.shrink.to_string())));
    }
    Ok(out)
}
