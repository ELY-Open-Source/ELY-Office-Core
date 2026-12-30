use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{Crop, Drawing, Model, Object, ObjectId, Picture, PictureData, Shape};
use roxmltree::Node;

use super::{
    MC, bounds, child, order::Layer, required, shapes, text, textbox, update, valid_bounds,
};
use crate::opc::{Opc, picture};
use crate::xml::{self, Edits, escape};
use crate::{Bounds, Conformance, Error, Parts, Result};

#[cfg(test)]
mod tests;

pub(super) fn is_picture(model: &Model, id: ObjectId) -> bool {
    matches!(
        model.object(id),
        Ok(Object::Drawing(Drawing {
            shape: Shape::Picture(_),
            ..
        }))
    )
}

fn drawing(model: &Model, id: ObjectId) -> Result<(Bounds, &Picture)> {
    let Object::Drawing(object) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    let Shape::Picture(image) = &object.shape else {
        return Err(Error::Unrepresentable);
    };
    let position = (
        object.left_emu,
        object.top_emu,
        object.width_emu,
        object.height_emu,
    );
    if !valid_bounds(position) || model.object_style(id)?.is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok((position, image))
}

struct Source<'a, 'i> {
    props: Node<'a, 'i>,
    blip: Node<'a, 'i>,
    rect: Option<Node<'a, 'i>>,
    crop: Crop,
    position: Bounds,
    embed: &'a str,
}

impl<'a, 'i> Source<'a, 'i> {
    fn parse(book: &Opc<'_>, path: &str, shape: Node<'a, 'i>) -> Result<Option<Self>> {
        let class = book.class;
        let p = class.presentation();
        let a = class.drawing();
        let poster = super::media::poster(shape, class);
        if !shape.has_tag_name((p, "pic"))
            || shape.ancestors().chain(shape.descendants()).any(|n| {
                n.has_tag_name((MC, "AlternateContent"))
                    || (!poster
                        && matches!(
                            n.tag_name().name(),
                            "audioCd"
                                | "wavAudioFile"
                                | "audioFile"
                                | "videoFile"
                                | "quickTimeFile"
                                | "media"
                        ))
            })
        {
            return Ok(None);
        }
        let Some(nv) = child(shape, p, "nvPicPr")? else {
            return Ok(None);
        };
        let Some(props) = child(nv, p, "cNvPr")? else {
            return Ok(None);
        };
        if props
            .attribute("id")
            .is_none_or(|id| id.trim().parse::<u32>().is_err())
        {
            return Ok(None);
        }
        let Some(fill) = child(shape, p, "blipFill")? else {
            return Ok(None);
        };
        let Some(blip) = child(fill, a, "blip")? else {
            return Ok(None);
        };
        let Some(embed) = picture::single_embed(if poster { fill } else { shape }, blip, class)
        else {
            return Ok(None);
        };
        if child(fill, a, "tile")?.is_some()
            || book
                .links
                .get(path)
                .and_then(|m| m.get(embed))
                .is_some_and(|l| l.external)
            || child(shape, p, "spPr")?.is_none()
        {
            return Ok(None);
        }
        let Some(position) = bounds(shape, class)? else {
            return Ok(None);
        };
        let rect = child(fill, a, "srcRect")?;
        let crop = match picture::crop(rect) {
            Ok(crop) => crop,
            Err(Error::Unsupported) => return Ok(None),
            Err(err) => return Err(err),
        };
        let bytes = picture::original(book, path, embed)?;
        if eoc_render::ImageFormat::detect(bytes).is_err() {
            return Ok(None);
        }
        Ok(Some(Self {
            props,
            blip,
            rect,
            crop,
            position,
            embed,
        }))
    }

    fn alt_text(&self) -> &'a str {
        self.props
            .attribute("descr")
            .or_else(|| self.props.attribute("title"))
            .unwrap_or_default()
    }
}

pub(super) fn read(
    book: &Opc<'_>,
    path: &str,
    shape: Node<'_, '_>,
    model: &mut Model,
    remaining: &mut usize,
    cache: &mut BTreeMap<String, PictureData>,
) -> Result<Option<ObjectId>> {
    let Some(source) = Source::parse(book, path, shape)? else {
        return Ok(None);
    };
    let name = book.related(path, source.embed, "image")?;
    let data = if let Some(data) = cache.get(&name) {
        data.clone()
    } else {
        let data = picture::read(book, path, source.embed)?;
        *remaining = remaining
            .checked_sub(data.bytes().len())
            .ok_or(Error::Limit)?;
        cache.insert(name, data.clone());
        data
    };
    *remaining = remaining
        .checked_sub(size_of::<Object>() + source.alt_text().len())
        .ok_or(Error::Limit)?;
    let (left_emu, top_emu, width_emu, height_emu) = source.position;
    let id = model.insert(Object::Drawing(Drawing {
        left_emu,
        top_emu,
        width_emu,
        height_emu,
        shape: Shape::Picture(Picture {
            data,
            crop: source.crop,
            alt_text: source.alt_text().into(),
        }),
    }))?;
    Ok(Some(id))
}

