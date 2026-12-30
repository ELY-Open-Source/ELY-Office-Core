use eoc_model::{Drawing, PictureLayout};
use roxmltree::Node;

use crate::odf::{
    DRAW, SVG,
    slides::{cm, scaled_emu},
};
use crate::xml::Edits;
use crate::{Error, Result};

fn polygon<'a, 'i>(frame: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut nodes = frame.children().filter(|n| {
        n.has_tag_name((DRAW, "contour-polygon")) || n.has_tag_name((DRAW, "contour-path"))
    });
    let Some(node) = nodes.next() else {
        return Ok(None);
    };
    if nodes.next().is_some()
        || node.has_children()
        || !node.has_tag_name((DRAW, "contour-polygon"))
        || node.attributes().any(|a| {
            !matches!(
                (a.namespace(), a.name()),
                (Some(DRAW), "points" | "recreate-on-edit")
                    | (Some(SVG), "viewBox" | "width" | "height")
            )
        })
        || !matches!(
            node.attribute((DRAW, "recreate-on-edit")),
            None | Some("false" | "0")
        )
    {
        return Err(Error::Unsupported);
    }
    Ok(Some(node))
}

fn number(raw: &str) -> Result<i64> {
    raw.parse().map_err(|_| Error::Unsupported)
}

fn normalized(raw: &str, start: i64, length: i64) -> Result<i32> {
    let value = (i128::from(number(raw)?) - i128::from(start)) * 21600;
    let divisor = i128::from(length);
    if divisor <= 0 || value % divisor != 0 {
        return Err(Error::Unsupported);
    }
    i32::try_from(value / divisor).map_err(|_| Error::Unsupported)
}

pub(super) fn read(frame: Node<'_, '_>, drawing: &Drawing) -> Result<Vec<(i32, i32)>> {
    let Some(p) = polygon(frame)? else {
        return Ok(Vec::new());
    };
    for (key, expected) in [("width", drawing.width_emu), ("height", drawing.height_emu)] {
        let raw = p.attribute((SVG, key)).ok_or(Error::Unsupported)?;
        if scaled_emu(raw, 1)? != i128::from(expected) {
            return Err(Error::Unsupported);
        }
    }
    let mut view = p
        .attribute((SVG, "viewBox"))
        .ok_or(Error::Unsupported)?
        .split_ascii_whitespace()
        .map(number);
    let mut next = || view.next().ok_or(Error::Unsupported)?;
    let (x, y, w, h) = (next()?, next()?, next()?, next()?);
    if view.next().is_some() {
        return Err(Error::Unsupported);
    }
    let mut result = Vec::new();
    for point in p
        .attribute((DRAW, "points"))
        .ok_or(Error::Unsupported)?
        .split_ascii_whitespace()
    {
        if result.len() == 65536 {
            return Err(Error::Limit);
        }
        let (a, b) = point.split_once(',').ok_or(Error::Unsupported)?;
        result.try_reserve(1).map_err(|_| Error::Limit)?;
        result.push((normalized(a, x, w)?, normalized(b, y, h)?));
    }
    if result.len() < 3 {
        return Err(Error::Unsupported);
    }
    Ok(result)
}

pub(in crate::odf::picture) fn xml(drawing: &Drawing, layout: &PictureLayout) -> String {
    if layout.contour.is_empty() {
        return String::new();
    }
    let width = cm(drawing.width_emu.into());
    let height = cm(drawing.height_emu.into());
    let points = layout
        .contour
        .iter()
        .map(|(x, y)| format!("{x},{y}"))
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        r#"<draw:contour-polygon xmlns:draw="{DRAW}" xmlns:svg="{SVG}" draw:recreate-on-edit="false" svg:width="{width}" svg:height="{height}" svg:viewBox="0 0 21600 21600" draw:points="{points}"/>"#
    )
}

pub(super) fn update(
    frame: Node<'_, '_>,
    drawing: &Drawing,
    layout: &PictureLayout,
    edits: &mut Edits,
) -> Result<()> {
    let value = xml(drawing, layout);
    if let Some(node) = polygon(frame)? {
        edits.replace(node.range(), value);
    } else if !value.is_empty() {
        let at = frame
            .children()
            .find(|n| n.has_tag_name((DRAW, "image")))
            .ok_or(Error::Unrepresentable)?
            .range()
            .end;
        edits.replace(at..at, value);
    }
    Ok(())
}
