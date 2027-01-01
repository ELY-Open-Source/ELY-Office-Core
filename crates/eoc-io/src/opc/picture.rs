use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;

use eoc_model::tasks::{self, SpreadError};
use eoc_model::{Crop, PictureData, parallel};
use eoc_render::{ImageFormat, check_picture, picture_data};
use roxmltree::Node;

use super::{Opc, TYPES, declaration};
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, DocumentApp, Error, Parts, Result};

mod check;
pub(super) use check::changes;

#[cfg(test)]
mod tests;

/// The bytes of a related picture whose declared type matches its content.
fn source<'a>(book: &Opc<'a>, from: &str, id: &str) -> Result<&'a [u8]> {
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
    Ok(bytes)
}

pub(crate) fn read(book: &Opc<'_>, from: &str, id: &str) -> Result<PictureData> {
    Ok(picture_data(Arc::from(source(book, from, id)?))?)
}

/// Decode several pictures at once. Those that fail are left for `read`, which reports the error.
pub(crate) fn read_all<'l>(
    book: &Opc<'_>,
    from: &str,
    ids: impl IntoIterator<Item = &'l str>,
) -> Result<BTreeMap<&'l str, PictureData>> {
    let found: Vec<_> = ids
        .into_iter()
        .filter_map(|id| Some((id, source(book, from, id).ok()?)))
        .collect();
    if found.len() < 2 {
        return Ok(BTreeMap::new());
    }
    let read = parallel::map(&found, |(), &(_, bytes)| {
        Ok::<_, Infallible>(picture_data(Arc::from(bytes)).ok())
    });
    let read = match read {
        Ok(read) => read,
        Err(SpreadError::Step(never)) => match never {},
        Err(SpreadError::Task(tasks::Error::Cancelled)) => return Err(Error::Cancelled),
        // Reading one by one needs no helpers and meets a panic on the calling thread.
        Err(SpreadError::Task(_) | SpreadError::Panicked) => Vec::new(),
    };
    Ok(found
        .iter()
        .zip(read)
        .filter_map(|(&(id, _), data)| Some((id, data?)))
        .collect())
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

pub(super) fn directory(book: &Opc<'_>) -> Result<&'static str> {
    match book.input.app() {
        DocumentApp::Show => Ok("ppt/media"),
        DocumentApp::Doc => Ok("word/media"),
        DocumentApp::Table => Err(Error::Unrepresentable),
    }
}

pub(crate) fn attach(
    book: &Opc<'_>,
    out: &mut Parts,
    from: &str,
    data: &PictureData,
) -> Result<String> {
    let format = check_picture(data)?;
    super::attach::attach_part(
        book,
        out,
        from,
        "image",
        format.extension(),
        format.media_type(),
        data.bytes().to_vec(),
    )
}

pub(crate) fn percentage(raw: &str) -> Result<u32> {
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

pub(crate) fn measure(class: Conformance, value: u32) -> String {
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
    if let Some(attr) = crate::xml::unqualified(node, name) {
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
