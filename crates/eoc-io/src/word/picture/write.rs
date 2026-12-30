use std::collections::BTreeSet;

use eoc_model::{Model, ObjectId};

use super::*;
use crate::Parts;
use crate::word::{Inline, blocks, equations, order};
use crate::xml::Edits;

fn drawing(model: &Model, id: ObjectId) -> Result<(&Drawing, &Picture)> {
    let Object::Drawing(drawing) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    let Shape::Picture(picture) = &drawing.shape else {
        return Err(Error::Unrepresentable);
    };
    if model.object_style(id)?.is_some() || !model.text_formats(id)?.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok((drawing, picture))
}

#[derive(Default)]
pub(in crate::word) struct Layout<'a, 'i> {
    original: Vec<ObjectId>,
    pub(in crate::word) target: Vec<ObjectId>,
    changed: BTreeSet<ObjectId>,
    attached: BTreeMap<ObjectId, Vec<ObjectId>>,
    frames: BTreeMap<ObjectId, Frame<'a, 'i>>,
    pub(in crate::word) equations: BTreeMap<ObjectId, Node<'a, 'i>>,
    removed: BTreeSet<ObjectId>,
    layers: BTreeMap<ObjectId, u32>,
}

impl<'a, 'i> Layout<'a, 'i> {
    pub(in crate::word) fn new(
        body: Node<'a, 'i>,
        class: Conformance,
        before: &Model,
        after: &Model,
        fields: &[Range<usize>],
    ) -> Result<Self> {
        let mut layout = Self::default();
        let w = class.word();
        let mut ids = before.order().iter().copied();
        let mut inline = BTreeSet::new();
        let mut remaining = crate::MAX_EXPANDED_BYTES;
        for p in blocks(body, w).filter(|n| n.has_tag_name((w, "p"))) {
            let objects = crate::word::inline(p, class, fields, &mut remaining)?;
            let single = crate::word::standalone(p, &objects);
            let id = ids.next().ok_or(Error::InvalidPackage)?;
            layout.original.push(id);
            if !single && !matches!(before.object(id)?, Object::Paragraph(_)) {
                return Err(Error::InvalidPackage);
            }
            for item in objects {
                let key = if single {
                    id
                } else {
                    let child = ids.next().ok_or(Error::InvalidPackage)?;
                    inline.insert(child);
                    layout.attached.entry(id).or_default().push(child);
                    child
                };
                match item {
                    Inline::Picture(frame) => {
                        drawing(before, key)?;
                        layout.frames.insert(key, frame);
                    }
                    Inline::Equation(node, value) => {
                        if before.object(key)? != &Object::Equation(value) {
                            return Err(Error::InvalidPackage);
                        }
                        layout.equations.insert(key, node);
                    }
                }
            }
        }
        if ids.next().is_some() {
            return Err(Error::InvalidPackage);
        }
        layout.target = after
            .order()
            .iter()
            .copied()
            .filter(|id| !inline.contains(id))
            .collect();
        order::check_anchors(
            before,
            after,
            &layout.attached,
            &mut layout.removed,
            &mut layout.changed,
        )?;
        layout.assign_layers(after, class)?;
        Ok(layout)
    }

    fn assign_layers(&mut self, model: &Model, class: Conformance) -> Result<()> {
        let wp = class.word_drawing();
        let mut previous = None;
        let mut pending = Vec::new();
        for &id in model.order() {
            if !matches!(model.object(id)?, Object::Drawing(_)) {
                continue;
            }
            let (object, _) = drawing(model, id)?;
            if let Some(frame) = self.frames.get(&id) {
                if frame.container.has_tag_name((wp, "anchor")) {
                    let level = number::<u32>(frame.container, "relativeHeight").unwrap_or(0);
                    assign(&mut self.layers, &mut pending, previous, u64::from(level))?;
                    previous = Some(level);
                }
            } else if object.left_emu != 0
                || object.top_emu != 0
                || model
                    .copy_source(id)
                    .and_then(|key| self.frames.get(&key))
                    .is_some_and(|frame| frame.container.has_tag_name((wp, "anchor")))
            {
                pending.push(id);
            }
        }
        assign(
            &mut self.layers,
            &mut pending,
            previous,
            u64::from(u32::MAX) + 1,
        )
    }

    pub(in crate::word) fn original<'m>(&'m self, model: &'m Model) -> order::Sequence<'m> {
        order::Sequence {
            model,
            units: &self.original,
            changed: None,
        }
    }

    pub(in crate::word) fn updated<'m>(&'m self, model: &'m Model) -> order::Sequence<'m> {
        order::Sequence {
            model,
            units: &self.target,
            changed: Some(&self.changed),
        }
    }

    pub(in crate::word) fn repeatable(&self, index: usize) -> bool {
        self.original
            .get(index)
            .is_some_and(|id| self.frames.contains_key(id) || self.equations.contains_key(id))
    }
}

