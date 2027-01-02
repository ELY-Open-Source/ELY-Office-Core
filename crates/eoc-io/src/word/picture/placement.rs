use eoc_model::{AnchorAlign, HorizontalOrigin, ModelError, VerticalOrigin, WrapSide};

use super::*;

mod edit;
mod emit;

pub(super) use edit::update;
pub(super) use emit::opening;

// ECMA-376-1 §§20.1.10.19, 20.1.10.42 and 20.4.3.
pub(super) const MAX_EMU: u64 = 27_273_042_316_900;
const COORDINATE: std::ops::RangeInclusive<i64> = -27_273_042_329_600..=27_273_042_316_900;
const DISTANCES: [&str; 4] = ["distT", "distR", "distB", "distL"];
const RECTANGLE: [(i32, i32); 4] = [(0, 0), (21600, 0), (21600, 21600), (0, 21600)];

fn flag(n: Node<'_, '_>, key: &str) -> Result<bool> {
    match n.attribute(key).map(str::trim) {
        Some("1" | "true") => Ok(true),
        Some("0" | "false") => Ok(false),
        None if matches!(key, "hidden" | "simplePos" | "edited") => Ok(false),
        _ => Err(Error::Unsupported),
    }
}

fn coordinate(n: Node<'_, '_>, key: &str) -> Result<i64> {
    let value = n.attribute(key).ok_or(Error::Unsupported)?.trim();
    let emu = if let Ok(n) = value.parse::<i64>() {
        n
    } else {
        let (amount, unit) = value
            .split_at_checked(value.len().saturating_sub(2))
            .ok_or(Error::Unsupported)?;
        let scale = match unit {
            "pt" => eoc_model::EMU_PER_PT,
            "pi" | "pc" => 12 * eoc_model::EMU_PER_PT,
            "in" => 72 * eoc_model::EMU_PER_PT,
            "mm" => 36_000,
            "cm" => 360_000,
            _ => return Err(Error::Unsupported),
        };
        let digits = amount.strip_prefix('-').unwrap_or(amount);
        let (integer, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let fraction = fraction.trim_end_matches('0');
        if integer.is_empty()
            || fraction.len() > 12
            || !integer
                .bytes()
                .chain(fraction.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(Error::Unsupported);
        }
        let whole = integer.parse::<i64>().map_err(|_| Error::Unsupported)?;
        let unit = 10_i64.pow(fraction.len() as u32);
        let part = fraction.parse::<i64>().unwrap_or(0) * scale;
        if part % unit != 0 {
            return Err(Error::Unsupported);
        }
        let magnitude = whole
            .checked_mul(scale)
            .and_then(|n| n.checked_add(part / unit))
            .ok_or(Error::Unsupported)?;
        if amount.starts_with('-') {
            -magnitude
        } else {
            magnitude
        }
    };
    COORDINATE
        .contains(&emu)
        .then_some(emu)
        .ok_or(Error::Unsupported)
}

fn distances(n: Node<'_, '_>, layout: &mut PictureLayout) -> Result<()> {
    for (i, key) in DISTANCES.into_iter().enumerate() {
        if n.has_attribute(key) {
            layout.distances[i] = number(n, key)?;
        }
    }
    Ok(())
}

fn positioning<'a, 'i>(axis: Node<'a, 'i>, wp: &str) -> Result<Node<'a, 'i>> {
    let mut elements = axis.children().filter(Node::is_element);
    let value = elements.next().ok_or(Error::Unsupported)?;
    if elements.next().is_some()
        || (!value.has_tag_name((wp, "align")) && !value.has_tag_name((wp, "posOffset")))
        || value.children().any(|n| !n.is_text())
    {
        return Err(Error::Unsupported);
    }
    Ok(value)
}

fn axis(position: Node<'_, '_>, wp: &str, horizontal: bool) -> Result<(Option<AnchorAlign>, i64)> {
    let value = positioning(position, wp)?;
    let text = value.text().ok_or(Error::Unsupported)?.trim();
    if value.has_tag_name((wp, "posOffset")) {
        let offset = text.parse::<i32>().map_err(|_| Error::Unsupported)?;
        return Ok((None, i64::from(offset)));
    }
    let align = match (horizontal, text) {
        (true, "left") | (false, "top") => AnchorAlign::Start,
        (true, "right") | (false, "bottom") => AnchorAlign::End,
        (_, "center") => AnchorAlign::Center,
        (_, "inside") => AnchorAlign::Inside,
        (_, "outside") => AnchorAlign::Outside,
        _ => return Err(Error::Unsupported),
    };
    Ok((Some(align), 0))
}

fn positions(holder: Node<'_, '_>, wp: &str, layout: &mut PictureLayout) -> Result<(i64, i64)> {
    let point = child(holder, wp, "simplePos")?;
    let h = child(holder, wp, "positionH")?;
    let v = child(holder, wp, "positionV")?;
    if flag(holder, "simplePos")? {
        return Ok((coordinate(point, "x")?, coordinate(point, "y")?));
    }
    layout.horizontal = match h.attribute("relativeFrom").map(str::trim) {
        Some("column") => HorizontalOrigin::Column,
        Some("character") => HorizontalOrigin::Character,
        Some("page") => HorizontalOrigin::Page,
        Some("margin") => HorizontalOrigin::Margin,
        _ => return Err(Error::Unsupported),
    };
    layout.vertical = match v.attribute("relativeFrom").map(str::trim) {
        Some("paragraph") => VerticalOrigin::Paragraph,
        Some("line") => VerticalOrigin::Line,
        Some("page") => VerticalOrigin::Page,
        Some("margin") => VerticalOrigin::Margin,
        _ => return Err(Error::Unsupported),
    };
    let (align_x, x) = axis(h, wp, true)?;
    let (align_y, y) = axis(v, wp, false)?;
    layout.align_x = align_x;
    layout.align_y = align_y;
    Ok((x, y))
}

fn wrapping<'a, 'i>(holder: Node<'a, 'i>, wp: &str) -> Result<Node<'a, 'i>> {
    let mut wraps = holder.children().filter(|n| {
        n.tag_name().namespace() == Some(wp) && n.tag_name().name().starts_with("wrap")
    });
    let wrap = wraps.next().ok_or(Error::Unsupported)?;
    if wraps.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(wrap)
}

// §20.4.2.16 closes the path implicitly and leaves explicitly repeated final points intact.
fn contour(wrap: Node<'_, '_>, wp: &str, layout: &mut PictureLayout) -> Result<()> {
    let path = child(wrap, wp, "wrapPolygon")?;
    let edited = flag(path, "edited")?;
    for point in path.children().filter(Node::is_element) {
        let tag = if layout.contour.is_empty() {
            "start"
        } else {
            "lineTo"
        };
        if !point.has_tag_name((wp, tag)) {
            return Err(Error::Unsupported);
        }
        if layout.contour.len() == 65_536 {
            return Err(Error::Limit);
        }
        layout
            .contour
            .push((number(point, "x")?, number(point, "y")?));
    }
    if layout.contour.is_empty() {
        return Err(Error::Unsupported);
    }
    layout.validate_contour().map_err(|err| match err {
        ModelError::ResourceLimit => Error::Limit,
        _ => Error::Unsupported,
    })?;
    if !edited && path.has_attribute("edited") && layout.contour == RECTANGLE {
        layout.contour = Vec::new();
    }
    Ok(())
}

fn wrap_options(
    wrap: Node<'_, '_>,
    wp: &str,
    behind: bool,
    layout: &mut PictureLayout,
) -> Result<()> {
    layout.wrap = match wrap.tag_name().name() {
        "wrapNone" if behind => WrapMode::Behind,
        "wrapNone" => WrapMode::InFront,
        "wrapSquare" => WrapMode::Square,
        "wrapTight" => WrapMode::Tight,
        "wrapThrough" => WrapMode::Through,
        "wrapTopAndBottom" => WrapMode::TopBottom,
        _ => return Err(Error::Unsupported),
    };
    let polygon = matches!(layout.wrap, WrapMode::Tight | WrapMode::Through);
    layout.behind = behind && layout.wrap != WrapMode::Behind;
    if !polygon && one(wrap, wp, "wrapPolygon")?.is_some() {
        return Err(Error::Unsupported);
    }
    if polygon || layout.wrap == WrapMode::Square {
        layout.side = match wrap.attribute("wrapText").map(str::trim) {
            Some("bothSides") => WrapSide::Both,
            Some("left") => WrapSide::Left,
            Some("right") => WrapSide::Right,
            Some("largest") => WrapSide::Largest,
            _ => return Err(Error::Unsupported),
        };
    }
    if polygon {
        contour(wrap, wp, layout)?;
    }
    distances(wrap, layout)
}

pub(super) fn read(holder: Node<'_, '_>, wp: &str) -> Result<(PictureLayout, (i64, i64))> {
    let mut layout = PictureLayout::default();
    distances(holder, &mut layout)?;
    if holder.has_tag_name((wp, "inline")) {
        if holder.children().any(|n| {
            n.tag_name().namespace() == Some(wp)
                && !matches!(
                    n.tag_name().name(),
                    "extent" | "effectExtent" | "docPr" | "cNvGraphicFramePr"
                )
        }) {
            return Err(Error::Unsupported);
        }
        return Ok((layout, (0, 0)));
    }
    if !holder.has_tag_name((wp, "anchor")) || flag(holder, "hidden")? {
        return Err(Error::Unsupported);
    }
    number::<u32>(holder, "relativeHeight")?;
    layout.locked = flag(holder, "locked")?;
    layout.allow_overlap = flag(holder, "allowOverlap")?;
    layout.layout_in_cell = flag(holder, "layoutInCell")?;
    let offsets = positions(holder, wp, &mut layout)?;
    wrap_options(
        wrapping(holder, wp)?,
        wp,
        flag(holder, "behindDoc")?,
        &mut layout,
    )?;
    Ok((layout, offsets))
}
