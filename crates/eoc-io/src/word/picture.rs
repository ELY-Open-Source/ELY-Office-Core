mod placement;
mod transform;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{Crop, Drawing, Object, Picture, PictureData, PictureLayout, Shape, WrapMode};
use roxmltree::Node;

use crate::opc::{Opc, picture as media};
use crate::{Conformance, Error, Result, xml};

pub(super) use write::{Layout, Writer};

// ISO/IEC 29500-1 §§20.2 and 20.4. Inline coordinates are relative to the text insertion point.
#[derive(Clone, Copy)]
struct Placement {
    x: i64,
    y: i64,
    width: u64,
    height: u64,
}

#[derive(Clone, Copy)]
pub(super) struct Frame<'a, 'i> {
    pub(super) node: Node<'a, 'i>,
    container: Node<'a, 'i>,
    props: Node<'a, 'i>,
    extent: Node<'a, 'i>,
    blip: Node<'a, 'i>,
    rect: Option<Node<'a, 'i>>,
    transform: transform::Transform,
    placement: Placement,
    crop: Crop,
    alt: &'a str,
    link: &'a str,
}

fn one<'a, 'i>(node: Node<'a, 'i>, ns: &str, tag: &str) -> Result<Option<Node<'a, 'i>>> {
    let mut found = xml::children(node).filter(|n| n.has_tag_name((ns, tag)));
    let first = found.next();
    if found.next().is_some() {
        return Err(Error::Unsupported);
    }
    Ok(first)
}

fn child<'a, 'i>(node: Node<'a, 'i>, ns: &str, tag: &str) -> Result<Node<'a, 'i>> {
    one(node, ns, tag)?.ok_or(Error::Unsupported)
}

fn number<T: std::str::FromStr>(node: Node<'_, '_>, name: &str) -> Result<T> {
    node.attribute(name)
        .and_then(|s| s.trim().parse().ok())
        .ok_or(Error::Unsupported)
}

fn placement(container: Node<'_, '_>, extent: Node<'_, '_>, wp: &str) -> Result<Placement> {
    let (_, (x, y)) = placement::read(container, wp)?;
    let width = number(extent, "cx")?;
    let height = number(extent, "cy")?;
    if !(1..=placement::MAX_EMU).contains(&width) || !(1..=placement::MAX_EMU).contains(&height) {
        return Err(Error::Unsupported);
    }
    Ok(Placement {
        x,
        y,
        width,
        height,
    })
}

impl<'a, 'i> Frame<'a, 'i> {
    fn parse(node: Node<'a, 'i>, class: Conformance) -> Result<Self> {
        let (wp, a, pic, rel) = (
            class.word_drawing(),
            class.drawing(),
            class.picture(),
            class.rel(),
        );
        let container = match (one(node, wp, "inline")?, one(node, wp, "anchor")?) {
            (Some(n), None) | (None, Some(n)) => n,
            _ => return Err(Error::Unsupported),
        };
        let props = child(container, wp, "docPr")?;
        number::<u32>(props, "id")?;
        let extent = child(container, wp, "extent")?;
        let graphic = child(container, a, "graphic")?;
        let data = child(graphic, a, "graphicData")?;
        if data.attribute("uri").is_some_and(|value| value != pic) {
            return Err(Error::Unsupported);
        }
        let picture = child(data, pic, "pic")?;
        let fill = child(picture, pic, "blipFill")?;
        let blip = child(fill, a, "blip")?;
        let link = blip
            .attribute((rel, "embed"))
            .filter(|s| !s.is_empty())
            .ok_or(Error::Unsupported)?;
        if blip.has_attribute((rel, "link"))
            || node.descendants().any(|n| {
                super::wrapper(n)
                    || (n != blip
                        && n.attributes().any(|attr| {
                            attr.namespace() == Some(rel) && matches!(attr.name(), "embed" | "link")
                        }))
            })
        {
            return Err(Error::Unsupported);
        }
        let rect = one(fill, a, "srcRect")?;
        let local = one(picture, pic, "nvPicPr")?
            .map(|nv| one(nv, pic, "cNvPr"))
            .transpose()?
            .flatten();
        let alt = props
            .attribute("descr")
            .or_else(|| local.and_then(|n| n.attribute("descr")))
            .or_else(|| props.attribute("title"))
            .or_else(|| local.and_then(|n| n.attribute("title")))
            .unwrap_or_default();
        Ok(Self {
            node,
            container,
            props,
            extent,
            blip,
            rect,
            transform: transform::read(picture, class)?,
            placement: placement(container, extent, wp)?,
            crop: media::crop(rect)?,
            alt,
            link,
        })
    }

