//! Boxes with text: the shapes of DrawingML (MS-ODRAWXML §2.8) and of VML (ECMA-376-4 §§14.1 and 14.2).
mod vml;

use std::ops::Range;

use eoc_model::{BoxVertical, BoxWriting, Drawing, DrawingStyle, PictureLayout, Shape, StoryBox};
use roxmltree::Node;

use super::picture::{self, child, number, one};
use crate::{Conformance, Error, Result, xml};

pub(crate) const WPS: &str = "http://schemas.microsoft.com/office/word/2010/wordprocessingShape";

/// A box at its place in the text of a paragraph.
pub(super) struct TextBox<'a, 'i> {
    pub node: Node<'a, 'i>,
    /// The element with its blocks. Only the first box of a chain has one.
    pub content: Option<Node<'a, 'i>>,
    pub drawing: Drawing,
    pub layout: PictureLayout,
    pub layer: Option<u32>,
    pub style: Option<DrawingStyle>,
}

fn writing(value: Option<&str>) -> Result<BoxWriting> {
    Ok(match value {
        None | Some("horz") => BoxWriting::Horizontal,
        Some("vert") => BoxWriting::Vertical,
        Some("vert270") => BoxWriting::Vertical270,
        Some("eaVert") => BoxWriting::EastAsianVertical,
        Some("mongolianVert") => BoxWriting::MongolianVertical,
        Some("wordArtVert") => BoxWriting::WordArtVertical,
        Some("wordArtVertRtl") => BoxWriting::WordArtVerticalRtl,
        _ => return Err(Error::Unsupported),
    })
}

/// ECMA-376-1 §21.1.2.1.1. Word leaves a tenth of an inch at the sides and half of that above and below.
const INSETS: [u32; 4] = [45_720, 91_440, 45_720, 91_440];

fn body(node: Option<Node<'_, '_>>, a: &str) -> Result<StoryBox> {
    let mut frame = StoryBox::new(INSETS);
    let Some(node) = node else { return Ok(frame) };
    for (inset, key) in (frame.insets.iter_mut()).zip(["tIns", "rIns", "bIns", "lIns"]) {
        if node.has_attribute(key) {
            *inset = number(node, key)?;
        }
    }
    frame.vertical = match node.attribute("anchor") {
        None | Some("t") => BoxVertical::Top,
        Some("ctr") => BoxVertical::Center,
        Some("b") => BoxVertical::Bottom,
        Some("just") => BoxVertical::Justified,
        Some("dist") => BoxVertical::Distributed,
        _ => return Err(Error::Unsupported),
    };
    frame.writing = writing(node.attribute("vert"))?;
    frame.unbroken = node.attribute("wrap") == Some("none");
    frame.grows = one(node, a, "spAutoFit")?.is_some();
    Ok(frame)
}

fn drawing<'a, 'i>(node: Node<'a, 'i>, class: Conformance) -> Result<Option<TextBox<'a, 'i>>> {
    let (w, wp, a) = (class.word(), class.word_drawing(), class.drawing());
    let container = match (one(node, wp, "inline")?, one(node, wp, "anchor")?) {
        (Some(n), None) | (None, Some(n)) => n,
        _ => return Ok(None),
    };
    let data = child(child(container, a, "graphic")?, a, "graphicData")?;
    let Some(shape) = one(data, WPS, "wsp")? else {
        return Ok(None);
    };
    let (text, linked) = (one(shape, WPS, "txbx")?, one(shape, WPS, "linkedTxbx")?);
    let mut frame = body(one(shape, WPS, "bodyPr")?, a)?;
    let content = match (text, linked) {
        (Some(text), None) => {
            if text.has_attribute("id") {
                frame.chain = Some((number(text, "id")?, 0));
            }
            Some(child(text, w, "txbxContent")?)
        }
        (None, Some(link)) => {
            frame.chain = Some((number(link, "id")?, number(link, "seq")?));
            None
        }
        _ => return Ok(None),
    };
    let (layout, place) = picture::place(container, child(container, wp, "extent")?, wp)?;
    let layer = match layout.wrap {
        eoc_model::WrapMode::Inline => None,
        _ => Some(number(container, "relativeHeight")?),
    };
    Ok(Some(TextBox {
        node,
        content,
        drawing: Drawing {
            left_emu: place.x,
            top_emu: place.y,
            width_emu: place.width,
            height_emu: place.height,
            shape: Shape::StoryBox(frame),
        },
        layout,
        layer,
        style: picture::turned(shape, WPS, class)?,
    }))
}

/// Whether this element holds the blocks of a box.
pub(super) fn content(node: Node<'_, '_>, w: &str) -> bool {
    node.has_tag_name((w, "txbxContent"))
}

/// Whether the node belongs to the text of a box that stands in this paragraph.
pub(super) fn inside(node: Node<'_, '_>, p: Node<'_, '_>) -> bool {
    let mut holders = node.ancestors().skip(1).take_while(|n| *n != p);
    holders.any(|n| n.tag_name().name() == "txbxContent")
}

/// The boxes of a paragraph that can be read. Others stay in the source and are named there.
pub(super) fn collect<'a, 'i>(
    p: Node<'a, 'i>,
    class: Conformance,
    fields: &[Range<usize>],
) -> Result<Vec<TextBox<'a, 'i>>> {
    let w = class.word();
    let mut found = Vec::new();
    for node in p.descendants().filter(|n| {
        (n.has_tag_name((w, "drawing")) || n.has_tag_name((w, "pict")))
            && xml::selected(*n)
            && !inside(*n, p)
    }) {
        let index = fields.partition_point(|span| span.end <= node.range().start);
        let in_field = (fields.get(index)).is_some_and(|span| span.start < node.range().start);
        let mut holders = node.ancestors().skip(1).take_while(|n| *n != p);
        let known = |n: Node<'_, '_>| {
            super::wrapper(n)
                || n.tag_name().namespace() == Some(w)
                    && matches!(
                        n.tag_name().name(),
                        "r" | "hyperlink" | "sdt" | "sdtContent" | "smartTag" | "customXml"
                    )
        };
        if in_field || !holders.all(known) {
            continue;
        }
        let read = if node.has_tag_name((w, "drawing")) {
            drawing(node, class)
        } else {
            vml::read(node, class)
        };
        match read {
            Ok(text_box) => found.extend(text_box),
            Err(Error::Unsupported) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(found)
}
