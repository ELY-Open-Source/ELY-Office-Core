use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{ConnectionSite, Drawing, Model, Object, ObjectId, Shape, SlideRect};
use roxmltree::Node;

use super::{child, names, order, required, valid_bounds};
use crate::opc::picture::set_attribute;
use crate::slides::{order::Layer, pictures::Page, shapes};
use crate::xml::Edits;
use crate::{Bounds, Error, Parts, Result};

type Slot<'a, 'i> = (Node<'a, 'i>, Node<'a, 'i>);

pub(crate) fn complete(
    model: &Model,
    roots: impl IntoIterator<Item = ObjectId>,
) -> Result<Vec<ObjectId>> {
    let mut ordered = Vec::new();
    let mut stack: Vec<_> = roots.into_iter().map(|id| (id, false)).collect();
    stack.reverse();
    let mut seen = BTreeSet::new();
    while let Some((id, done)) = stack.pop() {
        if !done {
            if !seen.insert(id) {
                return Err(Error::Unrepresentable);
            }
            if let Object::Drawing(Drawing {
                shape: Shape::Group(members),
                ..
            }) = model.object(id)?
            {
                stack.push((id, true));
                stack.extend(members.iter().rev().map(|&member| (member, false)));
                continue;
            }
        }
        ordered.push(id);
    }
    Ok(ordered)
}

fn bounds(draw: &Drawing) -> Result<Bounds> {
    let result = (draw.left_emu, draw.top_emu, draw.width_emu, draw.height_emu);
    if !valid_bounds(result) {
        return Err(Error::Unrepresentable);
    }
    Ok(result)
}

