use super::{
    child, names, order,
    patterns::{DOT_EMU, PATTERNS},
    property, required,
    write::complete,
};
use crate::opc::{
    Opc,
    picture::{self, measure, set_attribute},
};
use crate::xml::{Edits, children, parse};
use crate::{Conformance, Error, Parts, Result, slides};
use eoc_model::{
    CenterForm, ColorStop, DrawingStyle, Fill, LineJoin, Model, Object, ObjectId, PictureFill,
    SlideObjectSettings,
};
use roxmltree::Node;

/// What follows the fill of a line.
const LINE_TAIL: &[&str] = &[
    "prstDash", "custDash", "round", "bevel", "miter", "headEnd", "tailEnd", "extLst",
];

fn old_id(before: &Model, after: &Model, id: ObjectId) -> Option<ObjectId> {
    if before.object(id).is_ok() {
        Some(id)
    } else {
        after
            .copy_source(id)
            .filter(|&old| before.object(old).is_ok())
    }
}

fn settings(
    old: &SlideObjectSettings,
    new: &SlideObjectSettings,
    node: Node<'_, '_>,
    class: Conformance,
    edits: &mut Edits,
) -> Result<()> {
    let p = class.presentation();
    let a = class.drawing();
    let props = property(node, p)?.ok_or(Error::Unrepresentable)?;
    if old.hidden != new.hidden {
        set_attribute(props, "hidden", if new.hidden { "1" } else { "0" }, edits)?;
    }
    if old.name != new.name {
        set_attribute(props, "name", &new.name, edits)?;
    }
    if (old.lock_position, old.lock_size) != (new.lock_position, new.lock_size) {
        let (nv, sub, locks) = names(node);
        let header = required(required(node, p, nv)?, p, sub)?;
        let position = if new.lock_position { "1" } else { "0" };
        let size = if new.lock_size { "1" } else { "0" };
        if let Some(lock) = child(header, a, locks)? {
            if new.lock_position != old.lock_position {
                set_attribute(lock, "noMove", position, edits)?;
            }
            if new.lock_size != old.lock_size {
                set_attribute(lock, "noResize", size, edits)?;
            }
        } else {
            let text =
                format!(r#"<a:{locks} xmlns:a="{a}" noMove="{position}" noResize="{size}"/>"#);
            if let Some(first) = header.children().find(Node::is_element) {
                let at = first.range().start;
                edits.replace(at..at, text);
            } else {
                edits.append(header, text)?;
            }
        }
    }
    Ok(())
}

fn color(class: Conformance, [r, g, b, alpha]: [u8; 4]) -> String {
    let value = if alpha == 255 {
        String::new()
    } else {
        format!(
            r#"<a:alpha val="{}"/>"#,
            measure(class, (u32::from(alpha) * 100_000 + 127) / 255)
        )
    };
    format!(r#"<a:srgbClr val="{r:02X}{g:02X}{b:02X}">{value}</a:srgbClr>"#)
}

fn solid(class: Conformance, rgba: [u8; 4]) -> String {
    let a = class.drawing();
    format!(
        r#"<a:solidFill xmlns:a="{a}">{}</a:solidFill>"#,
        color(class, rgba)
    )
}

/// An element with attributes, for a part that may bind the prefix to something else.
fn scoped(class: Conformance, element: &str) -> String {
    element.replacen(' ', &format!(r#" xmlns:a="{}" "#, class.drawing()), 1)
}

/// None of the other fills, and only patterns that DrawingML names. The caller binds `a`.
pub(in crate::slides) fn patterned(class: Conformance, fill: &Fill) -> Result<String> {
    let Fill::Pattern {
        rows,
        foreground,
        background,
        unit_emu: DOT_EMU,
    } = fill
    else {
        return Err(Error::Unrepresentable);
    };
    let known = PATTERNS.iter().find(|(_, dots)| dots == rows);
    let (name, _) = known.ok_or(Error::Unrepresentable)?;
    Ok(format!(
        r#"<a:pattFill prst="{name}"><a:fgClr>{}</a:fgClr><a:bgClr>{}</a:bgClr></a:pattFill>"#,
        color(class, *foreground),
        color(class, *background)
    ))
}

fn stop_list(class: Conformance, stops: &[ColorStop]) -> String {
    let stops = stops.iter().map(|stop| {
        let place = measure(class, stop.offset);
        format!(r#"<a:gs pos="{place}">{}</a:gs>"#, color(class, stop.rgba))
    });
    stops.collect()
}

/// None of the other fills. The caller binds `a`.
pub(in crate::slides) fn centered(class: Conformance, fill: &Fill) -> Result<String> {
    let Fill::Center {
        form,
        focus,
        area,
        stops,
    } = fill
    else {
        return Err(Error::Unrepresentable);
    };
    let path = match form {
        CenterForm::Circle => "circle",
        CenterForm::Rectangle => "rect",
        CenterForm::Ellipse => "shape",
    };
    let sides = |insets: [i64; 4]| -> String {
        let named = ["l", "t", "r", "b"].into_iter().zip(insets);
        let stated = named.filter(|(_, inset)| *inset != 0);
        let write = stated.map(|(side, inset)| {
            let sign = if inset < 0 { "-" } else { "" };
            let size = measure(class, inset.unsigned_abs() as u32);
            format!(r#" {side}="{sign}{size}""#)
        });
        write.collect()
    };
    Ok(format!(
        r#"<a:gradFill rotWithShape="1"><a:gsLst>{}</a:gsLst><a:path path="{path}"><a:fillToRect{}/></a:path><a:tileRect{}/></a:gradFill>"#,
        stop_list(class, stops),
        sides(focus.map(i64::from)),
        sides(area.map(i64::from)),
    ))
}

/// A linear gradient in the direction that the angle states for a shape of any size. The caller
/// binds `a`.
pub(in crate::slides) fn gradient(class: Conformance, angle: i32, stops: &[ColorStop]) -> String {
    let list = stop_list(class, stops);
    let angle = angle.rem_euclid(360 * 60_000);
    format!(
        r#"<a:gradFill rotWithShape="1"><a:gsLst>{list}</a:gsLst><a:lin ang="{angle}" scaled="0"/></a:gradFill>"#
    )
}

fn joined(class: Conformance, join: LineJoin) -> String {
    let a = class.drawing();
    match join {
        LineJoin::Round => format!(r#"<a:round xmlns:a="{a}"/>"#),
        LineJoin::Bevel => format!(r#"<a:bevel xmlns:a="{a}"/>"#),
        LineJoin::Miter(limit) => {
            format!(
                r#"<a:miter xmlns:a="{a}" lim="{}"/>"#,
                measure(class, limit)
            )
        }
    }
}

fn insert_before(
    props: Node<'_, '_>,
    a: &str,
    keys: &[&str],
    content: String,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(next) = children(props)
        .find(|n| n.tag_name().namespace() == Some(a) && keys.contains(&n.tag_name().name()))
    {
        let at = next.range().start;
        edits.replace(at..at, content);
        Ok(())
    } else {
        edits.append(props, content)
    }
}

fn paint(
    old: &DrawingStyle,
    new: &DrawingStyle,
    node: Node<'_, '_>,
    class: Conformance,
    edits: &mut Edits,
    mut link: impl FnMut(&PictureFill) -> Result<String>,
) -> Result<()> {
    let (p, a) = (class.presentation(), class.drawing());
    if old.opacity != new.opacity || old.clip != new.clip {
        return Err(Error::Unrepresentable);
    }
    let group = node.has_tag_name((p, "grpSp"));
    let props = required(node, p, if group { "grpSpPr" } else { "spPr" })?;
    if (old.angle, old.flip_x, old.flip_y) != (new.angle, new.flip_x, new.flip_y) {
        let xfrm = required(props, a, "xfrm")?;
        if old.angle != new.angle {
            set_attribute(xfrm, "rot", &new.angle.to_string(), edits)?;
        }
        for (key, was, now) in [
            ("flipH", old.flip_x, new.flip_x),
            ("flipV", old.flip_y, new.flip_y),
        ] {
            if was != now {
                set_attribute(xfrm, key, if now { "1" } else { "0" }, edits)?;
            }
        }
    }
    if old.form != new.form {
        let text = match &new.form {
            Some(form) => super::form::write(form, a)?,
            None => format!(r#"<a:prstGeom xmlns:a="{a}" prst="rect"><a:avLst/></a:prstGeom>"#),
        };
        let outline = children(props)
            .find(|n| n.has_tag_name((a, "custGeom")) || n.has_tag_name((a, "prstGeom")));
        // A placeholder without an outline of its own takes that of its layout.
        let outline = outline.ok_or(Error::Unrepresentable)?;
        edits.replace(outline.range(), text);
    }
    if old.fill != new.fill {
        let text = match &new.fill {
            None => format!(r#"<a:noFill xmlns:a="{a}"/>"#),
            Some(Fill::Solid(value)) => solid(class, *value),
            Some(Fill::Linear { angle, stops }) => scoped(class, &gradient(class, *angle, stops)),
            Some(mixed @ Fill::Center { .. }) => scoped(class, &centered(class, mixed)?),
            Some(pattern @ Fill::Pattern { .. }) => scoped(class, &patterned(class, pattern)?),
            Some(Fill::Picture(picture)) => scoped(
                class,
                &slides::design::pictured::write(class, picture, &link(picture)?),
            ),
            _ => return Err(Error::Unrepresentable),
        };
        let mut fills = children(props).filter(|n| {
            n.tag_name().namespace() == Some(a)
                && matches!(
                    n.tag_name().name(),
                    "noFill" | "solidFill" | "gradFill" | "blipFill" | "pattFill" | "grpFill"
                )
        });
        if let Some(fill) = fills.next() {
            let known = match fill.tag_name().name() {
                "noFill" | "solidFill" | "grpFill" => true,
                "gradFill" => {
                    matches!(old.fill, Some(Fill::Linear { .. } | Fill::Center { .. }))
                }
                "pattFill" => matches!(old.fill, Some(Fill::Pattern { .. })),
                "blipFill" => matches!(old.fill, Some(Fill::Picture(_))),
                _ => false,
            };
            if fills.next().is_some()
                || !known
                || fill.descendants().any(|n| {
                    // Extensions of a picture go with the picture.
                    let owner = n.parent().map(|parent| parent.tag_name().name());
                    n.has_tag_name((a, "extLst")) && owner != Some("blip")
                })
            {
                return Err(Error::Unrepresentable);
            }
            edits.replace(fill.range(), text);
        } else {
            insert_before(
                props,
                a,
                &["ln", "effectLst", "effectDag", "scene3d", "sp3d", "extLst"],
                text,
                edits,
            )?;
        }
    }
    let corners = new.stroke.is_some() && (old.stroke.is_none() || old.join != new.join);
    if old.stroke != new.stroke || corners {
        if group {
            return Err(Error::Unrepresentable);
        }
        if let Some(line) = child(props, a, "ln")? {
            // An empty element takes only one piece of content.
            let together =
                corners && old.stroke != new.stroke && !children(line).any(|n| n.is_element());
            match new.stroke {
                Some(_) if old.stroke == new.stroke => {}
                Some(stroke) => {
                    set_attribute(line, "w", &stroke.width_emu.to_string(), edits)?;
                    let mut text = solid(class, stroke.rgba);
                    if together {
                        text.push_str(&joined(class, new.join));
                    }
                    if let Some(fill) = children(line).find(|n| {
                        n.tag_name().namespace() == Some(a)
                            && matches!(
                                n.tag_name().name(),
                                "noFill" | "solidFill" | "gradFill" | "pattFill"
                            )
                    }) {
                        if !matches!(fill.tag_name().name(), "noFill" | "solidFill") {
                            return Err(Error::Unrepresentable);
                        }
                        edits.replace(fill.range(), text);
                    } else {
                        insert_before(line, a, LINE_TAIL, text, edits)?;
                    }
                }
                None => {
                    let none = format!(r#"<a:noFill xmlns:a="{a}"/>"#);
                    if let Some(fill) = child(line, a, "solidFill")? {
                        edits.replace(fill.range(), none);
                    } else {
                        // The color came from the shape's style.
                        insert_before(line, a, LINE_TAIL, none, edits)?;
                    }
                }
            }
            if corners && !together {
                let text = joined(class, new.join);
                let named = ["round", "bevel", "miter"];
                match children(line).find(|n| named.iter().any(|tag| n.has_tag_name((a, *tag)))) {
                    Some(join) => edits.replace(join.range(), text),
                    None => insert_before(line, a, &["headEnd", "tailEnd", "extLst"], text, edits)?,
                }
            }
        } else {
            let text = new.stroke.map_or_else(
                || format!(r#"<a:ln xmlns:a="{a}"><a:noFill/></a:ln>"#),
                |stroke| {
                    format!(
                        r#"<a:ln xmlns:a="{a}" w="{}">{}{}</a:ln>"#,
                        stroke.width_emu,
                        solid(class, stroke.rgba),
                        joined(class, new.join)
                    )
                },
            );
            insert_before(
                props,
                a,
                &["effectLst", "effectDag", "scene3d", "sp3d", "extLst"],
                text,
                edits,
            )?;
        }
    }
    if (old.shadow, old.effects) != (new.shadow, new.effects) {
        let (shadow, effects) = (new.shadow.as_ref(), &new.effects);
        let text = slides::design::cast::list(class, shadow, effects, |rgba| color(class, rgba));
        let text = format!(r#"<a:effectLst xmlns:a="{a}">{text}</a:effectLst>"#);
        if child(props, a, "effectDag")?.is_some() {
            return Err(Error::Unrepresentable);
        }
        if let Some(list) = child(props, a, "effectLst")? {
            // Other effects stay as they are only when nothing touches the list.
            if !slides::design::cast::complete(list, class)? {
                return Err(Error::Unrepresentable);
            }
            edits.replace(list.range(), text);
        } else {
            insert_before(props, a, &["scene3d", "sp3d", "extLst"], text, edits)?;
        }
    }
    Ok(())
}

pub(in crate::slides) fn write(out: &mut Parts, before: &Model, after: &Model) -> Result<()> {
    let book = Opc::open(out)?;
    let class = book.class;
    let paths = slides::paths(&book)?;
    if paths.len() != after.slides().len() {
        return Err(Error::InvalidSlideIndex);
    }
    let pages = after.page_objects()?;
    let default = SlideObjectSettings::default();
    let normal = DrawingStyle::default();
    for (&page, path) in after.slides().iter().zip(paths) {
        let roots = slides::order::roots(after, &pages[&page])?;
        let mut changes = Vec::new();
        let ids = complete(after, roots)?;
        for (i, &id) in ids.iter().enumerate() {
            let previous = old_id(before, after, id);
            let old = previous
                .map(|old| before.slide_object_settings(old))
                .transpose()?
                .unwrap_or(&default);
            let new = after.slide_object_settings(id)?;
            let original = previous
                .map(|old| before.drawing_style(old))
                .transpose()?
                .flatten()
                .unwrap_or(&normal);
            let style = after.drawing_style(id)?.unwrap_or(&normal);
            if old != new || original != style {
                changes.push((i, old, new, original, style));
            }
        }
        if changes.is_empty() {
            continue;
        }
        let current = out.clone();
        let book = Opc::open(&current)?;
        let doc = parse(book.xml(&path)?)?;
        let tree = slides::tree(&doc, class.presentation(), "sld")?;
        let reader = slides::pictures::Page {
            book: &book,
            path: &path,
            source: None,
            slide: tree,
            before: after,
            after,
            ids: &[],
            target: &[],
        };
        let mut nodes = Vec::new();
        for node in order(tree, class.presentation())? {
            if reader.slot(node)?.is_some() {
                nodes.push(node);
            }
        }
        if nodes.len() != ids.len() {
            return Err(Error::Unrepresentable);
        }
        let mut edits = Edits::default();
        for (index, old, new, original, style) in changes {
            let node = nodes[index];
            if old != new {
                settings(old, new, node, class, &mut edits)?;
            }
            if original != style {
                if !matches!(after.object(ids[index])?, Object::Drawing(_)) {
                    return Err(Error::Unrepresentable);
                }
                paint(original, style, node, class, &mut edits, |fill| {
                    picture::attach(&book, out, &path, &fill.data)
                })?;
            }
        }
        let updated = edits.apply(doc.input_text())?;
        parse(&updated)?;
        out.set(&path, updated)?;
    }
    Ok(())
}
