use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    ConnectionSite, Drawing, DrawingStyle, Fill, Model, Object, ObjectId, Shape,
    SlideObjectSettings, SlideRect, Stroke,
};
use roxmltree::Node;

use super::{bounds, child, required, valid_bounds};
use crate::xml::children;
use crate::{Bounds, Conformance, Error, Result};

pub(super) fn order<'a, 'i>(root: Node<'a, 'i>, p: &str) -> Result<Vec<Node<'a, 'i>>> {
    let mut stack: Vec<_> = children(root)
        .filter(Node::is_element)
        .map(|n| (n, 0, false))
        .collect();
    let mut output = Vec::new();
    stack.reverse();
    while let Some((shape, level, done)) = stack.pop() {
        if shape.has_tag_name((p, "grpSp")) && !done {
            if level >= 64 {
                return Err(Error::Limit);
            }
            stack.push((shape, level, true));
            let start = stack.len();
            stack.extend(
                children(shape)
                    .filter(Node::is_element)
                    .map(|n| (n, level + 1, false)),
            );
            stack[start..].reverse();
        } else if !shape.has_tag_name((p, "nvGrpSpPr"))
            && !shape.has_tag_name((p, "grpSpPr"))
            && !shape.has_tag_name((p, "extLst"))
        {
            output.push(shape);
        }
    }
    Ok(output)
}

pub(super) fn names(node: Node<'_, '_>) -> (&'static str, &'static str, &'static str) {
    match node.tag_name().name() {
        "grpSp" => ("nvGrpSpPr", "cNvGrpSpPr", "grpSpLocks"),
        "pic" => ("nvPicPr", "cNvPicPr", "picLocks"),
        "graphicFrame" => ("nvGraphicFramePr", "cNvGraphicFramePr", "graphicFrameLocks"),
        "cxnSp" => ("nvCxnSpPr", "cNvCxnSpPr", "cxnSpLocks"),
        _ => ("nvSpPr", "cNvSpPr", "spLocks"),
    }
}

pub(super) fn property<'a, 'i>(shape: Node<'a, 'i>, p: &str) -> Result<Option<Node<'a, 'i>>> {
    match child(shape, p, names(shape).0)? {
        Some(nv) => child(nv, p, "cNvPr"),
        None => Ok(None),
    }
}

