//! Boxes of files from before DrawingML. Their place stands in a style attribute like that of HTML.
use eoc_model::{
    AnchorAlign, BoxVertical, BoxWriting, Drawing, DrawingStyle, EMU_PER_PT, HorizontalOrigin,
    PictureLayout, Shape, StoryBox, VerticalOrigin, WrapMode, WrapSide,
};
use roxmltree::Node;

use super::{INSETS, TextBox};
use crate::word::picture::{child, one};
use crate::{Conformance, Error, Result, xml};

const V: &str = "urn:schemas-microsoft-com:vml";
const W10: &str = "urn:schemas-microsoft-com:office:word";

struct Style<'a>(Vec<(&'a str, &'a str)>);

impl<'a> Style<'a> {
    fn new(text: Option<&'a str>) -> Self {
        let items = text.unwrap_or_default().split(';');
        Self(
            items
                .filter_map(|item| item.split_once(':'))
                .map(|(key, value)| (key.trim(), value.trim()))
                .collect(),
        )
    }

    fn get(&self, key: &str) -> Option<&'a str> {
        let mut found = self.0.iter().rev();
        found
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
    }

    fn length(&self, key: &str) -> Result<Option<i64>> {
        self.get(key).map(length).transpose()
    }
}

/// A length in EMU. VML counts numbers without a unit in pixels.
fn length(value: &str) -> Result<i64> {
    let value = value.trim();
    let split = value.find(|c: char| c.is_ascii_alphabetic());
    let (amount, unit) = value.split_at(split.unwrap_or(value.len()));
    let points = match unit {
        "pt" => 1.,
        "in" => 72.,
        "cm" => 72. / 2.54,
        "mm" => 72. / 25.4,
        "pc" | "pi" => 12.,
        "px" | "" => 0.75,
        _ => return Err(Error::Unsupported),
    };
    let amount = amount
        .trim()
        .parse::<f64>()
        .map_err(|_| Error::Unsupported)?;
    let emu = amount * points * EMU_PER_PT as f64;
    (-1e13..1e13)
        .contains(&emu)
        .then_some(emu.round() as i64)
        .ok_or(Error::Unsupported)
}

fn align(value: Option<&str>) -> Result<Option<AnchorAlign>> {
    Ok(match value {
        None | Some("absolute") => None,
        Some("left" | "top") => Some(AnchorAlign::Start),
        Some("center") => Some(AnchorAlign::Center),
        Some("right" | "bottom") => Some(AnchorAlign::End),
        Some("inside") => Some(AnchorAlign::Inside),
        Some("outside") => Some(AnchorAlign::Outside),
        _ => return Err(Error::Unsupported),
    })
}

fn contour(shape: Node<'_, '_>) -> Result<Vec<(i32, i32)>> {
    let Some(text) = shape.attribute("wrapcoords") else {
        return Ok(Vec::new());
    };
    let values: std::result::Result<Vec<i32>, _> = text
        .split([' ', ','])
        .filter(|s| !s.is_empty())
        .map(str::parse)
        .collect();
    let values = values.map_err(|_| Error::Unsupported)?;
    if values.len() % 2 != 0 || values.len() > 65_536 {
        return Err(Error::Unsupported);
    }
    Ok(values.chunks(2).map(|pair| (pair[0], pair[1])).collect())
}

fn layout(shape: Node<'_, '_>, style: &Style<'_>) -> Result<(PictureLayout, [i64; 2])> {
    let mut layout = PictureLayout::default();
    if style.get("position") != Some("absolute") {
        return Ok((layout, [0; 2]));
    }
    layout.horizontal = match style.get("mso-position-horizontal-relative") {
        None | Some("text") => HorizontalOrigin::Column,
        Some("margin") => HorizontalOrigin::Margin,
        Some("page") => HorizontalOrigin::Page,
        Some("char") => HorizontalOrigin::Character,
        _ => return Err(Error::Unsupported),
    };
    layout.vertical = match style.get("mso-position-vertical-relative") {
        None | Some("text") => VerticalOrigin::Paragraph,
        Some("margin") => VerticalOrigin::Margin,
        Some("page") => VerticalOrigin::Page,
        Some("line") => VerticalOrigin::Line,
        _ => return Err(Error::Unsupported),
    };
    layout.align_x = align(style.get("mso-position-horizontal"))?;
    layout.align_y = align(style.get("mso-position-vertical"))?;
    let mut place = [0; 2];
    for (index, (margin, plain, aligned)) in [
        ("margin-left", "left", layout.align_x.is_some()),
        ("margin-top", "top", layout.align_y.is_some()),
    ]
    .into_iter()
    .enumerate()
    {
        if !aligned {
            let sides = [style.length(margin)?, style.length(plain)?];
            place[index] = sides.into_iter().flatten().sum();
        }
    }
    let sides = ["top", "right", "bottom", "left"];
    for (index, side) in sides.into_iter().enumerate() {
        let default = if index % 2 == 0 { 0 } else { 9 * EMU_PER_PT };
        let value = style.length(&format!("mso-wrap-distance-{side}"))?;
        layout.distances[index] =
            u32::try_from(value.unwrap_or(default)).map_err(|_| Error::Unsupported)?;
    }
    let behind = style.get("z-index").is_some_and(|z| z.starts_with('-'));
    let wrap = one(shape, W10, "wrap")?;
    layout.wrap = match wrap.and_then(|n| n.attribute("type")) {
        None | Some("none") if behind => WrapMode::Behind,
        None | Some("none") => WrapMode::InFront,
        Some("square") => WrapMode::Square,
        Some("tight") => WrapMode::Tight,
        Some("through") => WrapMode::Through,
        Some("topAndBottom") => WrapMode::TopBottom,
        _ => return Err(Error::Unsupported),
    };
    layout.behind = behind && layout.wrap != WrapMode::Behind;
    if matches!(
        layout.wrap,
        WrapMode::Square | WrapMode::Tight | WrapMode::Through
    ) {
        layout.side = match wrap.and_then(|n| n.attribute("side")) {
            None | Some("both") => WrapSide::Both,
            Some("left") => WrapSide::Left,
            Some("right") => WrapSide::Right,
            Some("largest") => WrapSide::Largest,
            _ => return Err(Error::Unsupported),
        };
    }
    if matches!(layout.wrap, WrapMode::Tight | WrapMode::Through) {
        layout.contour = contour(shape)?;
    }
    Ok((layout, place))
}

