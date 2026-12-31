use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{
    CONTENT, INDEX, MANIFEST, OFFICE, STYLE, STYLES, SVG, XLINK, image_path, styles, text,
};
use crate::xml::parse;
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

#[cfg(test)]
mod tests;

fn path(uri: Node<'_, '_>) -> Result<Option<String>> {
    let href = uri
        .attribute((XLINK, "href"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(Error::InvalidPackage)?;
    if uri
        .ancestors()
        .any(|n| n.has_attribute(("http://www.w3.org/XML/1998/namespace", "base")))
    {
        return Ok(None);
    }
    let Some(name) = image_path(href)? else {
        return Ok(None);
    };
    if name.starts_with("META-INF/")
        || name.split('/').next().is_some_and(|s| s.contains(':'))
        || uri
            .attribute((XLINK, "type"))
            .is_some_and(|s| s != "simple")
    {
        return Err(Error::InvalidPackage);
    }
    let mut formats = uri
        .children()
        .filter(|n| n.has_tag_name((SVG, "font-face-format")))
        .filter_map(|n| n.attribute((SVG, "string")))
        .peekable();
    if formats.peek().is_some()
        && !formats.any(|s| {
            s.eq_ignore_ascii_case("truetype")
                || s.eq_ignore_ascii_case("opentype")
                || s.eq_ignore_ascii_case("collection")
        })
    {
        return Err(Error::Unsupported);
    }
    Ok(Some(name))
}

fn font<'a>(parts: &'a Parts, entry: Node<'_, '_>, path: &str) -> Result<&'a [u8]> {
    let media = entry
        .attribute((MANIFEST, "media-type"))
        .ok_or(Error::InvalidPackage)?;
    if ![
        "font/ttf",
        "font/otf",
        "font/collection",
        "application/font-sfnt",
        "application/vnd.ms-opentype",
        "application/x-font-ttf",
        "application/x-font-otf",
        "application/x-font-ttc",
        "application/x-font-truetype",
        "application/x-font-opentype",
    ]
    .iter()
    .any(|kind| media.eq_ignore_ascii_case(kind))
    {
        return Err(Error::InvalidPackage);
    }
    let data = parts.font_bytes(path)?;
    if entry
        .attribute((MANIFEST, "size"))
        .is_some_and(|s| s.parse::<usize>() != Ok(data.len()))
    {
        return Err(Error::InvalidPackage);
    }
    Ok(data)
}

/// Names only. The font files may use an encoding that is not supported.
pub(crate) fn embedded_families(parts: &Parts) -> Result<BTreeSet<String>> {
    let mut families = BTreeSet::new();
    for name in [CONTENT, STYLES] {
        if !parts.contains(name) {
            continue;
        }
        let doc = parse(parts.text(name)?)?;
        families.extend(
            doc.descendants()
                .filter(|n| {
                    n.has_tag_name((STYLE, "font-face"))
                        && n.descendants()
                            .any(|uri| uri.has_tag_name((SVG, "font-face-uri")))
                })
                .filter_map(|n| n.attribute((SVG, "font-family")).and_then(text::family))
                .map(str::to_owned),
        );
    }
    Ok(families)
}

pub(crate) fn embedded_fonts(parts: &Parts) -> Result<Vec<(String, &[u8])>> {
    let content = parse(parts.text(CONTENT)?)?;
    let root = content.root_element();
    let sheet = if parts.contains(STYLES) {
        let version = root
            .attribute((OFFICE, "version"))
            .ok_or(Error::InvalidPackage)?;
        Some(styles(parts, version)?)
    } else {
        None
    };
    let mut paths = BTreeMap::new();
    let mut requests = Vec::new();
    for doc in std::iter::once(&content).chain(sheet.as_ref()) {
        let faces = doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name((OFFICE, "font-face-decls")))
            .flat_map(|n| n.children())
            .filter(|n| n.has_tag_name((STYLE, "font-face")));
        for face in faces {
            let family = face
                .attribute((SVG, "font-family"))
                .and_then(text::family)
                .filter(|s| !s.trim().is_empty() && !s.chars().any(char::is_control));
            let uris = face
                .children()
                .filter(|n| n.has_tag_name((SVG, "font-face-src")))
                .flat_map(|n| n.children())
                .filter(|n| n.has_tag_name((SVG, "font-face-uri")));
            for uri in uris {
                let Some(name) = path(uri)? else { continue };
                let next = paths.len();
                let index = *paths.entry(name).or_insert(next);
                requests.push((index, family.ok_or(Error::InvalidPackage)?));
            }
        }
    }
    if requests.is_empty() {
        return Ok(Vec::new());
    }
    let manifest = parse(parts.text(INDEX)?)?;
    let mut data = vec![None; paths.len()];
    let mut blobs = BTreeMap::new();
    for entry in manifest
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((MANIFEST, "file-entry")))
    {
        if let Some(name) = entry.attribute((MANIFEST, "full-path"))
            && let Some(&index) = paths.get(name)
        {
            if data[index].is_some() {
                return Err(Error::InvalidPackage);
            }
            let bytes = font(parts, entry, name)?;
            data[index] = Some(*blobs.entry(bytes).or_insert((index, bytes)));
        }
    }
    let mut fonts = Vec::new();
    let mut bindings = BTreeSet::new();
    let mut remaining = MAX_EXPANDED_BYTES;
    for (index, family) in requests {
        let (blob, bytes) = data[index].ok_or(Error::InvalidPackage)?;
        if bindings.insert((blob, family)) {
            remaining = remaining
                .checked_sub(family.len())
                .and_then(|v| v.checked_sub(bytes.len()))
                .ok_or(Error::Limit)?;
            fonts.push((family.to_owned(), bytes));
        }
    }
    Ok(fonts)
}