fn create(
    class: Conformance,
    position: Bounds,
    image: &Picture,
    id: u32,
    link: &str,
) -> Result<String> {
    let p = class.presentation();
    let a = class.drawing();
    let r = class.rel();
    let (x, y, cx, cy) = position;
    let alt = escape(&image.alt_text)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;");
    let crop = picture::crop_xml(class, image.crop);
    Ok(format!(
        r#"<p:pic xmlns:p="{p}" xmlns:a="{a}" xmlns:r="{r}">
<p:nvPicPr><p:cNvPr id="{id}" name="{id}" descr="{alt}"/><p:cNvPicPr/><p:nvPr/></p:nvPicPr>
<p:blipFill><a:blip r:embed="{link}"/>{crop}<a:stretch><a:fillRect/></a:stretch></p:blipFill>
<p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm>
<a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic>"#
    ))
}

type Slot<'a, 'i> = (Node<'a, 'i>, Node<'a, 'i>);

pub(super) struct Page<'a, 'i> {
    pub(super) book: &'a Opc<'i>,
    pub(super) path: &'a str,
    pub(super) source: Option<&'a str>,
    pub(super) slide: Node<'a, 'i>,
    pub(super) before: &'a Model,
    pub(super) after: &'a Model,
    pub(super) ids: &'a [ObjectId],
    pub(super) target: &'a [Layer],
}

impl<'a, 'i> Page<'a, 'i> {
    pub(super) fn from(&self) -> &str {
        self.source.unwrap_or(self.path)
    }

    pub(super) fn slot(&self, shape: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
        let p = self.book.class.presentation();
        if shape.has_tag_name((p, "sp"))
            && let Some(body) = child(shape, p, "txBody")?
        {
            return Ok(Some(body));
        }
        if super::art::slot(shape, self.book.class)?
            || shape.has_tag_name((p, "graphicFrame"))
                && super::structured::supported(self.book, self.from(), shape)?
        {
            return Ok(Some(shape));
        }
        Ok(Source::parse(self.book, self.from(), shape)?.map(|source| source.blip))
    }

    fn slots(&self) -> Result<Vec<Slot<'a, 'i>>> {
        let mut slots = Vec::new();
        for shape in xml::children(self.slide).filter(Node::is_element) {
            if let Some(body) = self.slot(shape)? {
                slots.push((shape, body));
            }
        }
        if slots.len() != self.ids.len() {
            return Err(Error::Unrepresentable);
        }
        Ok(slots)
    }

