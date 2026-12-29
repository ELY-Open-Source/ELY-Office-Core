mod write;

use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{Crop, Drawing, Object, Picture, PictureData, Shape};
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

fn offset<'a, 'i>(anchor: Node<'a, 'i>, wp: &str, axis: &str) -> Result<Node<'a, 'i>> {
    let position = child(anchor, wp, axis)?;
    if one(position, wp, "align")?.is_some() {
        return Err(Error::Unsupported);
    }
    child(position, wp, "posOffset")
}

fn simple(anchor: Node<'_, '_>) -> Result<bool> {
    match anchor.attribute("simplePos") {
        Some("1" | "true" | "on") => Ok(true),
        None | Some("0" | "false" | "off") => Ok(false),
        _ => Err(Error::Unsupported),
    }
}

fn placement(container: Node<'_, '_>, extent: Node<'_, '_>, wp: &str) -> Result<Placement> {
    let (x, y) = if container.has_tag_name((wp, "inline")) {
        (0, 0)
    } else if simple(container)? {
        let pos = child(container, wp, "simplePos")?;
        (number(pos, "x")?, number(pos, "y")?)
    } else {
        let position = |axis| -> Result<i64> {
            let n = offset(container, wp, axis)?;
            n.text()
                .and_then(|s| s.trim().parse::<i32>().ok())
                .map(i64::from)
                .ok_or(Error::Unsupported)
        };
        (position("positionH")?, position("positionV")?)
    };
    let width = number(extent, "cx")?;
    let height = number(extent, "cy")?;
    if width == 0 || height == 0 {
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
            placement: placement(container, extent, wp)?,
            crop: media::crop(rect)?,
            alt,
            link,
        })
    }

    pub(super) fn read(
        &self,
        book: &Opc<'_>,
        cache: &mut BTreeMap<&'a str, PictureData>,
        remaining: &mut usize,
    ) -> Result<Object> {
        let data = match cache.get(self.link) {
            Some(data) => data.clone(),
            None => {
                let data = media::read(book, book.main, self.link)?;
                *remaining = remaining
                    .checked_sub(data.bytes().len())
                    .ok_or(Error::Limit)?;
                cache.insert(self.link, data.clone());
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