fn transform(bounds: Bounds) -> String {
    let (x, y, w, h) = bounds;
    format!(r#"<a:off x="{x}" y="{y}"/><a:ext cx="{w}" cy="{h}"/>"#)
}

fn group_transform(bounds: Bounds, space: SlideRect) -> String {
    let (x, y, w, h) = (
        space.left_emu,
        space.top_emu,
        space.width_emu,
        space.height_emu,
    );
    format!(
        r#"{}<a:chOff x="{x}" y="{y}"/><a:chExt cx="{w}" cy="{h}"/>"#,
        transform(bounds)
    )
}

struct Graph<'a, 'i> {
    page: Page<'a, 'i>,
    slots: Vec<Slot<'a, 'i>>,
    numbers: BTreeMap<ObjectId, u32>,
    layers: BTreeMap<ObjectId, Layer>,
}

impl Graph<'_, '_> {
    fn number(&self, id: ObjectId) -> Result<u32> {
        self.numbers.get(&id).copied().ok_or(Error::Unrepresentable)
    }

    // PresentationML requires a site, so an end without one names the nearest.
    fn sites(&self, line: ObjectId) -> Result<[u32; 2]> {
        let sites = self.page.after.resolved_connection(line)?;
        Ok(sites.map(|site| match site {
            Some(ConnectionSite::Site(index) | ConnectionSite::Unplaced(index)) => index,
            None => 0,
        }))
    }

    fn primitive(&self, id: ObjectId, drawing: &Drawing) -> Result<String> {
        let class = self.page.book.class;
        let p = class.presentation();
        let a = class.drawing();
        let number = self.number(id)?;
        if matches!(drawing.shape, Shape::Path(_)) {
            return super::line::write(drawing, class, number);
        }
        let pos = transform(bounds(drawing)?);
        let (tag, nv, prop, join, form) = match drawing.shape {
            Shape::Connector { start, end } => {
                let (from, to) = (self.number(start)?, self.number(end)?);
                let [first, last] = self.sites(id)?;
                (
                    "cxnSp",
                    "nvCxnSpPr",
                    "cNvCxnSpPr",
                    format!(
                        r#"<a:stCxn id="{from}" idx="{first}"/><a:endCxn id="{to}" idx="{last}"/>"#
                    ),
                    "line",
                )
            }
            Shape::Rectangle => ("sp", "nvSpPr", "cNvSpPr", String::new(), "rect"),
            Shape::Ellipse => ("sp", "nvSpPr", "cNvSpPr", String::new(), "ellipse"),
            _ => return Err(Error::Unrepresentable),
        };
        Ok(format!(
            r#"<p:{tag} xmlns:p="{p}" xmlns:a="{a}"><p:{nv}><p:cNvPr id="{number}" name=""/><p:{prop}>{join}</p:{prop}><p:nvPr/></p:{nv}><p:spPr><a:xfrm>{pos}</a:xfrm><a:prstGeom prst="{form}"><a:avLst/></a:prstGeom></p:spPr></p:{tag}>"#
        ))
    }

    fn node(&self, id: ObjectId, out: &mut Parts, remaining: &mut usize) -> Result<String> {
        let class = self.page.book.class;
        let p = class.presentation();
        let a = class.drawing();
        let number = self.number(id)?;
        let layer = self.layers.get(&id).ok_or(Error::Unrepresentable)?;
        let original = layer.source.map(|i| (self.page.ids[i], self.slots[i].0));
        let model = self.page.after;
        let Object::Drawing(draw) = model.object(id)? else {
            return self
                .page
                .fragment(layer, &self.slots, &mut std::iter::once(number), out);
        };
        if matches!(draw.shape, Shape::TextBox(_) | Shape::Picture(_)) {
            return self
                .page
                .fragment(layer, &self.slots, &mut std::iter::once(number), out);
        }
        let mut edits = Edits::default();
        if let Shape::Group(members) = &draw.shape {
            // Without a stored space the members themselves span it, also after a resize.
            let space = model.group_space(id)?;
            let mut contents = String::new();
            for &member in members {
                let data = self.node(member, out, remaining)?;
                *remaining = remaining.checked_sub(data.len()).ok_or(Error::Limit)?;
                contents.push_str(&data);
            }
            if let Some((old, shape)) = original {
                if !shape.has_tag_name((p, "grpSp")) || layer.copy {
                    return Err(Error::Unrepresentable);
                }
                let Object::Drawing(was) = self.page.before.object(old)? else {
                    return Err(Error::Unrepresentable);
                };
                if bounds(was)? != bounds(draw)? || self.page.before.group_space(old)? != space {
                    let xfrm = required(required(shape, p, "grpSpPr")?, a, "xfrm")?;
                    let (x, y, w, h) = bounds(draw)?;
                    let local = (
                        space.left_emu,
                        space.top_emu,
                        space.width_emu,
                        space.height_emu,
                    );
                    for (name, x, y, w, h) in
                        [("", x, y, w, h), ("ch", local.0, local.1, local.2, local.3)]
                    {
                        let off = required(xfrm, a, if name.is_empty() { "off" } else { "chOff" })?;
                        let ext = required(xfrm, a, if name.is_empty() { "ext" } else { "chExt" })?;
                        set_attribute(off, "x", &x.to_string(), &mut edits)?;
                        set_attribute(off, "y", &y.to_string(), &mut edits)?;
                        set_attribute(ext, "cx", &w.to_string(), &mut edits)?;
                        set_attribute(ext, "cy", &h.to_string(), &mut edits)?;
                    }
                }
                let mut changed = false;
                for item in shape.children().filter(Node::is_element) {
                    if matches!(item.tag_name().name(), "nvGrpSpPr" | "grpSpPr" | "extLst")
                        && item.tag_name().namespace() == Some(p)
                    {
                        continue;
                    }
                    if !self.slots.iter().any(|s| s.0 == item) {
                        return Err(Error::Unrepresentable);
                    }
                    edits.replace(item.range(), std::mem::take(&mut contents));
                    changed = true;
                }
                if !changed {
                    return Err(Error::Unrepresentable);
                }
                return edits.apply_node(shape);
            }
            let xfrm = group_transform(bounds(draw)?, space);
            return Ok(format!(
                r#"<p:grpSp xmlns:p="{p}" xmlns:a="{a}"><p:nvGrpSpPr><p:cNvPr id="{number}" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm>{xfrm}</a:xfrm></p:grpSpPr>{contents}</p:grpSp>"#
            ));
        }
        let Some((old, shape)) = original else {
            return self.primitive(id, draw);
        };
        let Object::Drawing(was) = self.page.before.object(old)? else {
            return Err(Error::Unrepresentable);
        };
        if layer.copy {
            shapes::copy(shape, class, number, &mut edits)?;
            if self.page.before.slide_media(old)?.is_some() {
                for (_, _, link) in shapes::links(shape, class) {
                    self.page.book.check_copy_link(self.page.from(), link)?;
                }
                crate::slides::media::detach_copy(shape, class, &mut edits)?;
            }
        }
        if !matches!(draw.shape, Shape::Path(_)) && bounds(was)? != bounds(draw)? {
            crate::slides::place(shape, class, bounds(draw)?, &mut edits)?;
        }
        match (&was.shape, &draw.shape) {
            (Shape::Path(_), Shape::Path(_)) => super::line::patch(shape, draw, class, &mut edits)?,
            (Shape::Connector { .. }, Shape::Connector { start, end }) => {
                let (nv, props, _) = names(shape);
                let props = required(required(shape, p, nv)?, p, props)?;
                let old_sites = self.page.before.slide_object_settings(old)?.connection;
                let new_sites = model.slide_object_settings(id)?.connection;
                let sites = self.sites(id)?;
                for (i, (name, object)) in [("stCxn", *start), ("endCxn", *end)]
                    .into_iter()
                    .enumerate()
                {
                    let n = required(props, a, name)?;
                    if old_sites[i] != new_sites[i] {
                        set_attribute(n, "idx", &sites[i].to_string(), &mut edits)?;
                    }
                    let expected = self.number(object)?;
                    if n.attribute("id").and_then(|v| v.parse::<u32>().ok()) != Some(expected) {
                        set_attribute(n, "id", &expected.to_string(), &mut edits)?;
                    }
                }
            }
            (Shape::Rectangle | Shape::Ellipse, Shape::Rectangle | Shape::Ellipse) => {
                if was.shape != draw.shape {
                    let preset = required(required(shape, p, "spPr")?, a, "prstGeom")?;
                    set_attribute(
                        preset,
                        "prst",
                        if draw.shape == Shape::Ellipse {
                            "ellipse"
                        } else {
                            "rect"
                        },
                        &mut edits,
                    )?;
                }
            }
            _ => return Err(Error::Unrepresentable),
        }
        edits.apply_node(shape)
    }
}

fn art(model: &Model, id: ObjectId) -> Result<bool> {
    Ok(matches!(
        model.object(id)?,
        Object::Drawing(Drawing {
            shape: Shape::Rectangle
                | Shape::Ellipse
                | Shape::Group(_)
                | Shape::Connector { .. }
                | Shape::Path(_),
            ..
        })
    ))
}

pub(in crate::slides) fn write(
    page: &Page<'_, '_>,
    out: &mut Parts,
    remaining: &mut usize,
) -> Result<bool> {
    let mut extended = false;
    for &id in page.ids {
        extended |= art(page.before, id)?;
    }
    for layer in page.target {
        extended |= art(page.after, layer.id)?;
    }
    if !extended {
        return Ok(false);
    }
    let before = complete(page.before, page.ids.iter().copied())?;
    let after = complete(page.after, page.target.iter().map(|l| l.id))?;
    if page.source.is_none() && before == after {
        let mut changed = false;
        for &id in &before {
            if page.before.object(id)? != page.after.object(id)?
                || page.before.slide_frame(id)? != page.after.slide_frame(id)?
                || page.before.slide_object_settings(id)?.child_space
                    != page.after.slide_object_settings(id)?.child_space
                || page.before.slide_object_settings(id)?.connection
                    != page.after.slide_object_settings(id)?.connection
                || matches!(page.before.object(id)?, Object::Chart(_))
                    && crate::slides::structured::changed(page.before, id, page.after, id)?
            {
                changed = true;
                break;
            }
        }
        if !changed {
            return Ok(true);
        }
    }
    let class = page.book.class;
    let p = class.presentation();
    let mut slots = Vec::new();
    for shape in order(page.slide, p)? {
        if let Some(body) = page.slot(shape)? {
            slots.push((shape, body));
        }
    }
    if slots.len() != before.len() {
        return Err(Error::Unrepresentable);
    }
    let positions: BTreeMap<_, _> = before.iter().copied().zip(0..).collect();
    let mut removed: BTreeSet<_> = (0..before.len()).collect();
    let mut identities = BTreeSet::new();
    let mut layers = BTreeMap::new();
    for &id in &after {
        let old = page
            .after
            .copy_source(id)
            .filter(|_| !positions.contains_key(&id))
            .unwrap_or(id);
        let source = positions.get(&old).copied();
        let copy =
            source.is_some() && (page.source.is_none() && id != old || !identities.insert(old));
        if let Some(i) = source
            && !copy
        {
            removed.remove(&i);
        }
        layers.insert(id, Layer { id, source, copy });
    }
    let mut used = shapes::check_slots(page.slide, &slots, &removed, true, class)?;
    used.insert(1);
    let mut free = (2..=u32::MAX).filter(|i| !used.contains(i));
    let mut numbers = BTreeMap::new();
    for (&id, layer) in &layers {
        let n = if let Some(i) = layer.source
            && !layer.copy
        {
            shapes::id(shapes::properties(slots[i].0, class)?)?
        } else {
            free.next().ok_or(Error::Limit)?
        };
        numbers.insert(id, n);
    }
    let roots: Vec<_> = slots
        .iter()
        .filter(|s| s.0.parent_element() == Some(page.slide))
        .map(|s| s.0)
        .collect();
    if roots.len() != page.ids.len() {
        return Err(Error::Unrepresentable);
    }
    let graph = Graph {
        page: Page {
            book: page.book,
            path: page.path,
            source: page.source,
            slide: page.slide,
            before: page.before,
            after: page.after,
            ids: &before,
            target: page.target,
        },
        slots,
        numbers,
        layers,
    };
    let mut edits = Edits::default();
    let mut nodes = roots.iter();
    for layer in page.target {
        let xml = graph.node(layer.id, out, remaining)?;
        *remaining = remaining.checked_sub(xml.len()).ok_or(Error::Limit)?;
        if let Some(node) = nodes.next() {
            edits.replace(node.range(), xml);
        } else if let Some(ext) = child(page.slide, p, "extLst")? {
            let at = ext.range().start;
            edits.replace(at..at, xml);
        } else {
            edits.append(page.slide, xml)?;
        }
    }
    for old in nodes {
        edits.replace(old.range(), String::new());
    }
    let next = edits.apply(page.slide.document().input_text())?;
    crate::xml::parse(&next)?;
    out.set(page.path, next)?;
    Ok(true)
}
