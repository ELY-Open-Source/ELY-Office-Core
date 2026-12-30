use super::*;
use crate::xml::Edits;
use media::set_attribute;

fn unset(node: Node<'_, '_>, key: &str, edits: &mut Edits) {
    if let Some(attr) = node.attribute_node(key) {
        edits.replace(attr.range(), String::new());
    }
}

fn lexical_prefix<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    let source = &node.document().input_text()[node.range()];
    let qualified = source[1..]
        .split([' ', '\t', '\r', '\n', '/', '>'])
        .next()
        .ok_or(Error::InvalidXml)?;
    qualified
        .strip_suffix(node.tag_name().name())
        .ok_or(Error::InvalidXml)
}

fn rename(node: Node<'_, '_>, tag: &str, edits: &mut Edits) -> Result<()> {
    let old = node.tag_name().name();
    if old == tag {
        return Ok(());
    }
    let range = node.range();
    let source = &node.document().input_text()[range.clone()];
    let prefix = lexical_prefix(node)?;
    let start = range.start + 1 + prefix.len();
    edits.replace(start..start + old.len(), tag.into());
    if !source.ends_with("/>") {
        let end = range.start + source.rfind("</").ok_or(Error::InvalidXml)? + 2 + prefix.len();
        edits.replace(end..end + old.len(), tag.into());
    }
    Ok(())
}

// Removal is safe only when none of the discarded nodes carries unrelated data.
fn discard(node: Node<'_, '_>, wp: &str, edits: &mut Edits) -> Result<()> {
    for n in node.descendants() {
        if n.is_text()
            && (n.text().is_some_and(|v| v.trim().is_empty())
                || n.parent_element()
                    .is_some_and(|p| matches!(p.tag_name().name(), "align" | "posOffset")))
        {
            continue;
        }
        if n.tag_name().namespace() != Some(wp) {
            return Err(Error::Unrepresentable);
        }
        let allowed: &[&str] = match n.tag_name().name() {
            "simplePos" | "start" | "lineTo" => &["x", "y"],
            "positionH" | "positionV" => &["relativeFrom"],
            "posOffset" | "align" | "wrapNone" => &[],
            "wrapPolygon" => &["edited"],
            "wrapTight" | "wrapThrough" | "wrapSquare" | "wrapTopAndBottom" => {
                &["wrapText", "distT", "distR", "distB", "distL"]
            }
            _ => return Err(Error::Unrepresentable),
        };
        if n.attributes()
            .any(|a| a.namespace().is_some() || !allowed.contains(&a.name()))
        {
            return Err(Error::Unrepresentable);
        }
    }
    edits.replace(node.range(), String::new());
    Ok(())
}

fn update_polygon(
    path: Node<'_, '_>,
    wp: &str,
    layout: &PictureLayout,
    edits: &mut Edits,
) -> Result<()> {
    let points = emit::points(layout);
    set_attribute(
        path,
        "edited",
        emit::boolean(!layout.contour.is_empty()),
        edits,
    )?;
    let mut count = 0usize;
    for vertex in path.children().filter(Node::is_element) {
        if let Some(&(x, y)) = points.get(count) {
            for (key, value) in [("x", x), ("y", y)] {
                if number::<i32>(vertex, key)? != value {
                    set_attribute(vertex, key, &value.to_string(), edits)?;
                }
            }
        } else {
            discard(vertex, wp, edits)?;
        }
        count += 1;
    }
    if count < points.len() {
        let prefix = crate::word::prefix(path, wp)?;
        edits.append(path, emit::vertices(points, count, &prefix))?;
    }
    Ok(())
}

