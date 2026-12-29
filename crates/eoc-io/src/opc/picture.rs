use std::collections::BTreeSet;
use std::sync::Arc;

use eoc_model::{Crop, PictureData};
use eoc_render::{ImageFormat, check_picture, picture_data};
use roxmltree::Node;

use super::{NS, Opc, TYPES, declaration, override_xml, relationship};
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

mod check;
pub(super) use check::changes;

#[cfg(test)]
mod tests;

pub(crate) fn read(book: &Opc<'_>, from: &str, id: &str) -> Result<PictureData> {
    let path = book.related(from, id, "image")?;
    let bytes = book.parts.bytes(&path)?;
    let format = ImageFormat::detect(bytes)?;
    let types = parse(book.xml(TYPES)?)?;
    let kind = declaration(types.root_element(), &path)?
        .attribute("ContentType")
        .ok_or(Error::InvalidPackage)?;
    if !kind.eq_ignore_ascii_case(format.media_type())
        && !matches!(
            (format, kind),
            (ImageFormat::Jpeg, "image/jpg" | "image/pjpeg")
                | (ImageFormat::Bmp, "image/x-ms-bmp" | "image/x-bmp")
                | (ImageFormat::Tiff, "image/tif")
                | (ImageFormat::Emf, "image/x-emf")
                | (ImageFormat::Wmf, "image/x-wmf")
        )
    {
        return Err(Error::InvalidPackage);
    }
    Ok(picture_data(Arc::from(bytes))?)
}

pub(crate) fn original<'a>(book: &Opc<'a>, from: &str, id: &str) -> Result<&'a [u8]> {
    let path = book.related(from, id, "image")?;
    book.parts.bytes(&path)
}

pub(crate) fn single_embed<'a, 'i>(
    container: Node<'a, 'i>,
    blip: Node<'a, 'i>,
    class: Conformance,
) -> Option<&'a str> {
    let r = class.rel();
    let id = blip.attribute((r, "embed")).filter(|id| !id.is_empty())?;
    if blip.has_attribute((r, "link"))
        || container
            .descendants()
            .any(|n| n != blip && (n.has_attribute((r, "embed")) || n.has_attribute((r, "link"))))
    {
        return None;
    }
    Some(id)
}

fn directory(book: &Opc<'_>) -> Result<&'static str> {
    match book.input.app() {
        DocumentApp::Show => Ok("ppt/media"),
        DocumentApp::Doc => Ok("word/media"),
        DocumentApp::Table => Err(Error::Unrepresentable),
    }
}

fn reserved_parts(book: &Opc<'_>, out: &Parts, types: Node<'_, '_>) -> BTreeSet<String> {
    let mut names: BTreeSet<_> = out.names().map(str::to_ascii_lowercase).collect();
    for node in types
        .children()
        .filter(|n| n.has_tag_name((NS, "Override")))
    {
        if let Some(path) = node.attribute("PartName") {
            names.insert(path.trim_start_matches('/').to_ascii_lowercase());
        }
    }
    // Adding a part must not accidentally repair an unrelated dangling reference.
    for (from, links) in &book.links {
        for link in links.values().filter(|link| !link.external) {
            let target = link.target.split('#').next().unwrap_or_default();
            if let Ok(name) = relationship::resolve(from, target) {
                names.insert(name.to_ascii_lowercase());
            }
        }
    }
    names
}

fn relationship_xml(class: Conformance, id: &str, path: &str) -> Result<String> {
    Ok(format!(
        r#"<Relationship xmlns="{}" Id="{}" Type="{}/image" Target="/{}"/>"#,
        relationship::NS,
        escape(id)?,
        class.rel(),
        escape(path)?
    ))
}

fn append_relationships(parts: &Parts, path: &str, links: String) -> Result<String> {
    if !parts.contains(path) {
        return Ok(format!(
            r#"<Relationships xmlns="{}">{links}</Relationships>"#,
            relationship::NS
        ));
    }
    let doc = parse(parts.text(path)?)?;
    let mut edits = Edits::default();
    edits.append(doc.root_element(), links)?;
    edits.apply(doc.input_text())
}

pub(crate) fn attach(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    data: &PictureData,
) -> Result<String> {
    let dir = directory(book)?;
    let rels = relationship::path(from);
    let extra = if out.contains(&rels) { 1 } else { 2 };
    if out.entries().len() + extra > usize::from(u16::MAX) {
        return Err(Error::Limit);
    }
    let mut remaining = MAX_EXPANDED_BYTES
        .checked_sub(data.bytes().len())
        .ok_or(Error::Limit)?;
    for part in out.entries().filter(|p| p.name != TYPES && p.name != rels) {
        remaining = remaining.checked_sub(part.size).ok_or(Error::Limit)?;
    }
    let format = check_picture(data)?;
    let types = parse(out.text(TYPES)?)?;
    let root = types.root_element();
    let reserved = reserved_parts(book, out, root);
    let owner = parse(out.text(from)?)?;
    let mut ids: BTreeSet<_> = owner
        .descendants()
        .flat_map(|node| node.attributes())
        .filter(|attr| attr.namespace() == Some(book.class.rel()))
        .map(|attr| attr.value().to_owned())
        .collect();
    if out.contains(&rels) {
        let doc = parse(out.text(&rels)?)?;
        for id in doc
            .root_element()
            .children()
            .filter_map(|n| n.attribute("Id"))
        {
            ids.insert(id.into());
        }
    } else if reserved.contains(&rels.to_ascii_lowercase()) {
        return Err(Error::Unrepresentable);
    }
    let id = (1..=u16::MAX)
        .map(|n| format!("rIdImage{n}"))
        .find(|id| !ids.contains(id))
        .ok_or(Error::Limit)?;
    let path = (1..=u16::MAX)
        .map(|n| format!("{dir}/image{n}.{}", format.extension()))
        .find(|path| !reserved.contains(path) && !reserved.contains(&relationship::path(path)))
        .ok_or(Error::Limit)?;
    let links = append_relationships(out, &rels, relationship_xml(book.class, &id, &path)?)?;
    let mut edits = Edits::default();
    edits.append(root, override_xml(&path, format.media_type())?)?;
    let declarations = edits.apply(types.input_text())?;
    if remaining < declarations.len() + links.len() {
        return Err(Error::Limit);
    }
    out.add_bytes(&path, data.bytes().to_vec())?;
    if out.contains(&rels) {
        out.set(&rels, links)?;
    } else {
        out.add(&rels, links)?;
    }
    out.set(TYPES, declarations)?;
    Ok(id)
}

fn percentage(raw: &str) -> Result<u32> {
    let value = raw.trim();
    let Some(value) = value.strip_suffix('%') else {
        return value.parse().map_err(|_| Error::Unsupported);
    };
    let (whole, fraction) = value.split_once('.').unwrap_or((value, ""));
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Error::Unsupported);
    }
    let mut result = whole.parse::<u32>().map_err(|_| Error::Unsupported)?;
    for digit in fraction.bytes().chain(std::iter::repeat(b'0')).take(3) {
        result = result
            .checked_mul(10)
            .and_then(|v| v.checked_add(u32::from(digit - b'0')))
            .ok_or(Error::Unsupported)?;
    }
    Ok(result)
}

