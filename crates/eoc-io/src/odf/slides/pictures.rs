use std::collections::BTreeSet;

use eoc_model::{Drawing, Model, Object, ObjectId, Shape, SlideId};
use roxmltree::Node;

use super::objects;
use super::{DR3D, DRAW, anchors, append, boxes, text_box, text_frame, units, update, write_boxes};
use crate::odf::picture::Writer;
use crate::slides::order::{self, Layer, Layers};
use crate::xml::Edits;
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Result, textbox};

#[cfg(test)]
mod tests;

type Slot<'a, 'i> = (Node<'a, 'i>, Node<'a, 'i>);

fn drawing(model: &Model, id: ObjectId) -> Result<&Drawing> {
    let Object::Drawing(drawing) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    Ok(drawing)
}

fn slots<'a, 'i>(
    page: Node<'a, 'i>,
    before: &Model,
    ids: &[ObjectId],
    writer: &mut Writer<'_, '_>,
) -> Result<Vec<Slot<'a, 'i>>> {
    let mut frames = Vec::with_capacity(ids.len());
    for frame in page
        .children()
        .map(super::linked_frame)
        .filter(|n| n.has_tag_name((DRAW, "frame")))
    {
        let container = if let Some(text) = text_box(frame) {
            text
        } else if let Some(image) = writer.source(frame)? {
            let id = *ids.get(frames.len()).ok_or(Error::Unrepresentable)?;
            if drawing(before, id)? != &image {
                return Err(Error::Unrepresentable);
            }
            frame
                .children()
                .find(|n| n.has_tag_name((DRAW, "image")))
                .ok_or(Error::Unrepresentable)?
        } else {
            continue;
        };
        frames.push((frame, container));
    }
    if frames.len() != ids.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(frames)
}

