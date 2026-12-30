use std::fmt::Write;

use super::*;

pub(super) fn boolean(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

pub(super) struct Axis {
    pub(super) name: &'static str,
    pub(super) origin: &'static str,
    pub(super) kind: &'static str,
    pub(super) value: String,
}

impl Axis {
    fn new(
        name: &'static str,
        origin: &'static str,
        alignment: Option<AnchorAlign>,
        offset: i64,
    ) -> Self {
        let horizontal = name == "positionH";
        let value = match alignment {
            Some(AnchorAlign::Start) if horizontal => "left".into(),
            Some(AnchorAlign::End) if horizontal => "right".into(),
            Some(AnchorAlign::Start) => "top".into(),
            Some(AnchorAlign::End) => "bottom".into(),
            Some(AnchorAlign::Center) => "center".into(),
            Some(AnchorAlign::Inside) => "inside".into(),
            Some(AnchorAlign::Outside) => "outside".into(),
            None => offset.to_string(),
        };
        Self {
            name,
            origin,
            kind: if alignment.is_some() {
                "align"
            } else {
                "posOffset"
            },
            value,
        }
    }
}

pub(super) struct Position {
    pub(super) simple: bool,
    pub(super) coordinates: (i64, i64),
    pub(super) axes: [Axis; 2],
}

impl Position {
    pub(super) fn new(layout: &PictureLayout, d: &Drawing, prefer_simple: bool) -> Result<Self> {
        let x = d.left_emu;
        let y = d.top_emu;
        let wide = i32::try_from(x).is_err() || i32::try_from(y).is_err();
        let page = layout.horizontal == HorizontalOrigin::Page
            && layout.vertical == VerticalOrigin::Page
            && layout.align_x.is_none()
            && layout.align_y.is_none();
        if wide && (!page || !COORDINATE.contains(&x) || !COORDINATE.contains(&y)) {
            return Err(Error::Unrepresentable);
        }
        let simple = wide || (page && prefer_simple);
        let h = match layout.horizontal {
            HorizontalOrigin::Page => "page",
            HorizontalOrigin::Margin => "margin",
            HorizontalOrigin::Column => "column",
            HorizontalOrigin::Character => "character",
        };
        let v = match layout.vertical {
            VerticalOrigin::Page => "page",
            VerticalOrigin::Margin => "margin",
            VerticalOrigin::Paragraph => "paragraph",
            VerticalOrigin::Line => "line",
        };
        Ok(Self {
            simple,
            coordinates: if simple { (x, y) } else { (0, 0) },
            axes: [
                Axis::new("positionH", h, layout.align_x, if simple { 0 } else { x }),
                Axis::new("positionV", v, layout.align_y, if simple { 0 } else { y }),
            ],
        })
    }

    pub(super) fn xml(&self, p: &str) -> String {
        let (x, y) = self.coordinates;
        let mut xml = format!(r#"<{p}simplePos x="{x}" y="{y}"/>"#);
        for Axis {
            name,
            origin,
            kind,
            value,
        } in &self.axes
        {
            let _ = write!(
                xml,
                r#"<{p}{name} relativeFrom="{origin}"><{p}{kind}>{value}</{p}{kind}></{p}{name}>"#
            );
        }
        xml
    }
}

pub(super) fn flags(layout: &PictureLayout, simple: bool) -> [(&'static str, &'static str); 5] {
    [
        ("simplePos", boolean(simple)),
        ("behindDoc", boolean(layout.wrap == WrapMode::Behind)),
        ("locked", boolean(layout.locked)),
        ("layoutInCell", boolean(layout.layout_in_cell)),
        ("allowOverlap", boolean(layout.allow_overlap)),
    ]
}

pub(super) fn tag(wrap: WrapMode) -> Result<&'static str> {
    match wrap {
        WrapMode::Inline => Err(Error::Unrepresentable),
        WrapMode::Square => Ok("wrapSquare"),
        WrapMode::Tight => Ok("wrapTight"),
        WrapMode::Through => Ok("wrapThrough"),
        WrapMode::TopBottom => Ok("wrapTopAndBottom"),
        WrapMode::Behind | WrapMode::InFront => Ok("wrapNone"),
    }
}

pub(super) fn side(layout: &PictureLayout) -> Option<&'static str> {
    if !matches!(
        layout.wrap,
        WrapMode::Square | WrapMode::Tight | WrapMode::Through
    ) {
        return None;
    }
    Some(match layout.side {
        WrapSide::Both => "bothSides",
        WrapSide::Left => "left",
        WrapSide::Right => "right",
        WrapSide::Largest => "largest",
    })
}

pub(super) fn points(layout: &PictureLayout) -> &[(i32, i32)] {
    if layout.contour.is_empty() {
        &RECTANGLE
    } else {
        &layout.contour
    }
}

pub(super) fn vertices(points: &[(i32, i32)], from: usize, p: &str) -> String {
    let mut xml = String::new();
    for (index, (x, y)) in points.iter().enumerate().skip(from) {
        let tag = if index == 0 { "start" } else { "lineTo" };
        let _ = write!(xml, r#"<{p}{tag} x="{x}" y="{y}"/>"#);
    }
    xml
}

pub(super) fn polygon(layout: &PictureLayout, p: &str) -> String {
    let edited = boolean(!layout.contour.is_empty());
    let vertices = vertices(points(layout), 0, p);
    format!(r#"<{p}wrapPolygon edited="{edited}">{vertices}</{p}wrapPolygon>"#)
}

pub(super) fn wrapping(layout: &PictureLayout, p: &str) -> Result<String> {
    let tag = tag(layout.wrap)?;
    let attr = side(layout)
        .map(|s| format!(r#" wrapText="{s}""#))
        .unwrap_or_default();
    if matches!(layout.wrap, WrapMode::Tight | WrapMode::Through) {
        let path = polygon(layout, p);
        Ok(format!("<{p}{tag}{attr}>{path}</{p}{tag}>"))
    } else {
        Ok(format!("<{p}{tag}{attr}/>"))
    }
}

pub(in crate::word::picture) fn opening(
    layout: &PictureLayout,
    d: &Drawing,
    layer: Option<u32>,
    extent: &str,
) -> Result<(String, &'static str)> {
    let mut attrs = String::new();
    for (key, value) in DISTANCES.into_iter().zip(layout.distances) {
        if value != 0 {
            let _ = write!(attrs, r#" {key}="{value}""#);
        }
    }
    if layout.wrap == WrapMode::Inline {
        return Ok((format!("<wp:inline{attrs}>{extent}"), "inline"));
    }
    let z = layer.ok_or(Error::Unrepresentable)?;
    let position = Position::new(layout, d, false)?;
    for (key, value) in flags(layout, position.simple) {
        let _ = write!(attrs, r#" {key}="{value}""#);
    }
    let coordinates = position.xml("wp:");
    let wrapping = wrapping(layout, "wp:")?;
    Ok((
        format!(r#"<wp:anchor{attrs} relativeHeight="{z}">{coordinates}{extent}{wrapping}"#),
        "anchor",
    ))
}
