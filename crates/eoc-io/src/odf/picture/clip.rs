use std::collections::BTreeSet;

use eoc_model::{Crop, Drawing, PictureData, Shape};
use roxmltree::Node;

use super::{DRAW, GraphicStyles, OFFICE, PRESENTATION, placement::Attributes, slides};
use crate::odf::{STYLE, text::FO};
use crate::xml::{Edits, escape};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

pub(super) fn style_key<'a>(frame: Node<'a, '_>) -> (&'static str, &'a str) {
    if let Some(name) = frame.attribute((PRESENTATION, "style-name")) {
        ("presentation", name)
    } else {
        (
            "graphic",
            frame.attribute((DRAW, "style-name")).unwrap_or(""),
        )
    }
}

pub(super) fn properties<'a, 'i>(style: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut values = style
        .children()
        .filter(|n| n.has_tag_name((STYLE, "graphic-properties")));
    let first = values.next();
    if values.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(first)
}

fn inherited<'a>(graphics: &GraphicStyles<'a, '_>, family: &str, name: &str) -> Result<&'a str> {
    let mut name = name;
    let mut seen = BTreeSet::new();
    loop {
        let Some(style) = graphics.get(&(family, name)) else {
            return if name.is_empty() {
                Ok("auto")
            } else {
                Err(Error::Unrepresentable)
            };
        };
        let style = style.ok_or(Error::Unrepresentable)?;
        if !seen.insert(name) {
            return Err(Error::Unrepresentable);
        }
        if let Some(clip) = properties(style)?.and_then(|n| n.attribute((FO, "clip"))) {
            return Ok(clip.trim());
        }
        if name.is_empty() {
            return Ok("auto");
        }
        name = style.attribute((STYLE, "parent-style-name")).unwrap_or("");
    }
}

/// How many EMU one pixel has across and down, as a fraction. Pictures without a density have 96
/// pixels to the inch.
fn density(data: &[u8]) -> Option<[(u64, u64); 2]> {
    const METRE: u64 = 36_000_000;
    let pair =
        |unit, x: u32, y: u32| (x > 0 && y > 0).then(|| [(unit, x.into()), (unit, y.into())]);
    if let Some(mut rest) = data.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        loop {
            let len = u32::from_be_bytes(*rest.split_off(..4)?.first_chunk()?) as usize;
            let kind = rest.split_off(..4)?;
            let body = rest.split_off(..len)?;
            rest.split_off(..4)?;
            match (kind, body) {
                (b"pHYs", [x @ .., 1]) => {
                    let (x, y) = x.split_first_chunk()?;
                    let y = u32::from_be_bytes(y.try_into().ok()?);
                    return pair(METRE, u32::from_be_bytes(*x), y);
                }
                (b"IDAT" | b"IEND" | b"pHYs", _) => return None,
                _ => {}
            }
        }
    }
    if let Some(mut rest) = data.strip_prefix(b"\xff\xd8") {
        loop {
            let [255, kind, a, b] = *rest.split_off(..4)?.first_chunk()? else {
                return None;
            };
            let body = rest.split_off(..usize::from(u16::from_be_bytes([a, b])).checked_sub(2)?)?;
            if kind == 0xda {
                return None;
            }
            if let Some([_, _, unit, x1, x2, y1, y2, ..]) = body.strip_prefix(b"JFIF\0") {
                let (x, y) = (
                    u16::from_be_bytes([*x1, *x2]),
                    u16::from_be_bytes([*y1, *y2]),
                );
                return match unit {
                    1 => pair(914_400, x.into(), y.into()),
                    2 => pair(METRE / 100, x.into(), y.into()),
                    _ => None,
                };
            }
        }
    }
    if data.starts_with(b"BM") {
        let value = |at: usize| Some(u32::from_le_bytes(*data.get(at..)?.first_chunk()?));
        return pair(METRE, value(38)?, value(42)?);
    }
    None
}

/// The size of a picture on its own. Word and PowerPoint count the distances of a crop in it and
/// not in the frame. Measured in 16.0.20625.
pub(super) fn natural(picture: &PictureData) -> [u64; 2] {
    let pixels = [picture.width_px(), picture.height_px()];
    let density = density(picture.bytes()).unwrap_or([(914_400, 96); 2]);
    std::array::from_fn(|i| {
        let (unit, per) = density[i];
        ((u64::from(pixels[i]) * unit + per / 2) / per).max(1)
    })
}

