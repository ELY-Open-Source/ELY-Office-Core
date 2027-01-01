//! `w:framePr` of a paragraph.

use eoc_model::{
    AnchorAlign, DropCap, FrameHeight, FrameWrap, HorizontalOrigin, TextFrame, VerticalOrigin,
};
use roxmltree::Node;

use crate::word::sections::{measure, on};
use crate::{Error, Result};

pub(super) const KEYS: &[&str] = &[
    "dropCap",
    "lines",
    "w",
    "h",
    "hRule",
    "hSpace",
    "vSpace",
    "wrap",
    "hAnchor",
    "vAnchor",
    "x",
    "xAlign",
    "y",
    "yAlign",
    "anchorLock",
];

const CAPS: &[(&str, DropCap)] = &[
    ("none", DropCap::None),
    ("drop", DropCap::Text),
    ("margin", DropCap::Margin),
];
const WRAPS: &[(&str, FrameWrap)] = &[
    ("auto", FrameWrap::Automatic),
    ("around", FrameWrap::Around),
    ("tight", FrameWrap::Tight),
    ("through", FrameWrap::Through),
    ("notBeside", FrameWrap::NotBeside),
    ("none", FrameWrap::None),
];
const COLUMNS: &[(&str, HorizontalOrigin)] = &[
    ("page", HorizontalOrigin::Page),
    ("margin", HorizontalOrigin::Margin),
    ("text", HorizontalOrigin::Column),
];
const ROWS: &[(&str, VerticalOrigin)] = &[
    ("page", VerticalOrigin::Page),
    ("margin", VerticalOrigin::Margin),
    ("text", VerticalOrigin::Paragraph),
];
const ACROSS: &[(&str, AnchorAlign)] = &[
    ("left", AnchorAlign::Start),
    ("center", AnchorAlign::Center),
    ("right", AnchorAlign::End),
    ("inside", AnchorAlign::Inside),
    ("outside", AnchorAlign::Outside),
];
const DOWN: &[(&str, AnchorAlign)] = &[
    ("top", AnchorAlign::Start),
    ("center", AnchorAlign::Center),
    ("bottom", AnchorAlign::End),
    ("inside", AnchorAlign::Inside),
    ("outside", AnchorAlign::Outside),
];

fn choice<T: Copy>(table: &[(&str, T)], value: Option<&str>) -> Result<Option<T>> {
    let Some(value) = value else {
        return Ok(None);
    };
    let found = table.iter().find(|(key, _)| *key == value);
    found
        .map(|(_, value)| Some(*value))
        .ok_or(Error::InvalidPackage)
}

fn key<T: Copy + PartialEq>(table: &[(&'static str, T)], value: T) -> Option<&'static str> {
    table.iter().find(|(_, v)| *v == value).map(|(key, _)| *key)
}

pub(super) fn read(node: Node<'_, '_>, w: &str) -> Result<TextFrame> {
    let attr = |key| node.attribute((w, key));
    let height = attr("h").map(|h| measure(Some(h), 0u32)).transpose()?;
    Ok(TextFrame {
        drop_cap: choice(CAPS, attr("dropCap"))?.unwrap_or_default(),
        lines: match attr("lines") {
            Some(value) => value
                .trim_ascii()
                .parse()
                .map_err(|_| Error::InvalidPackage)?,
            None => 1,
        },
        width: attr("w").map(|w| measure(Some(w), 0u32)).transpose()?,
        height: match (attr("hRule"), height) {
            (_, None | Some(0)) => FrameHeight::Content,
            (Some("exact"), Some(h)) => FrameHeight::Exact(h),
            (None | Some("auto" | "atLeast"), Some(h)) => FrameHeight::AtLeast(h),
            _ => return Err(Error::InvalidPackage),
        },
        horizontal_space: measure(attr("hSpace"), 0)?,
        vertical_space: measure(attr("vSpace"), 0)?,
        wrap: choice(WRAPS, attr("wrap"))?.unwrap_or_default(),
        horizontal: choice(COLUMNS, attr("hAnchor"))?.unwrap_or(HorizontalOrigin::Column),
        vertical: choice(ROWS, attr("vAnchor"))?.unwrap_or(VerticalOrigin::Margin),
        x: measure(attr("x"), 0)?,
        y: measure(attr("y"), 0)?,
        align_x: choice(ACROSS, attr("xAlign"))?,
        // `inline` states no edge.
        align_y: choice(DOWN, attr("yAlign").filter(|v| *v != "inline"))?,
        locked: on(attr("anchorLock"), false)?,
    })
}

/// Every attribute with its value, where `None` stands for the default.
pub(super) fn values(frame: &TextFrame) -> Vec<(&'static str, Option<String>)> {
    let number = |n: i64| (n != 0).then(|| n.to_string());
    let word = |value: Option<&'static str>| value.map(str::to_owned);
    let (height, rule) = match frame.height {
        FrameHeight::Content => (None, None),
        FrameHeight::AtLeast(h) => (Some(h.to_string()), Some("atLeast")),
        FrameHeight::Exact(h) => (Some(h.to_string()), Some("exact")),
    };
    vec![
        (
            "dropCap",
            word(key(CAPS, frame.drop_cap).filter(|_| frame.drop_cap != DropCap::None)),
        ),
        ("lines", (frame.lines > 1).then(|| frame.lines.to_string())),
        ("w", frame.width.map(|w| w.to_string())),
        ("h", height),
        ("hRule", word(rule)),
        ("hSpace", number(frame.horizontal_space.into())),
        ("vSpace", number(frame.vertical_space.into())),
        // One attribute has to stay, or the frame would vanish.
        ("wrap", word(key(WRAPS, frame.wrap))),
        ("hAnchor", word(key(COLUMNS, frame.horizontal))),
        ("vAnchor", word(key(ROWS, frame.vertical))),
        ("x", number(frame.x.into())),
        ("xAlign", word(frame.align_x.and_then(|v| key(ACROSS, v)))),
        ("y", number(frame.y.into())),
        ("yAlign", word(frame.align_y.and_then(|v| key(DOWN, v)))),
        ("anchorLock", frame.locked.then(|| "1".into())),
    ]
}
