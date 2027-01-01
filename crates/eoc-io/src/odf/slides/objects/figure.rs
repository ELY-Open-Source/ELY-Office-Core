//! Simple shapes outside slides, with a mark for what their style asks beyond the drawn form.
use eoc_model::{Drawing, DrawingStyle, Shape};
use roxmltree::Node;

use super::{geometry, line, paint, transform::Turn};
use crate::odf::slides::GraphicStyles;
use crate::odf::{DRAW, TEXT};
use crate::{Error, Result};

pub(in crate::odf) struct Figure {
    pub drawing: Drawing,
    pub style: DrawingStyle,
    pub partial: bool,
}

fn preset(node: Node<'_, '_>) -> Option<Shape> {
    let geometry = node
        .children()
        .find(|n| n.has_tag_name((DRAW, "enhanced-geometry")))?;
    match geometry.attribute((DRAW, "type"))? {
        "rectangle" | "ooxml-rect" => Some(Shape::Rectangle),
        "ellipse" | "ooxml-ellipse" => Some(Shape::Ellipse),
        _ => None,
    }
}

/// None for a shape without a drawn form.
pub(in crate::odf) fn read(
    node: Node<'_, '_>,
    styles: &GraphicStyles<'_, '_>,
) -> Result<Option<Figure>> {
    if node.has_attribute((DRAW, "transform")) || node.tag_name().namespace() != Some(DRAW) {
        return Ok(None);
    }
    let shape = match node.tag_name().name() {
        "rect" if !node.has_attribute((DRAW, "corner-radius")) => Shape::Rectangle,
        "ellipse" | "circle" if matches!(node.attribute((DRAW, "kind")), None | Some("full")) => {
            Shape::Ellipse
        }
        "custom-shape" => match preset(node) {
            Some(shape) => shape,
            None => return Ok(None),
        },
        "line" => {
            let drawing = match line::read(node) {
                Ok(drawing) => drawing,
                Err(Error::Unsupported | Error::Unrepresentable) => return Ok(None),
                Err(error) => return Err(error),
            };
            return Ok(Some(finish(node, styles, drawing)));
        }
        _ => return Ok(None),
    };
    let (left_emu, top_emu, width_emu, height_emu) = geometry(node)?;
    let drawing = Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape,
    };
    let filled = paint::inherited(node, styles).get(&(DRAW, "fill")).copied();
    if !matches!(filled, None | Some("none" | "solid")) {
        return Ok(None);
    }
    Ok(Some(finish(node, styles, drawing)))
}

fn finish(node: Node<'_, '_>, styles: &GraphicStyles<'_, '_>, drawing: Drawing) -> Figure {
    let mut style = paint::read(node, styles, Turn::default());
    let values = paint::inherited(node, styles);
    let get = |key| values.get(&(DRAW, key)).copied();
    let text = node
        .descendants()
        .filter(|n| n.tag_name().namespace() == Some(TEXT))
        .any(|n| {
            n.children()
                .any(|c| c.text().is_some_and(|s| !s.trim().is_empty()))
        });
    let partial = text
        || matches!(get("stroke"), Some(value) if value != "none" && value != "solid")
        || get("marker-start").is_some_and(|v| !v.is_empty())
        || get("marker-end").is_some_and(|v| !v.is_empty())
        || style.shadow.take().is_some()
        || style.fill.is_none() && style.stroke.is_none();
    Figure {
        drawing,
        style,
        partial,
    }
}