fn inset(value: &str, extent: u64) -> Result<u32> {
    if matches!(value, "auto" | "0") {
        return Ok(0);
    }
    if extent == 0 || value.ends_with("px") {
        return Err(Error::Unrepresentable);
    }
    let length = slides::scaled_emu(value, Crop::SCALE)?;
    if length < 0 {
        return Err(Error::Unrepresentable);
    }
    let extent = i128::from(extent);
    u32::try_from((length + extent / 2) / extent).map_err(|_| Error::Unrepresentable)
}

pub(super) fn read(
    frame: Node<'_, '_>,
    graphics: &GraphicStyles<'_, '_>,
    [width, height]: [u64; 2],
) -> Result<Crop> {
    let (family, name) = style_key(frame);
    let value = inherited(graphics, family, name)?;
    if value == "auto" {
        return Ok(Crop::default());
    }
    let rect = value
        .strip_prefix("rect")
        .map(str::trim_start)
        .and_then(|s| s.strip_prefix('('))
        .and_then(|s| s.strip_suffix(')'))
        .ok_or(Error::Unrepresentable)?;
    let fields: Vec<_> = if rect.contains(',') {
        rect.split(',').map(str::trim).take(5).collect()
    } else {
        rect.split_ascii_whitespace().take(5).collect()
    };
    let [top, right, bottom, left] = fields.as_slice() else {
        return Err(Error::Unrepresentable);
    };
    Crop::new(
        inset(left, width)?,
        inset(top, height)?,
        inset(right, width)?,
        inset(bottom, height)?,
    )
    .map_err(|_| Error::Unrepresentable)
}

fn distance(inset: u32, extent: u64) -> String {
    // Keep sub-EMU offsets so a small picture can round-trip all five digits of a crop.
    const DECIMALS: u128 = 100_000_000_000;
    let divisor = u128::from(Crop::SCALE) * 360_000;
    let n = (u128::from(inset) * u128::from(extent) * DECIMALS + divisor / 2) / divisor;
    format!("{}.{:011}cm", n / DECIMALS, n % DECIMALS)
}

fn rectangle(drawing: &Drawing, crop: Crop) -> String {
    let Shape::Picture(picture) = &drawing.shape else {
        return "auto".to_owned();
    };
    if crop == Crop::default() {
        return "auto".to_owned();
    }
    let [width, height] = natural(&picture.data);
    format!(
        "rect({}, {}, {}, {})",
        distance(crop.top(), height),
        distance(crop.right(), width),
        distance(crop.bottom(), height),
        distance(crop.left(), width),
    )
}