fn assign(
    levels: &mut BTreeMap<ObjectId, u32>,
    pending: &mut Vec<ObjectId>,
    previous: Option<u32>,
    limit: u64,
) -> Result<()> {
    if pending.is_empty() {
        return Ok(());
    }
    let first = previous.map_or(0, |z| u64::from(z) + 1);
    let available = limit.checked_sub(first).ok_or(Error::Unrepresentable)?;
    let count = pending.len() as u64;
    if available < count {
        return Err(Error::Unrepresentable);
    }
    let step = (available / count).min(1024);
    for (index, id) in pending.drain(..).enumerate() {
        levels.insert(id, (first + (index as u64 + 1) * step - 1) as u32);
    }
    Ok(())
}

pub(in crate::word) struct Writer<'a, 'b> {
    book: &'a Opc<'b>,
    output: &'a mut Parts,
    before: &'a Model,
    after: &'a Model,
    reserved: BTreeSet<u32>,
    next: u32,
}

impl<'a, 'b> Writer<'a, 'b> {
    pub(in crate::word) fn new(
        book: &'a Opc<'b>,
        output: &'a mut Parts,
        before: &'a Model,
        after: &'a Model,
        root: Node<'_, '_>,
    ) -> Self {
        let reserved = root
            .descendants()
            .filter(|n| n.has_tag_name((book.class.word_drawing(), "docPr")))
            .filter_map(|n| n.attribute("id")?.trim().parse().ok())
            .collect();
        Self {
            book,
            output,
            before,
            after,
            reserved,
            next: 0,
        }
    }

    fn allocate(&mut self) -> Result<u32> {
        loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            if !self.reserved.contains(&self.next) {
                return Ok(self.next);
            }
        }
    }

    pub(in crate::word) fn paragraph(
        &mut self,
        layout: &Layout<'_, '_>,
        owner: ObjectId,
        paragraph: Node<'_, '_>,
        edits: &mut Edits,
    ) -> Result<()> {
        let Some(items) = layout.attached.get(&owner) else {
            return Ok(());
        };
        if items.len() > 1
            && items
                .iter()
                .filter(|id| !layout.removed.contains(*id))
                .count()
                == 1
        {
            let w = self.book.class.word();
            let bare = if items.iter().any(|id| layout.equations.contains_key(id)) {
                equations::bare_mixed(paragraph, w)
            } else {
                let run = layout.frames[&items[0]]
                    .node
                    .parent_element()
                    .ok_or(Error::Unrepresentable)?;
                bare_run(paragraph, run)
                    && run
                        .children()
                        .filter(|n| !crate::word::whitespace(*n))
                        .eq(items.iter().map(|id| layout.frames[id].node))
            };
            if bare {
                // Keep the empty text owner distinguishable from a standalone object on reopen.
                let prefix = crate::word::prefix(paragraph, w)?;
                edits.append(paragraph, format!("<{prefix}r/>"))?;
            }
        }
        for &id in items {
            if let Some(&node) = layout.equations.get(&id) {
                if layout.removed.contains(&id) {
                    edits.replace(node.range(), String::new());
                } else {
                    let Object::Equation(value) = self.after.object(id)? else {
                        return Err(Error::Unrepresentable);
                    };
                    equations::patch(node, self.book.class, self.before, id, value, edits)?;
                }
                continue;
            }
            let frame = layout.frames.get(&id).ok_or(Error::Unrepresentable)?;
            if layout.removed.contains(&id) {
                edits.replace(frame.node.range(), String::new());
            } else {
                self.patch(frame, id, id, edits)?;
            }
        }
        Ok(())
    }

    pub(in crate::word) fn standalone(
        &mut self,
        layout: &Layout<'_, '_>,
        origin: Option<(ObjectId, Node<'_, '_>)>,
        id: ObjectId,
    ) -> Result<String> {
        let layer = layout.layers.get(&id).copied();
        let Some((source, p)) = origin else {
            let (object, picture) = drawing(self.after, id)?;
            let key = self.allocate()?;
            let link = media::attach(self.book, self.output, self.book.main, &picture.data)?;
            return new_picture(self.book.class, key, &link, layer, object, picture);
        };
        let frame = layout.frames.get(&source).ok_or(Error::Unrepresentable)?;
        let mut edits = Edits::default();
        if source != id {
            if frame
                .container
                .attributes()
                .any(|a| matches!(a.name(), "anchorId" | "editId"))
            {
                return Err(Error::Unrepresentable);
            }
            let key = self.allocate()?.to_string();
            media::set_attribute(frame.props, "id", &key, &mut edits)?;
            if let Some(layer) = layer {
                media::set_attribute(
                    frame.container,
                    "relativeHeight",
                    &layer.to_string(),
                    &mut edits,
                )?;
            }
        }
        self.patch(frame, source, id, &mut edits)?;
        edits.apply_node(p)
    }

    fn patch(
        &mut self,
        frame: &Frame<'_, '_>,
        source: ObjectId,
        id: ObjectId,
        edits: &mut Edits,
    ) -> Result<()> {
        let (old, original) = drawing(self.before, source)?;
        let (new, picture) = drawing(self.after, id)?;
        let class = self.book.class;
        if original.data != picture.data {
            let link = media::attach(self.book, self.output, self.book.main, &picture.data)?;
            let attr = frame
                .blip
                .attribute_node((class.rel(), "embed"))
                .ok_or(Error::Unrepresentable)?;
            edits.replace(attr.range_value(), xml::escape(&link)?);
        }
        if original.crop != picture.crop {
            media::update_crop(class, frame.blip, frame.rect, picture.crop, edits)?;
        }
        if original.alt_text != picture.alt_text {
            media::set_attribute(frame.props, "descr", &picture.alt_text, edits)?;
        }
        if (old.left_emu, old.top_emu) != (new.left_emu, new.top_emu) {
            reposition(class, frame.container, new, edits)?;
        }
        if (old.width_emu, old.height_emu) != (new.width_emu, new.height_emu) {
            resize(class, frame, new, edits)?;
        }
        Ok(())
    }
}

