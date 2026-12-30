//! ECMA-376-1 §20.1.7.6. Rotation uses the model's native 1/60000-degree units.
use super::*;
use crate::xml::Edits;
use eoc_model::{DrawingStyle, Model, ObjectId};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub(super) struct Transform {
    angle: i32,
    flip_x: bool,
    flip_y: bool,
}

pub(super) fn read(picture: Node<'_, '_>, class: Conformance) -> Result<Transform> {
    let Some(shape) = one(picture, class.picture(), "spPr")? else {
        return Ok(Transform::default());
    };
    let Some(node) = one(shape, class.drawing(), "xfrm")? else {
        return Ok(Transform::default());
    };
    let flip = |key: &str| match node.attribute(key).map(str::trim_ascii) {
        Some("1" | "true") => Ok(true),
        Some("0" | "false") | None => Ok(false),
        _ => Err(Error::Unsupported),
    };
    Ok(Transform {
        angle: if node.has_attribute("rot") {
            number(node, "rot")?
        } else {
            0
        },
        flip_x: flip("flipH")?,
        flip_y: flip("flipV")?,
    })
}

impl Transform {
    pub(super) fn style(self) -> Option<DrawingStyle> {
        (self != Self::default()).then(|| DrawingStyle {
            angle: self.angle,
            flip_x: self.flip_x,
            flip_y: self.flip_y,
            ..Default::default()
        })
    }

    pub(super) fn for_object(model: &Model, id: ObjectId) -> Result<Self> {
        let Some(style) = model.drawing_style(id)? else {
            return Ok(Self::default());
        };
        if !style.transform_only() {
            return Err(Error::Unrepresentable);
        }
        Ok(Self {
            angle: style.angle,
            flip_x: style.flip_x,
            flip_y: style.flip_y,
        })
    }

    pub(super) fn render(self, d: &Drawing, a: &str) -> String {
        let mut attrs = String::new();
        if self.angle != 0 {
            attrs.push_str(&format!(r#" rot="{}""#, self.angle));
        }
        if self.flip_x {
            attrs.push_str(r#" flipH="1""#);
        }
        if self.flip_y {
            attrs.push_str(r#" flipV="1""#);
        }
        let (cx, cy) = (d.width_emu, d.height_emu);
        format!(
            r#"<a:xfrm xmlns:a="{a}"{attrs}><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>"#
        )
    }
}

fn check_attributes(n: Node<'_, '_>, keys: &[&str]) -> Result<()> {
    if n.attributes()
        .any(|attr| attr.namespace().is_some() || !keys.contains(&attr.name()))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn resize(node: Node<'_, '_>, d: &Drawing, edits: &mut Edits) -> Result<()> {
    check_attributes(node, &["cx", "cy"])?;
    media::set_attribute(node, "cx", &d.width_emu.to_string(), edits)?;
    media::set_attribute(node, "cy", &d.height_emu.to_string(), edits)
}

pub(super) fn update(
    class: Conformance,
    frame: &Frame<'_, '_>,
    drawing: &Drawing,
    next: Transform,
    edits: &mut Edits,
) -> Result<()> {
    let prior = frame.transform;
    let size_changed =
        (drawing.width_emu, drawing.height_emu) != (frame.placement.width, frame.placement.height);
    if next == prior && !size_changed {
        return Ok(());
    }
    if size_changed {
        resize(frame.extent, drawing, edits)?;
    }
    let picture = frame
        .blip
        .parent_element()
        .and_then(|fill| fill.parent_element())
        .ok_or(Error::Unrepresentable)?;
    let a = class.drawing();
    let Some(shape) = one(picture, class.picture(), "spPr")? else {
        return if next == prior {
            Ok(())
        } else {
            Err(Error::Unrepresentable)
        };
    };
    let Some(node) = one(shape, a, "xfrm")? else {
        if next != prior {
            let xml = next.render(drawing, a);
            if let Some(child) = shape.children().find(Node::is_element) {
                let at = child.range().start;
                edits.replace(at..at, xml);
            } else {
                edits.append(shape, xml)?;
            }
        }
        return Ok(());
    };
    check_attributes(node, &["rot", "flipH", "flipV"])?;
    if node.children().any(|n| {
        !crate::word::whitespace(n) && !n.has_tag_name((a, "off")) && !n.has_tag_name((a, "ext"))
    }) {
        return Err(Error::Unrepresentable);
    }
    for key in ["off", "ext"] {
        let mut matches = node.children().filter(|n| n.has_tag_name((a, key)));
        let Some(child) = matches.next() else {
            continue;
        };
        if matches.next().is_some() || !child.children().all(crate::word::whitespace) {
            return Err(Error::Unrepresentable);
        }
        if key == "off" {
            check_attributes(child, &["x", "y"])?;
        } else {
            check_attributes(child, &["cx", "cy"])?;
            if size_changed {
                if number::<u64>(child, "cx").ok() != Some(frame.placement.width)
                    || number::<u64>(child, "cy").ok() != Some(frame.placement.height)
                {
                    return Err(Error::Unrepresentable);
                }
                resize(child, drawing, edits)?;
            }
        }
    }
    if prior.angle != next.angle {
        media::set_attribute(node, "rot", &next.angle.to_string(), edits)?;
    }
    for (key, old, new) in [
        ("flipH", prior.flip_x, next.flip_x),
        ("flipV", prior.flip_y, next.flip_y),
    ] {
        if old != new {
            media::set_attribute(node, key, if new { "1" } else { "0" }, edits)?;
        }
    }
    Ok(())
}
