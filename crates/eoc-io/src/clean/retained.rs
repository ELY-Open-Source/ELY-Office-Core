use super::nested;
use crate::{Error, Parts, Result, odf, opc, xml};
use std::collections::BTreeMap;

fn raster(kind: &str, bytes: &[u8]) -> bool {
    match kind {
        "image/png" => {
            bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
                && bytes.len() >= 57
                && bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
        }
        "image/jpeg" => bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9"),
        "image/gif" => {
            (bytes.starts_with(b"GIF89a") || bytes.starts_with(b"GIF87a"))
                && bytes.len() > 13
                && bytes.ends_with(b";")
        }
        "image/bmp" => {
            bytes.len() >= 26
                && bytes.starts_with(b"BM")
                && bytes[2..6] == (bytes.len() as u32).to_le_bytes()
        }
        _ => false,
    }
}

pub(crate) fn image_type(bytes: &[u8]) -> Result<(&'static str, &'static str)> {
    for (kind, ext) in [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/gif", "gif"),
        ("image/bmp", "bmp"),
    ] {
        if raster(kind, bytes) {
            return Ok((kind, ext));
        }
    }
    let xml = str::from_utf8(bytes).map_err(|_| Error::Unrepresentable)?;
    if !xml.trim_start().starts_with('<') {
        return Err(Error::Unrepresentable);
    }
    inspect_xml("image/svg+xml", xml)?;
    Ok(("image/svg+xml", "svg"))
}

fn media(kind: &str, bytes: &[u8]) -> bool {
    if raster(kind, bytes) {
        return true;
    }
    if !matches!(kind, "video/mp4" | "audio/mp4") || bytes.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let mut data = bytes;
    let mut track = false;
    let mut payload = false;
    while let Some(header) = data.get(..8) {
        let size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if size < 8 || size > data.len() {
            return false;
        }
        track |= &header[4..] == b"moov" && size > 8;
        payload |= &header[4..] == b"mdat" && size > 8;
        data = &data[size..];
    }
    data.is_empty() && track && payload
}

fn inspect_xml(kind: &str, source: &str) -> Result<()> {
    let tree = xml::parse(source)?;
    let svg = tree
        .root_element()
        .has_tag_name(("http://www.w3.org/2000/svg", "svg"));
    if (kind == "image/svg+xml" && !svg) || tree.descendants().any(|n| n.is_pi()) {
        return Err(Error::Unrepresentable);
    }
    for node in tree.descendants().filter(roxmltree::Node::is_element) {
        if matches!(
            node.tag_name().name(),
            "script" | "binData" | "binary-data" | "applet" | "object-ole" | "foreignObject"
        ) || (svg
            && (matches!(
                node.tag_name().name(),
                "animate"
                    | "animateMotion"
                    | "animateTransform"
                    | "animateColor"
                    | "set"
                    | "discard"
                    | "style"
            ) || node.attributes().any(|a| {
                let value = a.value();
                a.name().starts_with("on")
                    || (a.name() == "href" && !value.starts_with('#'))
                    || value.contains(['\\', '@'])
                    || value.contains("/*")
                    || value.to_ascii_lowercase().contains("url(")
            })))
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

pub(super) fn check(out: &mut Parts) -> Result<Vec<(String, String)>> {
    let original = out.clone();
    let odf_package = original.contains(odf::MIME);
    let index = if odf_package { odf::INDEX } else { opc::TYPES };
    let declarations = xml::parse(original.text(index)?)?;
    let mut types = BTreeMap::new();
    let mut defaults = BTreeMap::new();
    for node in declarations
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
    {
        if odf_package {
            let Some(name) = node.attribute((odf::MANIFEST, "full-path")) else {
                return Err(Error::Unrepresentable);
            };
            let kind = node
                .attribute((odf::MANIFEST, "media-type"))
                .ok_or(Error::InvalidPackage)?;
            if types.insert(name, kind).is_some() {
                return Err(Error::InvalidPackage);
            }
        } else {
            let kind = node.attribute("ContentType").ok_or(Error::InvalidPackage)?;
            if let Some(name) = node.attribute("PartName").and_then(|n| n.strip_prefix('/')) {
                if types.insert(name, kind).is_some() {
                    return Err(Error::InvalidPackage);
                }
            } else {
                let ext = node.attribute("Extension").ok_or(Error::InvalidPackage)?;
                if defaults.insert(ext.to_ascii_lowercase(), kind).is_some() {
                    return Err(Error::InvalidPackage);
                }
            }
        }
    }
    let mut packages = Vec::new();
    for name in original.names() {
        if name == index || name.ends_with('/') || (odf_package && name == odf::MIME) {
            continue;
        }
        let kind = types
            .get(name)
            .or_else(|| {
                let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
                defaults.get(&extension)
            })
            .copied()
            .ok_or(Error::Unrepresentable)?;
        let bytes = original.bytes(name)?;
        if nested::is_package(kind) {
            if !bytes.starts_with(b"PK\x03\x04") {
                return Err(Error::Unrepresentable);
            }
            packages.push((name.to_owned(), kind.to_owned()));
        } else if matches!(
            kind,
            "text/xml"
                | "application/xml"
                | "application/vnd.openxmlformats-officedocument.vmlDrawing"
        ) || kind.ends_with("+xml")
        {
            let source = original.text(name)?;
            if !odf_package
                && !name.ends_with(".rels")
                && let Some(updated) = opc::triggers::clean(source)?
            {
                out.set(name, updated)?;
            }
            inspect_xml(kind, out.text(name)?)?;
        } else if !media(kind, bytes) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(packages)
}