fn insert(
    after: &Model,
    id: ObjectId,
    writer: &mut Writer<'_, '_>,
    z: Option<u64>,
) -> Result<String> {
    let drawing = drawing(after, id)?;
    match &drawing.shape {
        Shape::Picture(_) => writer.insert(drawing, false, z),
        Shape::TextBox(_) => {
            let (bounds, value) = textbox(after, id)?;
            let attrs = z
                .map(|n| format!(r#" draw:z-index="{n}""#))
                .unwrap_or_default();
            text_frame(bounds, value, &attrs)
        }
        _ => Err(Error::Unrepresentable),
    }
}

struct Pages<'a> {
    before: &'a Model,
    after: &'a Model,
    anchors: Option<anchors::References>,
    remaining: usize,
}

pub(in crate::odf) fn new_frames(
    model: &Model,
    page: SlideId,
    writer: &mut Writer<'_, '_>,
) -> Result<String> {
    let mut xml = String::new();
    let ids = model
        .page_objects()?
        .remove(&page)
        .ok_or(Error::InvalidSlideIndex)?;
    let roots = order::roots(model, &ids)?;
    if objects::complex(None, model, roots.iter().copied())? {
        return objects::native::new(model, &roots, writer);
    }
    for id in roots {
        let value = insert(model, id, writer, None)?;
        if value.len() > MAX_EXPANDED_BYTES.saturating_sub(xml.len()) {
            return Err(Error::Limit);
        }
        xml.push_str(&value);
    }
    Ok(xml)
}

pub(in crate::odf) fn duplicate_frames(
    page: Node<'_, '_>,
    before: &Model,
    source: SlideId,
    after: &Model,
    dest: SlideId,
    edits: &mut Edits,
    writer: &mut Writer<'_, '_>,
) -> Result<()> {
    let old = before
        .page_objects()?
        .remove(&source)
        .ok_or(Error::InvalidSlideIndex)?;
    let current = after
        .page_objects()?
        .remove(&dest)
        .ok_or(Error::InvalidSlideIndex)?;
    let old = order::roots(before, &old)?;
    let current = order::roots(after, &current)?;
    if objects::complex(Some(page), before, old.iter().copied())?
        || objects::complex(None, after, current.iter().copied())?
    {
        return objects::native::write(
            page,
            (before, &old),
            (after, &current),
            writer,
            edits,
            &mut anchors::References::read(page)?,
            true,
        );
    }
    let positions: std::collections::BTreeMap<_, _> = old.iter().copied().zip(0..).collect();
    let mut used = BTreeSet::new();
    let mut layers = Vec::new();
    let mut structural = false;
    for id in current {
        let source = after
            .copy_source(id)
            .and_then(|src| positions.get(&src).copied());
        let copy = source.is_some_and(|i| !used.insert(i));
        structural |= copy || source != Some(layers.len());
        layers.push(Layer { id, source, copy });
    }
    structural |= layers.len() != old.len();
    let mut pages = Pages {
        before,
        after,
        anchors: structural
            .then(|| anchors::References::read(page))
            .transpose()?,
        remaining: MAX_EXPANDED_BYTES,
    };
    pages.mixed(page, &old, &layers, writer, edits)
}

impl Pages<'_> {
    fn edit(
        &mut self,
        (frame, content): Slot<'_, '_>,
        original: ObjectId,
        layer: &Layer,
        writer: &mut Writer<'_, '_>,
        local: &mut Edits,
    ) -> Result<()> {
        if layer.copy {
            self.anchors
                .as_mut()
                .ok_or(Error::Unrepresentable)?
                .copy(frame, local)?;
        }
        let old = drawing(self.before, original)?;
        let new = drawing(self.after, layer.id)?;
        objects::patch_bounds(frame, old, new, local)?;
        match (&old.shape, &new.shape) {
            (Shape::Picture(_), Shape::Picture(_)) => {
                if layer.copy {
                    writer.copy(frame)?;
                }
                if old != new {
                    writer.update(frame, old, new, local)?;
                }
            }
            (Shape::TextBox(_), Shape::TextBox(_)) => {
                let (_, old) = textbox(self.before, original)?;
                let (_, value) = textbox(self.after, layer.id)?;
                if old != value {
                    update(frame, content, old, value, local)?;
                }
            }
            _ => return Err(Error::Unrepresentable),
        }
        Ok(())
    }

    fn mixed(
        &mut self,
        page: Node<'_, '_>,
        ids: &[ObjectId],
        layers: &[Layer],
        writer: &mut Writer<'_, '_>,
        edits: &mut Edits,
    ) -> Result<()> {
        let frames = slots(page, self.before, ids, writer)?;
        let mut deleted = (0..frames.len()).collect::<BTreeSet<_>>();
        let mut structural = false;
        for (slot, layer) in layers.iter().enumerate() {
            if let Some(index) = layer.source
                && !layer.copy
            {
                deleted.remove(&index);
            }
            structural |= layer.copy || layer.source != Some(slot);
        }
        structural |= !deleted.is_empty();
        if !structural {
            for ((&frame, &id), layer) in frames.iter().zip(ids).zip(layers) {
                self.edit(frame, id, layer, writer, edits)?;
            }
            return Ok(());
        }
        let anchors = self.anchors.as_ref().ok_or(Error::Unrepresentable)?;
        let z = anchors.check_layers(
            page,
            &frames,
            &deleted,
            layers.iter().map(|layer| (layer.source, layer.copy)),
        )?;
        let objects = || {
            page.children().filter(|n| {
                (n.tag_name().namespace() == Some(DRAW) && !n.has_tag_name((DRAW, "layer-set")))
                    || n.has_tag_name((DR3D, "scene"))
            })
        };
        if objects().count() != frames.len()
            && objects().any(|n| n.has_attribute((DRAW, "z-index")))
            && (!z.is_empty()
                || layers
                    .iter()
                    .any(|layer| layer.source.is_none() || layer.copy))
        {
            return Err(Error::Unrepresentable);
        }
        for &index in &deleted {
            let (frame, content) = frames[index];
            if content.has_tag_name((DRAW, "image")) {
                writer.remove(frame)?;
            }
            edits.replace(frame.range(), String::new());
        }
        let mut targets = frames
            .iter()
            .enumerate()
            .filter(|(i, _)| !deleted.contains(i))
            .map(|(_, (f, _))| f.range())
            .peekable();
        let mut tail = String::new();
        for (slot, layer) in layers.iter().enumerate() {
            let fragment = if let Some(index) = layer.source {
                let (frame, content) = frames[index];
                let mut local = Edits::default();
                self.edit((frame, content), ids[index], layer, writer, &mut local)?;
                if !z.is_empty() && z[slot] != z[index] {
                    let attr = frame
                        .attribute_node((DRAW, "z-index"))
                        .ok_or(Error::Unrepresentable)?;
                    local.replace(attr.range_value(), z[slot].to_string());
                }
                local.apply_node(frame)?
            } else {
                insert(self.after, layer.id, writer, z.get(slot).copied())?
            };
            self.remaining = self
                .remaining
                .checked_sub(fragment.len())
                .ok_or(Error::Limit)?;
            if layer.copy || layer.source.is_none() {
                if let Some(next) = targets.peek() {
                    edits.replace(next.start..next.start, fragment);
                } else {
                    tail.try_reserve(fragment.len()).map_err(|_| Error::Limit)?;
                    tail.push_str(&fragment);
                }
            } else {
                let target = targets.next().ok_or(Error::Unrepresentable)?;
                if fragment != page.document().input_text()[target.clone()] {
                    edits.replace(target, fragment);
                }
            }
        }
        if targets.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        if !tail.is_empty() {
            append(page, tail, edits)?;
        }
        Ok(())
    }

    fn text(
        &mut self,
        page: Node<'_, '_>,
        mut ids: &[ObjectId],
        layers: &[Layer],
        edits: &mut Edits,
    ) -> Result<()> {
        let frames: Vec<_> = boxes(page).collect();
        let current: Vec<_> = layers.iter().map(|layer| layer.id).collect();
        let mut pending = current.as_slice();
        let order = order::page(
            frames.len(),
            &mut ids,
            &mut pending,
            self.before,
            self.after,
        )?;
        if !ids.is_empty() || !pending.is_empty() {
            return Err(Error::Unrepresentable);
        }
        write_boxes(
            page,
            &frames,
            &order,
            &mut self.anchors,
            &mut self.remaining,
            edits,
        )
    }
}