fn attribute(
    node: Node<'_, '_>,
    ns: &str,
    key: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(attr) = node.attribute_node((ns, key)) {
        edits.replace(attr.range_value(), escape(value)?);
        return Ok(());
    }
    let raw = &node.document().input_text()[node.range()];
    let at = node.range().start
        + raw
            .find([' ', '\t', '\r', '\n', '/', '>'])
            .ok_or(Error::InvalidXml)?;
    let (prefix, declaration) = if let Some(prefix) = node.lookup_prefix(ns) {
        (prefix.to_owned(), String::new())
    } else {
        let prefix = (0..=u16::MAX)
            .map(|n| format!("eoc{n}"))
            .find(|p| node.lookup_namespace_uri(Some(p)).is_none())
            .ok_or(Error::Limit)?;
        let declaration = format!(r#" xmlns:{prefix}="{ns}""#);
        (prefix, declaration)
    };
    edits.replace(
        at..at,
        format!(r#"{declaration} {prefix}:{key}="{}""#, escape(value)?),
    );
    Ok(())
}

fn clone_style(
    style: Node<'_, '_>,
    name: &str,
    clip: &str,
    props: &str,
    layout: Option<&Attributes>,
) -> Result<String> {
    if style.descendants().filter(Node::is_element).any(|n| {
        n.attributes()
            .any(|attr| matches!(attr.name(), "id" | "display-name" | "href"))
    }) {
        return Err(Error::Unrepresentable);
    }
    let mut edits = Edits::default();
    attribute(style, STYLE, "name", name, &mut edits)?;
    if let Some(node) = properties(style)? {
        if let Some(layout) = layout {
            layout.patch(node, &mut edits)?;
        } else {
            attribute(node, FO, "clip", clip, &mut edits)?;
        }
    } else if let Some(first) = style.first_element_child() {
        let at = first.range().start;
        edits.replace(at..at, props.to_owned());
    } else {
        edits.append(style, props.to_owned())?;
    }
    edits.apply_node(style)
}

pub(super) struct Styles {
    names: BTreeSet<String>,
    next: u32,
    pub(super) xml: String,
}

impl Styles {
    pub(super) fn new(root: Node<'_, '_>, sheet: Option<Node<'_, '_>>) -> Self {
        let names = [Some(root), sheet]
            .into_iter()
            .flatten()
            .flat_map(|node| node.descendants())
            .flat_map(|n| n.attributes())
            .filter(|attr| matches!(attr.name(), "name" | "style-name" | "parent-style-name"))
            .map(|a| a.value().to_owned())
            .collect();
        Self {
            names,
            next: 0,
            xml: String::new(),
        }
    }

    pub(super) fn define(
        &mut self,
        graphics: &GraphicStyles<'_, '_>,
        frame: Option<Node<'_, '_>>,
        drawing: &Drawing,
        crop: Crop,
        mut layout: Option<Attributes>,
    ) -> Result<String> {
        let (family, old) = frame.map(style_key).unwrap_or(("graphic", ""));
        if layout.is_none()
            && frame.is_none()
            && crop == Crop::default()
            && inherited(graphics, family, old)? == "auto"
        {
            return Ok(String::new());
        }
        let name = loop {
            self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
            let value = format!("eocPicture{}", self.next);
            if !self.names.contains(&value) {
                break value;
            }
        };
        let clip = rectangle(drawing, crop);
        let props = if let Some(attributes) = &mut layout {
            attributes.set(FO, "clip", clip.as_str());
            format!(
                r#"<style:graphic-properties xmlns:style="{STYLE}" xmlns:fo="{FO}" xmlns:draw="{DRAW}"{}/>"#,
                attributes.xml()?
            )
        } else {
            format!(
                r#"<style:graphic-properties xmlns:style="{STYLE}" xmlns:fo="{FO}" fo:clip="{clip}"/>"#
            )
        };
        let xml = if let Some(Some(style)) = graphics.get(&(family, old))
            && style
                .parent_element()
                .is_some_and(|p| p.has_tag_name((OFFICE, "automatic-styles")))
        {
            clone_style(*style, &name, &clip, &props, layout.as_ref())?
        } else {
            let parent = if old.is_empty() {
                String::new()
            } else {
                format!(r#" style:parent-style-name="{}""#, escape(old)?)
            };
            format!(
                r#"<style:style xmlns:style="{STYLE}" style:family="{family}" style:name="{name}"{parent}>{props}</style:style>"#
            )
        };
        if xml.len() > MAX_EXPANDED_BYTES - self.xml.len() {
            return Err(Error::Limit);
        }
        self.xml.try_reserve(xml.len()).map_err(|_| Error::Limit)?;
        self.xml.push_str(&xml);
        Ok(name)
    }
}

pub(super) fn assign(frame: Node<'_, '_>, name: &str, edits: &mut Edits) -> Result<()> {
    let ns = if frame.has_attribute((PRESENTATION, "style-name")) {
        PRESENTATION
    } else {
        DRAW
    };
    attribute(frame, ns, "style-name", name, edits)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(per_metre: u32) -> Vec<u8> {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\0IHDR\0\0\0\0\0\0\0\x09pHYs".to_vec();
        data.extend(per_metre.to_be_bytes());
        data.extend(per_metre.to_be_bytes());
        data.extend(b"\x01\0\0\0\0");
        data
    }

    fn size(data: &[u8]) -> Result<[u64; 2]> {
        Ok(natural(&PictureData::new(data.into(), 60, 40)?))
    }

    #[test]
    fn crops_count_in_the_size_that_word_and_powerpoint_give_the_picture() -> Result<()> {
        let [width, height] = size(&png(3779))?;
        assert_eq!([width, height], [571_580, 381_053]);
        // What Word wrote for 33.329 and PowerPoint for 22.219 and 26.663 percent.
        for (value, extent, expected) in [
            ("0.20833in", width, 33_329),
            ("0.13889in", width, 22_219),
            ("0.11111in", height, 26_663),
        ] {
            assert!(inset(value, extent)?.abs_diff(expected) <= 2, "{value}");
        }
        let jpeg = |unit: u8| {
            let mut data = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x02".to_vec();
            data.extend([unit, 0, 150, 0, 75, 0, 0]);
            data
        };
        assert_eq!(size(&jpeg(1))?, [365_760, 487_680]);
        assert_eq!(size(&jpeg(2))?, [144_000, 192_000]);
        for data in [
            jpeg(0),
            png(0),
            b"GIF89a".to_vec(),
            b"\xff\xd8\xff".to_vec(),
        ] {
            assert_eq!(size(&data)?, [571_500, 381_000]);
        }
        Ok(())
    }
}