fn frame(text: Node<'_, '_>, outer: &Style<'_>) -> Result<StoryBox> {
    let inner = Style::new(text.attribute("style"));
    // A chain is given by the names of its boxes here, which are not followed.
    if inner.get("mso-next-textbox").is_some() {
        return Err(Error::Unsupported);
    }
    let mut frame = StoryBox::new(INSETS);
    let parts = text.attribute("inset").unwrap_or_default().split(',');
    for (part, index) in parts.zip([3, 0, 1, 2]) {
        if !part.trim().is_empty() {
            frame.insets[index] = u32::try_from(length(part)?).map_err(|_| Error::Unsupported)?;
        }
    }
    frame.vertical = match outer.get("v-text-anchor") {
        None | Some("top" | "top-baseline") => BoxVertical::Top,
        Some("middle") => BoxVertical::Center,
        Some("bottom" | "bottom-baseline") => BoxVertical::Bottom,
        _ => return Err(Error::Unsupported),
    };
    frame.writing = match (inner.get("layout-flow"), inner.get("mso-layout-flow-alt")) {
        (None | Some("horizontal"), _) => BoxWriting::Horizontal,
        (Some("vertical"), Some("bottom-to-top")) => BoxWriting::Vertical270,
        (Some("vertical"), _) => BoxWriting::Vertical,
        (Some("vertical-ideographic"), _) => BoxWriting::EastAsianVertical,
        _ => return Err(Error::Unsupported),
    };
    frame.grows = inner.get("mso-fit-shape-to-text") == Some("t");
    frame.unbroken = outer.get("mso-wrap-style") == Some("none");
    Ok(frame)
}

fn turned(style: &Style<'_>) -> Result<Option<DrawingStyle>> {
    let angle = match style.get("rotation") {
        None => 0.,
        // The suffix fd counts in parts of 65536 of a degree.
        Some(value) => match value.strip_suffix("fd") {
            Some(parts) => parts.parse::<f64>().map_err(|_| Error::Unsupported)? / 65_536.,
            None => value.parse::<f64>().map_err(|_| Error::Unsupported)?,
        },
    };
    let flip = style.get("flip").unwrap_or_default();
    let turned = DrawingStyle {
        angle: (angle % 360. * 60_000.).round() as i32,
        flip_x: flip.contains('x'),
        flip_y: flip.contains('y'),
        ..DrawingStyle::default()
    };
    Ok((turned != DrawingStyle::default()).then_some(turned))
}

pub(super) fn read<'a, 'i>(
    node: Node<'a, 'i>,
    class: Conformance,
) -> Result<Option<TextBox<'a, 'i>>> {
    let mut shapes = xml::children(node).filter(|n| {
        n.tag_name().namespace() == Some(V)
            && matches!(n.tag_name().name(), "shape" | "rect" | "roundrect" | "oval")
    });
    let Some(shape) = shapes.next().filter(|_| shapes.next().is_none()) else {
        return Ok(None);
    };
    let Some(text) = one(shape, V, "textbox")? else {
        return Ok(None);
    };
    let style = Style::new(shape.attribute("style"));
    let (layout, [x, y]) = layout(shape, &style)?;
    let side = |key| -> Result<u64> {
        let value = style.length(key)?.filter(|n| *n > 0);
        value.map(i64::cast_unsigned).ok_or(Error::Unsupported)
    };
    let layer = match layout.wrap {
        WrapMode::Inline => None,
        _ => {
            let index = style.get("z-index").unwrap_or("0");
            let index = index.parse::<i64>().map_err(|_| Error::Unsupported)?;
            Some(u32::try_from(index.unsigned_abs()).map_err(|_| Error::Unsupported)?)
        }
    };
    Ok(Some(TextBox {
        node,
        content: Some(child(text, class.word(), "txbxContent")?),
        drawing: Drawing {
            left_emu: x,
            top_emu: y,
            width_emu: side("width")?,
            height_emu: side("height")?,
            shape: Shape::StoryBox(frame(text, &style)?),
        },
        layout,
        layer,
        style: turned(&style)?,
    }))
}