fn flag(node: Node<'_, '_>, key: &str) -> Result<bool> {
    match node.attribute(key) {
        Some("1" | "true") => Ok(true),
        Some("0" | "false") | None => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

fn coords(off: Node<'_, '_>, ext: Node<'_, '_>) -> Result<Bounds> {
    let pair = |n: Node<'_, '_>, k: &str| {
        n.attribute(k)
            .ok_or(Error::InvalidXml)?
            .trim()
            .parse::<i64>()
            .map_err(|_| Error::InvalidXml)
    };
    let b = (
        pair(off, "x")?,
        pair(off, "y")?,
        pair(ext, "cx")?.try_into().map_err(|_| Error::InvalidXml)?,
        pair(ext, "cy")?.try_into().map_err(|_| Error::InvalidXml)?,
    );
    if !valid_bounds(b) {
        return Err(Error::InvalidXml);
    }
    Ok(b)
}

fn group_bounds(shape: Node<'_, '_>, class: Conformance) -> Result<Option<(Bounds, SlideRect)>> {
    let (p, a) = (class.presentation(), class.drawing());
    let Some(properties) = child(shape, p, "grpSpPr")? else {
        return Ok(None);
    };
    let Some(xfrm) = child(properties, a, "xfrm")? else {
        return Ok(None);
    };
    let (Some(off), Some(ext), Some(origin), Some(size)) = (
        child(xfrm, a, "off")?,
        child(xfrm, a, "ext")?,
        child(xfrm, a, "chOff")?,
        child(xfrm, a, "chExt")?,
    ) else {
        return Ok(None);
    };
    let outer = coords(off, ext)?;
    let (left_emu, top_emu, width_emu, height_emu) = coords(origin, size)?;
    if width_emu == 0 || height_emu == 0 || outer.2 == 0 || outer.3 == 0 {
        return Ok(None);
    }
    Ok(Some((
        outer,
        SlideRect {
            left_emu,
            top_emu,
            width_emu,
            height_emu,
        },
    )))
}

/// The shape number and the site number of one end.
type End = (u32, Option<u32>);

pub(super) fn endpoints(shape: Node<'_, '_>, class: Conformance) -> Result<Option<[End; 2]>> {
    let (p, a) = (class.presentation(), class.drawing());
    let Some(nv) = child(shape, p, "nvCxnSpPr")? else {
        return Ok(None);
    };
    let Some(links) = child(nv, p, "cNvCxnSpPr")? else {
        return Ok(None);
    };
    let (Some(start), Some(end)) = (child(links, a, "stCxn")?, child(links, a, "endCxn")?) else {
        return Ok(None);
    };
    let read = |n: Node<'_, '_>| {
        let number = |s: &str| s.trim().parse::<u32>().map_err(|_| Error::InvalidXml);
        let id = number(n.attribute("id").ok_or(Error::InvalidXml)?)?;
        Ok::<_, Error>((id, n.attribute("idx").map(number).transpose()?))
    };
    Ok(Some([read(start)?, read(end)?]))
}

/// Whether the file numbers the sites of this shape like `Model::connection_sites`.
fn numbered(shape: Node<'_, '_>, class: Conformance, object: &Object) -> Result<bool> {
    let Object::Drawing(drawing) = object else {
        return Ok(false);
    };
    let Some(props) = child(shape, class.presentation(), "spPr")? else {
        return Ok(true);
    };
    let a = class.drawing();
    let form = child(props, a, "prstGeom")?.and_then(|n| n.attribute("prst"));
    Ok(match (&drawing.shape, form) {
        (Shape::Ellipse, form) => form == Some("ellipse"),
        (_, None) => child(props, a, "custGeom")?.is_none(),
        (_, form) => matches!(form, Some("rect" | "roundRect")),
    })
}

pub(super) fn primitive(node: Node<'_, '_>, class: Conformance) -> Result<Option<Shape>> {
    let (p, a) = (class.presentation(), class.drawing());
    if !node.has_tag_name((p, "sp")) || child(node, p, "txBody")?.is_some() {
        return Ok(None);
    }
    let Some(props) = child(node, p, "spPr")? else {
        return Ok(None);
    };
    let Some(preset) = child(props, a, "prstGeom")? else {
        return Ok(None);
    };
    Ok(match preset.attribute("prst") {
        Some("rect") => Some(Shape::Rectangle),
        Some("ellipse") => Some(Shape::Ellipse),
        _ => None,
    })
}

pub(super) fn slot(node: Node<'_, '_>, class: Conformance) -> Result<bool> {
    let p = class.presentation();
    if node.has_tag_name((p, "grpSp")) {
        return Ok(group_bounds(node, class)?.is_some());
    }
    if line::read(node, class)?.is_some() {
        return Ok(true);
    }
    if node.has_tag_name((p, "cxnSp")) && endpoints(node, class)?.is_some()
        || primitive(node, class)?.is_some()
    {
        return Ok(bounds(node, class)?.is_some());
    }
    Ok(false)
}

fn solid(props: Node<'_, '_>, a: &str) -> Result<Option<[u8; 4]>> {
    let Some(fill) = child(props, a, "solidFill")? else {
        return Ok(None);
    };
    let Some(color) = child(fill, a, "srgbClr")? else {
        return Ok(None);
    };
    if children(color)
        .filter(Node::is_element)
        .any(|n| !n.has_tag_name((a, "alpha")))
    {
        return Ok(None);
    }
    let value = color.attribute("val").ok_or(Error::InvalidXml)?;
    if value.len() != 6 || !value.is_ascii() {
        return Err(Error::InvalidXml);
    }
    let mut rgba = [255; 4];
    for i in 0..3 {
        rgba[i] =
            u8::from_str_radix(&value[2 * i..2 * i + 2], 16).map_err(|_| Error::InvalidXml)?;
    }
    if let Some(alpha) = child(color, a, "alpha")? {
        let raw =
            crate::opc::picture::percentage(alpha.attribute("val").ok_or(Error::InvalidXml)?)?;
        if !(0..=100_000).contains(&raw) {
            return Err(Error::InvalidXml);
        }
        rgba[3] = ((i64::from(raw) * 255 + 50_000) / 100_000) as u8;
    }
    Ok(Some(rgba))
}

fn style(shape: Node<'_, '_>, class: Conformance) -> Result<DrawingStyle> {
    let mut style = DrawingStyle::default();
    let (p, a) = (class.presentation(), class.drawing());
    let prop = if shape.has_tag_name((p, "grpSp")) {
        "grpSpPr"
    } else {
        "spPr"
    };
    let Some(props) = child(shape, p, prop)? else {
        return Ok(style);
    };
    if let Some(xfrm) = child(props, a, "xfrm")? {
        style.angle = xfrm
            .attribute("rot")
            .unwrap_or("0")
            .parse()
            .map_err(|_| Error::InvalidXml)?;
        style.flip_x = flag(xfrm, "flipH")?;
        style.flip_y = flag(xfrm, "flipV")?;
    }
    style.fill = solid(props, a)?.map(Fill::Solid);
    if let Some(line) = child(props, a, "ln")?
        && let Some(value) = line.attribute("w")
        && let Some(rgba) = solid(line, a)?
    {
        let width_emu = value.parse().map_err(|_| Error::InvalidXml)?;
        if width_emu > 0 {
            style.stroke = Some(Stroke { width_emu, rgba });
        }
    }
    Ok(style)
}

#[derive(Default)]
pub(super) struct Read {
    ids: BTreeMap<u32, Option<ObjectId>>,
    members: BTreeMap<usize, ObjectId>,
    connectors: Vec<(ObjectId, [End; 2])>,
    numbered: BTreeSet<ObjectId>,
    styles: Vec<(ObjectId, DrawingStyle, SlideObjectSettings)>,
}

pub(super) fn is_text(model: &Model, id: ObjectId) -> Result<bool> {
    Ok(matches!(
        model.object(id)?,
        Object::Drawing(Drawing {
            shape: Shape::TextBox(_),
            ..
        })
    ))
}

impl Read {
    /// The object read from the shape that starts at a byte.
    pub(super) fn members(&self) -> &BTreeMap<usize, ObjectId> {
        &self.members
    }

    pub(super) fn insert(
        &mut self,
        shape: Node<'_, '_>,
        class: Conformance,
        model: &mut Model,
        remaining: &mut usize,
    ) -> Result<Option<ObjectId>> {
        let p = class.presentation();
        let (pos, form, ends) = if shape.has_tag_name((p, "grpSp")) {
            let Some((pos, _)) = group_bounds(shape, class)? else {
                return Ok(None);
            };
            let mut members = Vec::new();
            for item in children(shape).filter(Node::is_element) {
                if matches!(item.tag_name().name(), "nvGrpSpPr" | "grpSpPr" | "extLst") {
                    continue;
                }
                let Some(&id) = self.members.get(&item.range().start) else {
                    return Ok(None);
                };
                members.push(id);
            }
            if members.is_empty() {
                return Ok(None);
            }
            (pos, Shape::Group(members), None)
        } else if let Some(draw) = line::read(shape, class)? {
            (
                (draw.left_emu, draw.top_emu, draw.width_emu, draw.height_emu),
                draw.shape,
                None,
            )
        } else if shape.has_tag_name((p, "cxnSp")) {
            let Some(ends) = endpoints(shape, class)? else {
                return Ok(None);
            };
            let Some(pos) = bounds(shape, class)? else {
                return Ok(None);
            };
            (pos, Shape::Rectangle, Some(ends))
        } else if let Some(form) = primitive(shape, class)? {
            let Some(pos) = bounds(shape, class)? else {
                return Ok(None);
            };
            (pos, form, None)
        } else {
            return Ok(None);
        };
        if let Shape::Path(path) = &form {
            *remaining = remaining
                .checked_sub(size_of_val(path.segments.as_slice()))
                .ok_or(Error::Limit)?;
        }
        *remaining = remaining
            .checked_sub(size_of::<Object>())
            .ok_or(Error::Limit)?;
        let (left_emu, top_emu, width_emu, height_emu) = pos;
        let id = model.insert(Object::Drawing(Drawing {
            left_emu,
            top_emu,
            width_emu,
            height_emu,
            shape: form,
        }))?;
        if let Some(ends) = ends {
            self.connectors.push((id, ends));
        }
        Ok(Some(id))
    }

    pub(super) fn record(
        &mut self,
        shape: Node<'_, '_>,
        class: Conformance,
        model: &Model,
        id: Option<ObjectId>,
    ) -> Result<()> {
        let Some(id) = id else {
            return Ok(());
        };
        let (p, a) = (class.presentation(), class.drawing());
        let mut settings = SlideObjectSettings::default();
        self.members.insert(shape.range().start, id);
        if numbered(shape, class, model.object(id)?)? {
            self.numbered.insert(id);
        }
        if let Some(props) = property(shape, p)? {
            if let Some(raw) = props.attribute("id")
                && let Ok(number) = raw.trim().parse::<u32>()
            {
                self.ids
                    .entry(number)
                    .and_modify(|v| *v = None)
                    .or_insert(Some(id));
            }
            settings.name = props.attribute("name").unwrap_or("").into();
            settings.hidden = flag(props, "hidden")?;
        }
        let (nv, sub, lock) = names(shape);
        if let Some(nv) = child(shape, p, nv)?
            && let Some(cnv) = child(nv, p, sub)?
            && let Some(locks) = child(cnv, a, lock)?
        {
            settings.lock_position = flag(locks, "noMove")?;
            settings.lock_size = flag(locks, "noResize")?;
        }
        if shape.has_tag_name((p, "grpSp")) {
            settings.child_space = group_bounds(shape, class)?.map(|v| v.1);
        }
        let style = if matches!(model.object(id)?, Object::Drawing(_)) {
            style(shape, class)?
        } else {
            DrawingStyle::default()
        };
        self.styles.push((id, style, settings));
        Ok(())
    }

    pub(super) fn finish(self, model: &mut Model) -> Result<()> {
        let mut sites = BTreeMap::new();
        for (id, ends) in self.connectors {
            let get = |key| {
                self.ids
                    .get(&key)
                    .copied()
                    .flatten()
                    .ok_or(Error::InvalidPackage)
            };
            let Object::Drawing(mut drawing) = model.object(id)?.clone() else {
                return Err(Error::InvalidPackage);
            };
            let [start, end] = [get(ends[0].0)?, get(ends[1].0)?];
            drawing.shape = Shape::Connector { start, end };
            model.replace(id, Object::Drawing(drawing))?;
            let site = |target: ObjectId, index: Option<u32>| {
                index.map(if self.numbered.contains(&target) {
                    ConnectionSite::Site
                } else {
                    ConnectionSite::Unplaced
                })
            };
            sites.insert(id, [site(start, ends[0].1), site(end, ends[1].1)]);
        }
        for (id, style, _) in &self.styles {
            if *style != DrawingStyle::default() {
                model.set_drawing_style(*id, style.clone())?;
            }
        }
        // Attach before a locked group can refuse the change.
        for (&id, &connection) in &sites {
            let settings = SlideObjectSettings {
                connection,
                ..Default::default()
            };
            model.set_slide_object_settings(id, settings)?;
        }
        for (id, _, mut settings) in self.styles.into_iter().rev() {
            settings.connection = sites.remove(&id).unwrap_or_default();
            if settings != SlideObjectSettings::default() {
                model.set_slide_object_settings(id, settings)?;
            }
        }
        Ok(())
    }
}

pub(super) mod attributes;
pub(super) mod form;
pub(in crate::slides) mod line;
pub(super) mod patterns;
pub(super) mod presets;
mod write;
pub(crate) use write::complete;
pub(super) use write::write;