pub(in crate::odf) fn write(
    body: Node<'_, '_>,
    before: &Model,
    after: &Model,
    edits: &mut Edits,
    writer: &mut Writer<'_, '_>,
) -> Result<()> {
    let layers = Layers::new(before, after)?;
    let (ordered, removed) = order::by_source(before, after)?;
    let mut pages = Pages {
        before,
        after,
        anchors: (before.order() != ordered.as_ref())
            .then(|| anchors::References::read(body))
            .transpose()?,
        remaining: MAX_EXPANDED_BYTES,
    };
    let mut count = 0;
    for (index, page) in units(body, DocumentApp::Show).enumerate() {
        count += 1;
        if removed.contains(&index) {
            continue;
        }
        let ids = layers.entries(index)?;
        let current = layers.layers(index)?;
        if objects::complex(Some(page), before, ids.iter().copied())?
            || objects::complex(None, after, current.iter().map(|layer| layer.id))?
        {
            if pages.anchors.is_none() {
                pages.anchors = Some(anchors::References::read(body)?);
            }
            let roots = current.iter().map(|layer| layer.id).collect::<Vec<_>>();
            let references = pages.anchors.as_mut().ok_or(Error::Unrepresentable)?;
            objects::native::write(
                page,
                (before, ids),
                (after, &roots),
                writer,
                edits,
                references,
                false,
            )?;
            continue;
        }
        let mut mixed = current.iter().any(|layer| layer.source.is_none());
        for layer in current {
            if let Some(previous) = layer.source {
                let old = drawing(before, ids[previous])?;
                let new = drawing(after, layer.id)?;
                mixed |= (old.left_emu, old.top_emu, old.width_emu, old.height_emu)
                    != (new.left_emu, new.top_emu, new.width_emu, new.height_emu);
            }
        }
        for &id in ids {
            mixed |= matches!(drawing(before, id)?.shape, Shape::Picture(_));
        }
        if mixed {
            pages.mixed(page, ids, current, writer, edits)?;
        } else {
            pages.text(page, ids, current, edits)?;
        }
    }
    if count != before.slides().len() {
        return Err(Error::InvalidSlideIndex);
    }
    Ok(())
}