fn update_wrap(
    node: Node<'_, '_>,
    wp: &str,
    old: &PictureLayout,
    new: &PictureLayout,
    edits: &mut Edits,
) -> Result<()> {
    let tag = emit::tag(new.wrap)?;
    if !matches!(new.wrap, WrapMode::Square | WrapMode::TopBottom)
        && one(node, wp, "effectExtent")?.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    rename(node, tag, edits)?;
    if emit::side(old) != emit::side(new) {
        if let Some(side) = emit::side(new) {
            set_attribute(node, "wrapText", side, edits)?;
        } else {
            unset(node, "wrapText", edits);
        }
    }
    let polygon = matches!(new.wrap, WrapMode::Tight | WrapMode::Through);
    match (one(node, wp, "wrapPolygon")?, polygon) {
        (Some(path), true) if old.contour != new.contour => update_polygon(path, wp, new, edits)?,
        (Some(path), false) => discard(path, wp, edits)?,
        (None, true) => {
            let prefix = lexical_prefix(node)?;
            let path = emit::polygon(new, prefix);
            let range = node.range();
            if node.document().input_text()[range.clone()].ends_with("/>") {
                edits.replace(range.end - 2..range.end, format!(">{path}</{prefix}{tag}>"));
            } else {
                edits.append(node, path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn supports_distance(mode: WrapMode, edge: usize) -> bool {
    match mode {
        WrapMode::Square => true,
        WrapMode::TopBottom => matches!(edge, 0 | 2),
        WrapMode::Tight | WrapMode::Through => matches!(edge, 1 | 3),
        _ => false,
    }
}

// §20.4.2.3: the wrapping child overrides each corresponding anchor distance independently.
fn update_distances(
    holder: Node<'_, '_>,
    wrap: Option<Node<'_, '_>>,
    old: &PictureLayout,
    new: &PictureLayout,
    edits: &mut Edits,
) -> Result<()> {
    for (i, key) in DISTANCES.into_iter().enumerate() {
        let changed = old.distances[i] != new.distances[i];
        if let Some(node) = wrap.filter(|n| n.has_attribute(key)) {
            if supports_distance(new.wrap, i) {
                if changed {
                    set_attribute(node, key, &new.distances[i].to_string(), edits)?;
                }
                continue;
            }
            if new.wrap != WrapMode::Inline {
                unset(node, key, edits);
            }
        } else if !changed {
            continue;
        }
        set_attribute(holder, key, &new.distances[i].to_string(), edits)?;
    }
    Ok(())
}

fn update_axis(holder: Node<'_, '_>, wp: &str, axis: &emit::Axis, edits: &mut Edits) -> Result<()> {
    let pos = child(holder, wp, axis.name)?;
    if pos.attribute("relativeFrom") != Some(axis.origin) {
        set_attribute(pos, "relativeFrom", axis.origin, edits)?;
    }
    let value = positioning(pos, wp).map_err(|_| Error::Unrepresentable)?;
    rename(value, axis.kind, edits)?;
    if value.text().map(str::trim) != Some(axis.value.as_str()) {
        edits.set_inner(value, axis.value.clone())?;
    }
    Ok(())
}

fn update_position(
    holder: Node<'_, '_>,
    wp: &str,
    position: &emit::Position,
    edits: &mut Edits,
) -> Result<()> {
    if position.simple {
        let point = child(holder, wp, "simplePos")?;
        let (x, y) = position.coordinates;
        for (key, value) in [("x", x), ("y", y)] {
            if coordinate(point, key).ok() != Some(value) {
                set_attribute(point, key, &value.to_string(), edits)?;
            }
        }
    } else {
        for axis in &position.axes {
            update_axis(holder, wp, axis, edits)?;
        }
    }
    Ok(())
}

fn make_inline(holder: Node<'_, '_>, wp: &str, edits: &mut Edits) -> Result<()> {
    rename(holder, "inline", edits)?;
    for (key, _) in emit::flags(&PictureLayout::default(), false) {
        unset(holder, key, edits);
    }
    unset(holder, "relativeHeight", edits);
    unset(holder, "hidden", edits);
    for tag in ["simplePos", "positionH", "positionV"] {
        discard(child(holder, wp, tag)?, wp, edits)?;
    }
    discard(wrapping(holder, wp)?, wp, edits)
}

pub(in crate::word::picture) fn update(
    frame: &Frame<'_, '_>,
    old: &PictureLayout,
    new: &PictureLayout,
    drawing: &Drawing,
    layer: Option<u32>,
    edits: &mut Edits,
) -> Result<()> {
    let holder = frame.container;
    let wp = holder.tag_name().namespace().ok_or(Error::InvalidPackage)?;
    let moved = frame.placement.x != drawing.left_emu
        || frame.placement.y != drawing.top_emu
        || (old.horizontal, old.vertical, old.align_x, old.align_y)
            != (new.horizontal, new.vertical, new.align_x, new.align_y);
    if old == new && !moved {
        if let Some(z) = layer {
            set_attribute(holder, "relativeHeight", &z.to_string(), edits)?;
        }
        return Ok(());
    }
    if moved && old.locked && new.locked {
        return Err(Error::Unrepresentable);
    }
    let anchor = old.wrap != WrapMode::Inline;
    let wrap = anchor.then(|| wrapping(holder, wp)).transpose()?;
    update_distances(holder, wrap, old, new, edits)?;
    if new.wrap == WrapMode::Inline {
        if anchor {
            make_inline(holder, wp, edits)?;
        }
        return Ok(());
    }
    if let Some(z) = layer {
        set_attribute(holder, "relativeHeight", &z.to_string(), edits)?;
    } else if !anchor {
        return Err(Error::Unrepresentable);
    }
    let simple = anchor && flag(holder, "simplePos")?;
    let position = emit::Position::new(new, drawing, simple)?;
    for (key, value) in emit::flags(new, position.simple) {
        if !anchor || emit::boolean(flag(holder, key)?) != value {
            set_attribute(holder, key, value, edits)?;
        }
    }
    if let Some(wrap) = wrap {
        if moved {
            update_position(holder, wp, &position, edits)?;
        }
        update_wrap(wrap, wp, old, new, edits)?;
    } else {
        rename(holder, "anchor", edits)?;
        let prefix = crate::word::prefix(holder, wp)?;
        let at = frame.extent.range().start;
        edits.replace(at..at, position.xml(&prefix));
        let at = frame.props.range().start;
        edits.replace(at..at, emit::wrapping(new, &prefix)?);
    }
    Ok(())
}