fn reposition(
    class: Conformance,
    holder: Node<'_, '_>,
    new: &Drawing,
    edits: &mut Edits,
) -> Result<()> {
    let wp = class.word_drawing();
    if !holder.has_tag_name((wp, "anchor"))
        || matches!(holder.attribute("locked"), Some("1" | "true"))
    {
        return Err(Error::Unrepresentable);
    }
    if simple(holder)? {
        let n = child(holder, wp, "simplePos")?;
        media::set_attribute(n, "x", &new.left_emu.to_string(), edits)?;
        media::set_attribute(n, "y", &new.top_emu.to_string(), edits)?;
    } else {
        for (axis, value) in [("positionH", new.left_emu), ("positionV", new.top_emu)] {
            let pos = offset(holder, wp, axis)?;
            if i32::try_from(value).is_err() || pos.children().any(|n| !n.is_text()) {
                return Err(Error::Unrepresentable);
            }
            edits.set_inner(pos, value.to_string())?;
        }
    }
    Ok(())
}

fn dimensions(d: &Drawing) -> Result<()> {
    if [d.width_emu, d.height_emu]
        .iter()
        .any(|v| !(1..=27_273_042_316_900).contains(v))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn resize(
    class: Conformance,
    frame: &Frame<'_, '_>,
    new: &Drawing,
    edits: &mut Edits,
) -> Result<()> {
    dimensions(new)?;
    let a = class.drawing();
    let pic = class.picture();
    let picture = frame
        .blip
        .parent_element()
        .and_then(|fill| fill.parent_element())
        .ok_or(Error::Unrepresentable)?;
    let mut sizes = vec![frame.extent];
    if let Some(shape) = one(picture, pic, "spPr")?
        && let Some(transform) = one(shape, a, "xfrm")?
        && let Some(extent) = one(transform, a, "ext")?
    {
        if number::<u64>(extent, "cx")? != frame.placement.width
            || number::<u64>(extent, "cy")? != frame.placement.height
        {
            return Err(Error::Unrepresentable);
        }
        sizes.push(extent);
    }
    for extent in sizes {
        media::set_attribute(extent, "cx", &new.width_emu.to_string(), edits)?;
        media::set_attribute(extent, "cy", &new.height_emu.to_string(), edits)?;
    }
    Ok(())
}

fn new_picture(
    class: Conformance,
    key: u32,
    link: &str,
    layer: Option<u32>,
    d: &Drawing,
    picture: &Picture,
) -> Result<String> {
    dimensions(d)?;
    let (w, wp, a, pic, r) = (
        class.word(),
        class.word_drawing(),
        class.drawing(),
        class.picture(),
        class.rel(),
    );
    let (cx, cy) = (d.width_emu, d.height_emu);
    let (x, y) = (d.left_emu, d.top_emu);
    let link = xml::escape(link)?;
    let alt = xml::escape(&picture.alt_text)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;");
    let crop = media::crop_xml(class, picture.crop);
    let extent = format!(r#"<wp:extent cx="{cx}" cy="{cy}"/>"#);
    let (opening, tag) = if let Some(z) = layer {
        if i32::try_from(x).is_err() || i32::try_from(y).is_err() {
            return Err(Error::Unrepresentable);
        }
        let opening = format!(
            r#"<wp:anchor simplePos="0" relativeHeight="{z}" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>{x}</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>{y}</wp:posOffset></wp:positionV>{extent}<wp:wrapNone/>"#
        );
        (opening, "anchor")
    } else {
        (format!("<wp:inline>{extent}"), "inline")
    };
    Ok(format!(
        r#"<w:p xmlns:w="{w}"><w:r><w:drawing xmlns:wp="{wp}" xmlns:a="{a}" xmlns:pic="{pic}" xmlns:r="{r}">{opening}<wp:docPr id="{key}" name="{key}" descr="{alt}"/><a:graphic><a:graphicData uri="{pic}"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="{key}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{link}"/>{crop}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:{tag}></w:drawing></w:r></w:p>"#
    ))
}
