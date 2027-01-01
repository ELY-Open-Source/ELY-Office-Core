use std::collections::BTreeMap;

use super::*;
use crate::odf::slides::scaled_emu;

type Properties<'a> = BTreeMap<(&'a str, &'a str), &'a str>;

fn inherited<'a>(frame: Node<'_, '_>, graphics: &GraphicStyles<'a, '_>) -> Result<Properties<'a>> {
    let (family, mut name) = clip::style_key(frame);
    if family != "graphic" {
        return Err(Error::Unsupported);
    }
    let mut properties = Properties::new();
    let mut seen = Vec::new();
    loop {
        let Some(style) = graphics.get(&(family, name)) else {
            if name.is_empty() {
                break;
            }
            return Err(Error::Unsupported);
        };
        let style = style.ok_or(Error::Unsupported)?;
        if seen.contains(&style) {
            return Err(Error::Unsupported);
        }
        if seen.len() == 64 {
            return Err(Error::Limit);
        }
        seen.push(style);
        if let Some(props) = clip::properties(style)? {
            for attr in props.attributes() {
                if let Some(ns @ (FO | STYLE | DRAW | TEXT)) = attr.namespace() {
                    properties
                        .entry((ns, attr.name()))
                        .or_insert(attr.value().trim_ascii());
                }
            }
            if let Some(margin) = props.attribute((FO, "margin")) {
                for side in MARGINS {
                    properties.entry((FO, side)).or_insert(margin.trim_ascii());
                }
            }
        }
        if name.is_empty() {
            break;
        }
        name = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
    }
    Ok(properties)
}

fn anchor<'a>(frame: Node<'a, '_>, properties: &Properties<'a>) -> &'a str {
    frame
        .attribute((TEXT, "anchor-type"))
        .or_else(|| properties.get(&(TEXT, "anchor-type")).copied())
        .unwrap_or("paragraph")
}

/// Only these anchors have a position in the text. The others belong to the whole paragraph or page.
pub(in crate::odf::picture) fn in_text(
    frame: Node<'_, '_>,
    graphics: &GraphicStyles<'_, '_>,
) -> bool {
    let properties = inherited(frame, graphics).unwrap_or_default();
    matches!(anchor(frame, &properties), "char" | "as-char")
}

fn boolean(value: Option<&str>, fallback: bool) -> Result<bool> {
    match value {
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        None => Ok(fallback),
        _ => Err(Error::Unsupported),
    }
}

fn floating(layout: &mut PictureLayout, anchor: &str, properties: &Properties<'_>) -> Result<()> {
    let get = |name| properties.get(&(STYLE, name)).copied();
    let by_page = anchor == "page";
    layout.horizontal = match get("horizontal-rel") {
        Some("page") => HorizontalOrigin::Page,
        Some("page-content") => HorizontalOrigin::Margin,
        Some("paragraph") if !by_page => HorizontalOrigin::Column,
        Some("char") if anchor == "char" => HorizontalOrigin::Character,
        None if by_page => HorizontalOrigin::Page,
        None => HorizontalOrigin::Column,
        _ => return Err(Error::Unsupported),
    };
    layout.vertical = match get("vertical-rel") {
        Some("page") => VerticalOrigin::Page,
        Some("page-content") => VerticalOrigin::Margin,
        Some("paragraph") if !by_page => VerticalOrigin::Paragraph,
        None if by_page => VerticalOrigin::Page,
        None => VerticalOrigin::Paragraph,
        _ => return Err(Error::Unsupported),
    };
    layout.align_x = match get("horizontal-pos") {
        None | Some("from-left") => None,
        Some("left") => Some(AnchorAlign::Start),
        Some("right") => Some(AnchorAlign::End),
        Some("center") => Some(AnchorAlign::Center),
        Some("inside") => Some(AnchorAlign::Inside),
        Some("outside") => Some(AnchorAlign::Outside),
        _ => return Err(Error::Unsupported),
    };
    layout.align_y = match get("vertical-pos") {
        None | Some("from-top") => None,
        Some("top") => Some(AnchorAlign::Start),
        Some("bottom") => Some(AnchorAlign::End),
        Some("middle") => Some(AnchorAlign::Center),
        _ => return Err(Error::Unsupported),
    };
    layout.wrap = match get("wrap").unwrap_or("none") {
        "none" => WrapMode::TopBottom,
        "run-through" => match get("run-through").unwrap_or("foreground") {
            "foreground" => WrapMode::InFront,
            "background" => WrapMode::Behind,
            _ => return Err(Error::Unsupported),
        },
        side => {
            layout.side = match side {
                "parallel" => WrapSide::Both,
                "left" => WrapSide::Left,
                "right" => WrapSide::Right,
                "biggest" => WrapSide::Largest,
                _ => return Err(Error::Unsupported),
            };
            if get("number-wrapped-paragraphs").is_some_and(|v| v != "no-limit") {
                return Err(Error::Unsupported);
            }
            if boolean(get("wrap-contour"), false)? {
                match get("wrap-contour-mode") {
                    Some("outside") => WrapMode::Tight,
                    Some("full") => WrapMode::Through,
                    _ => return Err(Error::Unsupported),
                }
            } else {
                WrapMode::Square
            }
        }
    };
    Ok(())
}

pub(in crate::odf::picture) fn layout(
    frame: Node<'_, '_>,
    graphics: &GraphicStyles<'_, '_>,
    drawing: &mut Drawing,
) -> Result<PictureLayout> {
    if frame.has_attribute((TEXT, "anchor-page-number"))
        || frame.has_attribute((STYLE, "rel-width"))
        || frame.has_attribute((STYLE, "rel-height"))
    {
        return Err(Error::Unsupported);
    }
    let properties = inherited(frame, graphics)?;
    let anchor = anchor(frame, &properties);
    let mut layout = PictureLayout::default();
    for (index, key) in MARGINS.iter().enumerate() {
        if let Some(value) = properties.get(&(FO, *key)) {
            layout.distances[index] = u32::try_from(scaled_emu(value, 1).map_err(|e| {
                if e == Error::Limit {
                    e
                } else {
                    Error::Unsupported
                }
            })?)
            .map_err(|_| Error::Unsupported)?;
        }
    }
    if let Some(value) = properties.get(&(DRAW, "allow-overlap")) {
        if !modern(frame.document().root_element()) {
            return Err(Error::Unsupported);
        }
        layout.allow_overlap = boolean(Some(value), true)?;
    }
    match anchor {
        "as-char" => {}
        "paragraph" | "page" | "char" => floating(&mut layout, anchor, &properties)?,
        _ => return Err(Error::Unsupported),
    }
    layout.contour = contour::read(frame, drawing)?;
    let offsets = (drawing.left_emu, drawing.top_emu);
    if layout.align_x.is_some() {
        drawing.left_emu = 0;
    }
    if layout.align_y.is_some() {
        drawing.top_emu = 0;
    }
    if layout.validate(drawing).is_err() {
        (drawing.left_emu, drawing.top_emu) = offsets;
        return Err(Error::Unsupported);
    }
    Ok(layout)
}