    fn patch_picture(
        &self,
        shape: Node<'_, '_>,
        original: ObjectId,
        current: ObjectId,
        out: &mut Parts,
        edits: &mut Edits,
    ) -> Result<()> {
        let source = Source::parse(self.book, self.from(), shape)?.ok_or(Error::Unrepresentable)?;
        let (position, old) = drawing(self.before, original)?;
        let (new_position, image) = drawing(self.after, current)?;
        if position != source.position
            || source.crop != old.crop
            || source.alt_text() != old.alt_text
            || picture::original(self.book, self.from(), source.embed)? != old.data.bytes()
        {
            return Err(Error::Unrepresentable);
        }
        if old.data != image.data {
            let link = picture::attach(self.book, out, self.path, &image.data)?;
            let attr = source
                .blip
                .attribute_node((self.book.class.rel(), "embed"))
                .ok_or(Error::Unrepresentable)?;
            edits.replace(attr.range_value(), link);
        }
        if old.crop != image.crop {
            picture::update_crop(self.book.class, source.blip, source.rect, image.crop, edits)?;
        }
        if old.alt_text != image.alt_text {
            picture::set_attribute(source.props, "descr", &image.alt_text, edits)?;
        }
        if position != new_position {
            let class = self.book.class;
            let props = required(shape, class.presentation(), "spPr")?;
            let transform = required(props, class.drawing(), "xfrm")?;
            let offset = required(transform, class.drawing(), "off")?;
            let extent = required(transform, class.drawing(), "ext")?;
            for (node, field, old, new) in [
                (offset, "x", position.0, new_position.0),
                (offset, "y", position.1, new_position.1),
                (extent, "cx", position.2 as i64, new_position.2 as i64),
                (extent, "cy", position.3 as i64, new_position.3 as i64),
            ] {
                if old != new {
                    picture::set_attribute(node, field, &new.to_string(), edits)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn fragment(
        &self,
        layer: &Layer,
        slots: &[Slot<'_, '_>],
        free: &mut impl Iterator<Item = u32>,
        out: &mut Parts,
    ) -> Result<String> {
        let class = self.book.class;
        let Some(index) = layer.source else {
            let id = free.next().ok_or(Error::Limit)?;
            if matches!(
                self.after.object(layer.id)?,
                Object::Chart(_) | Object::Table(_)
            ) {
                return super::structured::create(
                    self.book, self.path, self.after, layer.id, id, out,
                );
            }
            if !is_picture(self.after, layer.id) {
                return super::new_box(class, self.after, layer.id, id);
            }
            let (position, image) = drawing(self.after, layer.id)?;
            let link = picture::attach(self.book, out, self.path, &image.data)?;
            return create(class, position, image, id, &link);
        };
        let original = self.ids[index];
        let (shape, body) = slots[index];
        if shape.has_tag_name((class.presentation(), "graphicFrame")) {
            if layer.copy {
                return Err(Error::Unrepresentable);
            }
            if let Some(from) = self.source {
                return super::structured::duplicate(
                    self.book,
                    (from, self.path),
                    shape,
                    self.before,
                    original,
                    self.after,
                    layer.id,
                    out,
                );
            }
            return super::structured::write(
                self.book,
                self.path,
                shape,
                self.before,
                original,
                self.after,
                layer.id,
                out,
            );
        }
        let mut edits = Edits::default();
        if layer.copy {
            shapes::copy(shape, class, free.next().ok_or(Error::Limit)?, &mut edits)?;
            for (_, _, link) in shapes::links(shape, class) {
                self.book.check_copy_link(self.from(), link)?;
            }
            if self.before.slide_media(original)?.is_some() {
                super::media::detach_copy(shape, class, &mut edits)
                    .inspect_err(|code| eprintln!("stage=media_copy_detach code={code:?}"))?;
            }
        }
        if shape.has_tag_name((class.presentation(), "pic")) {
            self.patch_picture(shape, original, layer.id, out, &mut edits)?;
        } else {
            let (position, old) = textbox(self.before, original)?;
            let (new_position, value) = textbox(self.after, layer.id)?;
            if position != new_position {
                super::place(shape, class, new_position, &mut edits)?;
            }
            if text(body, class.drawing())? != old {
                return Err(Error::Unrepresentable);
            }
            if old != value {
                update(body, class, self.after, layer.id, value, &mut edits)?;
            }
        }
        edits.apply_node(shape)
    }

    fn changed(&self, old: ObjectId, new: ObjectId) -> Result<bool> {
        if matches!(
            self.before.object(old)?,
            Object::Chart(_) | Object::Table(_)
        ) {
            return Ok(self.source.is_some()
                || super::structured::changed(self.before, old, self.after, new)?);
        }
        Ok(self.before.object(old)? != self.after.object(new)?)
    }

    pub(super) fn write(&self, out: &mut Parts, remaining: &mut usize) -> Result<()> {
        if super::art::write(self, out, remaining)? {
            return Ok(());
        }
        let mut changed = self.ids.len() != self.target.len() || self.source.is_some();
        if !changed {
            for (&id, item) in self.ids.iter().zip(self.target) {
                if id != item.id || self.changed(id, item.id)? {
                    changed = true;
                    break;
                }
            }
        }
        if !changed {
            return Ok(());
        }
        let slots = self.slots()?;
        let mut removed: BTreeSet<_> = (0..slots.len()).collect();
        for layer in self.target.iter().filter(|item| !item.copy) {
            if let Some(index) = layer.source {
                removed.remove(&index);
            }
        }
        let structural = !removed.is_empty()
            || self
                .target
                .iter()
                .enumerate()
                .any(|(i, layer)| layer.copy || layer.source != Some(i));
        let class = self.book.class;
        let used = shapes::check_slots(self.slide, &slots, &removed, structural, class)?;
        let mut free = (1..=u32::MAX).filter(|id| !used.contains(id));
        let mut edits = Edits::default();
        for &index in &removed {
            edits.replace(slots[index].0.range(), String::new());
        }
        let mut targets = slots
            .iter()
            .enumerate()
            .filter(|(i, _)| !removed.contains(i))
            .map(|(_, (shape, _))| shape.range())
            .peekable();
        let source = self.slide.document().input_text();
        for layer in self.target {
            let insert = layer.copy || layer.source.is_none();
            let target = if insert {
                targets.peek().map(|span| span.start..span.start)
            } else {
                Some(targets.next().ok_or(Error::Unrepresentable)?)
            };
            if let Some(index) = layer.source
                && target.as_ref() == Some(&slots[index].0.range())
                && !self.changed(self.ids[index], layer.id)?
            {
                continue;
            }
            let fragment = self.fragment(layer, &slots, &mut free, out)?;
            *remaining = remaining.checked_sub(fragment.len()).ok_or(Error::Limit)?;
            if let Some(span) = target {
                edits.replace(span, fragment);
            } else if let Some(ext) = child(self.slide, class.presentation(), "extLst")? {
                let pos = ext.range().start;
                edits.replace(pos..pos, fragment);
            } else {
                edits.append(self.slide, fragment)?;
            }
        }
        if targets.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        let written = edits.apply(source)?;
        if written != source {
            out.set(self.path, written)?;
        }
        Ok(())
    }
}