    pub(super) fn layout(&self, class: Conformance) -> Result<PictureLayout> {
        placement::read(self.container, class.word_drawing()).map(|(layout, _)| layout)
    }

    pub(super) fn style(&self) -> Option<eoc_model::DrawingStyle> {
        self.transform.style()
    }

    pub(super) fn layer(&self, class: Conformance) -> Result<Option<u32>> {
        self.container
            .has_tag_name((class.word_drawing(), "anchor"))
            .then(|| number(self.container, "relativeHeight"))
            .transpose()
    }

    pub(super) fn read(
        &self,
        book: &Opc<'_>,
        cache: &mut Images<'a>,
        remaining: &mut usize,
    ) -> Result<Object> {
        let data = match cache.used.get(self.link) {
            Some(data) => data.clone(),
            None => {
                let data = match cache.decoded.remove(self.link) {
                    Some(data) => data,
                    None => media::read(book, book.main, self.link)?,
                };
                *remaining = remaining
                    .checked_sub(data.bytes().len())
                    .ok_or(Error::Limit)?;
                cache.used.insert(self.link, data.clone());
                data
            }
        };
        *remaining = remaining
            .checked_sub(self.alt.len() + size_of::<Object>())
            .ok_or(Error::Limit)?;
        Ok(Object::Drawing(Drawing {
            left_emu: self.placement.x,
            top_emu: self.placement.y,
            width_emu: self.placement.width,
            height_emu: self.placement.height,
            shape: Shape::Picture(Picture {
                data,
                crop: self.crop,
                alt_text: self.alt.into(),
            }),
        }))
    }
}

#[derive(Default)]
pub(super) struct Images<'a> {
    used: BTreeMap<&'a str, PictureData>,
    decoded: BTreeMap<&'a str, PictureData>,
}

impl<'a> Images<'a> {
    /// Decode every picture of a body that is read as a whole.
    pub(super) fn of(book: &Opc<'_>, body: Node<'a, '_>) -> Result<Self> {
        let blip = (book.class.drawing(), "blip");
        let links: BTreeSet<_> = body
            .descendants()
            .filter(|n| n.has_tag_name(blip))
            .filter_map(|n| n.attribute((book.class.rel(), "embed")))
            .collect();
        Ok(Self {
            used: BTreeMap::new(),
            decoded: media::read_all(book, book.main, links)?,
        })
    }
}

pub(super) fn byte_at(segments: &[super::Segment<'_, '_>], node: Node<'_, '_>) -> usize {
    let start = node.range().start;
    let count = segments.partition_point(|s| s.node.range().end <= start);
    segments[..count].last().map_or(0, |s| s.bytes.end)
}

pub(super) fn frames<'a, 'i>(
    p: Node<'a, 'i>,
    class: Conformance,
    fields: &[Range<usize>],
) -> Result<Vec<Frame<'a, 'i>>> {
    let w = class.word();
    let mut frames = Vec::new();
    for node in p
        .descendants()
        .filter(|n| n.has_tag_name((w, "drawing")) && xml::selected(*n))
    {
        let field = fields.partition_point(|span| span.end <= node.range().start);
        if fields
            .get(field)
            .is_some_and(|span| span.start < node.range().end)
            || !node
                .parent_element()
                .is_some_and(|r| r.has_tag_name((w, "r")))
            || node.ancestors().any(super::wrapper)
            || node.ancestors().skip(2).take_while(|n| *n != p).any(|n| {
                n.tag_name().namespace() != Some(w)
                    || !matches!(
                        n.tag_name().name(),
                        "hyperlink"
                            | "sdt"
                            | "sdtContent"
                            | "smartTag"
                            | "customXml"
                            | "dir"
                            | "bdo"
                    )
            })
        {
            continue;
        }
        match Frame::parse(node, class) {
            Ok(frame) => frames.push(frame),
            // Unresolved drawings stay in the source and receive the paragraph's preservation diagnostic.
            Err(Error::Unsupported) => {}
            Err(other) => return Err(other),
        }
    }
    Ok(frames)
}

fn bare_run(p: Node<'_, '_>, run: Node<'_, '_>) -> bool {
    run.parent_element() == Some(p)
        && p.attributes().len() == 0
        && run.attributes().len() == 0
        && p.children().all(|n| n == run || super::whitespace(n))
}

pub(super) fn standalone(p: Node<'_, '_>, frames: &[Frame<'_, '_>]) -> bool {
    let [frame] = frames else { return false };
    let Some(run) = frame.node.parent_element() else {
        return false;
    };
    bare_run(p, run)
        && run
            .children()
            .all(|n| n == frame.node || super::whitespace(n))
}

#[cfg(test)]
mod tests;
