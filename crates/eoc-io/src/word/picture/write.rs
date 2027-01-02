use std::borrow::Cow;
use std::collections::BTreeSet;

use eoc_model::{Model, ObjectId};

use super::*;
use crate::Parts;
use crate::word::{Inline, equations, order, paragraphs};
use crate::xml::Edits;

mod anchors;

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

fn placement_for<'a>(
    model: &'a Model,
    id: ObjectId,
    drawing: &Drawing,
) -> Result<Cow<'a, PictureLayout>> {
    match model.picture_layout(id)? {
        Some(layout) => Ok(Cow::Borrowed(layout)),
        None => Ok(Cow::Owned(PictureLayout::for_drawing(drawing))),
    }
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
    anchors: BTreeMap<ObjectId, Vec<(ObjectId, usize)>>,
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
        let mut ids = before
            .walk_text()
            .filter(|&id| !matches!(before.object(id), Ok(Object::Table(_))));
        let mut inline = BTreeSet::new();
        let mut remaining = crate::MAX_EXPANDED_BYTES;
        for p in paragraphs(body, w) {
            let objects = crate::word::inline(p, class, fields, &mut remaining)?;
            let single = crate::word::standalone(p, &objects);
            let id = ids.next().ok_or(Error::InvalidPackage)?;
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
                    Inline::Equation(node, value, ..) => {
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
        layout.original = before
            .walk_text()
            .filter(|id| !inline.contains(id))
            .collect();
        layout.plan_anchors(before, after, &mut inline)?;
        layout.target = after
            .walk_text()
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
        let levels = model.picture_layers().map_err(|err| match err {
            eoc_model::ModelError::InvalidLocation => Error::Unrepresentable,
            other => Error::from(other),
        })?;
        for id in model.walk_text() {
            if !matches!(model.object(id)?, Object::Drawing(_)) {
                continue;
            }
            drawing(model, id)?;
            if let Some(&level) = levels.get(&id) {
                let original = self
                    .frames
                    .get(&id)
                    .map(|frame| frame.layer(class))
                    .transpose()?
                    .flatten();
                if original != Some(level) {
                    self.layers.insert(id, level);
                }
            }
        }
        Ok(())
    }

    /// Source blocks without the pictures that stand in a paragraph.
    pub(in crate::word) fn original(&self) -> &[ObjectId] {
        &self.original
    }

    /// Blocks whose inline objects changed.
    pub(in crate::word) fn changed(&self) -> &BTreeSet<ObjectId> {
        &self.changed
    }

    pub(in crate::word) fn repeatable(&self, id: ObjectId) -> bool {
        self.frames.contains_key(&id) || self.equations.contains_key(&id)
    }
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
                    // A display paragraph goes with the last of its equations.
                    let around = equations::around(node);
                    let mut others = items.iter().filter(|other| {
                        let other = layout.equations.get(other).copied();
                        around.is_some() && other.and_then(equations::around) == around
                    });
                    match around {
                        Some(around) if others.clone().all(|id| layout.removed.contains(id)) => {
                            if others.next() == Some(&id) {
                                edits.replace(around.range(), String::new());
                            }
                        }
                        _ => edits.replace(node.range(), String::new()),
                    }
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
                self.patch(frame, id, id, layout.layers.get(&id).copied(), edits)?;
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
            let w = self.book.class.word();
            let picture = self.new_picture(id, layer)?;
            return Ok(format!(r#"<w:p xmlns:w="{w}"><w:r>{picture}</w:r></w:p>"#));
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
        }
        self.patch(frame, source, id, layer, &mut edits)?;
        edits.apply_node(p)
    }

    fn patch(
        &mut self,
        frame: &Frame<'_, '_>,
        source: ObjectId,
        id: ObjectId,
        layer: Option<u32>,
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
        let previous = placement_for(self.before, source, old)?;
        let current = placement_for(self.after, id, new)?;
        placement::update(frame, &previous, &current, new, layer, edits)?;
        dimensions(new)?;
        let transform = transform::Transform::for_object(self.after, id)?;
        transform::update(class, frame, new, transform, edits)
    }
}

fn dimensions(d: &Drawing) -> Result<()> {
    if [d.width_emu, d.height_emu]
        .iter()
        .any(|v| !(1..=placement::MAX_EMU).contains(v))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

impl Writer<'_, '_> {
    fn new_picture(&mut self, id: ObjectId, layer: Option<u32>) -> Result<String> {
        let class = self.book.class;
        let (d, picture) = drawing(self.after, id)?;
        dimensions(d)?;
        let key = self.allocate()?;
        let link = media::attach(self.book, self.output, self.book.main, &picture.data)?;
        let properties = placement_for(self.after, id, d)?;
        let (w, wp, a, pic, r) = (
            class.word(),
            class.word_drawing(),
            class.drawing(),
            class.picture(),
            class.rel(),
        );
        let (cx, cy) = (d.width_emu, d.height_emu);
        let link = xml::escape(&link)?;
        let alt = xml::escape(&picture.alt_text)?
            .replace('\n', "&#10;")
            .replace('\t', "&#9;");
        let crop = media::crop_xml(class, picture.crop);
        let extent = format!(r#"<wp:extent cx="{cx}" cy="{cy}"/>"#);
        let (opening, tag) = placement::opening(&properties, d, layer, &extent)?;
        let transform = transform::Transform::for_object(self.after, id)?.render(d, a);
        Ok(format!(
            r#"<w:drawing xmlns:w="{w}" xmlns:wp="{wp}" xmlns:a="{a}" xmlns:pic="{pic}" xmlns:r="{r}">{opening}<wp:docPr id="{key}" name="{key}" descr="{alt}"/><a:graphic><a:graphicData uri="{pic}"><pic:pic><pic:nvPicPr><pic:cNvPr id="0" name="{key}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{link}"/>{crop}<a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr>{transform}<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:{tag}></w:drawing>"#
        ))
    }
}