pub(crate) fn crop(rect: Option<Node<'_, '_>>) -> Result<Crop> {
    let Some(rect) = rect else {
        return Ok(Crop::default());
    };
    let side = |key: &str| percentage(rect.attribute(key).unwrap_or("0"));
    Crop::new(side("l")?, side("t")?, side("r")?, side("b")?).map_err(|_| Error::Unsupported)
}

fn sides(crop: Crop) -> [(&'static str, u32); 4] {
    [
        ("l", crop.left()),
        ("t", crop.top()),
        ("r", crop.right()),
        ("b", crop.bottom()),
    ]
}

fn measure(class: Conformance, value: u32) -> String {
    match class {
        Conformance::Transitional => value.to_string(),
        Conformance::Strict => format!("{}.{:03}%", value / 1000, value % 1000),
    }
}

pub(crate) fn crop_xml(class: Conformance, crop: Crop) -> String {
    if crop == Crop::default() {
        return String::new();
    }
    let attrs = sides(crop)
        .map(|(key, value)| format!(r#" {key}="{}""#, measure(class, value)))
        .concat();
    format!(r#"<a:srcRect xmlns:a="{}"{attrs}/>"#, class.drawing())
}

pub(crate) fn set_attribute(
    node: Node<'_, '_>,
    name: &str,
    value: &str,
    edits: &mut Edits,
) -> Result<()> {
    let value = escape(value)?.replace('\n', "&#10;").replace('\t', "&#9;");
    if let Some(attr) = node.attribute_node(name) {
        edits.replace(attr.range_value(), value);
    } else {
        let range = node.range();
        let source = &node.document().input_text()[range.clone()];
        let pos = source
            .find([' ', '\t', '\r', '\n', '/', '>'])
            .ok_or(Error::InvalidXml)?
            + range.start;
        edits.replace(pos..pos, format!(r#" {name}="{value}""#));
    }
    Ok(())
}

pub(crate) fn update_crop(
    class: Conformance,
    blip: Node<'_, '_>,
    rect: Option<Node<'_, '_>>,
    crop: Crop,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(rect) = rect {
        for (key, value) in sides(crop) {
            if percentage(rect.attribute(key).unwrap_or("0"))? != value {
                set_attribute(rect, key, &measure(class, value), edits)?;
            }
        }
    } else if crop != Crop::default() {
        let pos = blip.range().end;
        edits.replace(pos..pos, crop_xml(class, crop));
    }
    Ok(())
}
