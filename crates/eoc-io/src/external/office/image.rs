use std::collections::BTreeSet;
use std::sync::Arc;

use roxmltree::Node;

use super::{DRAW, OFFICE, TABLE, XLINK, XML, image_path, protected};
use crate::clean::image_type;
use crate::odf::{INDEX, MANIFEST};
use crate::xml::{Edits, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

// ODF 10.4 permits several renditions in a frame. Never guess between them.
fn preview<'a, 'i>(source: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let frame = source.parent_element().ok_or(Error::Unrepresentable)?;
    if !frame.has_tag_name((DRAW, "frame"))
        || !matches!(source.tag_name().name(), "image" | "object" | "object-ole")
    {
        return Err(Error::Unrepresentable);
    }
    let mut found = None;
    for node in frame.children().filter(Node::is_element) {
        if node == source {
            continue;
        }
        match (node.tag_name().namespace(), node.tag_name().name()) {
            (Some(DRAW), "image") if found.is_none() => found = Some(node),
            (
                Some(DRAW),
                "object" | "object-ole" | "image" | "text-box" | "plugin" | "applet"
                | "floating-frame",
            )
            | (Some(TABLE), "table") => return Err(Error::Unrepresentable),
            _ => {}
        }
    }
    Ok(found)
}

fn path(node: Node<'_, '_>) -> Result<String> {
    let href = node
        .attribute((XLINK, "href"))
        .ok_or(Error::Unrepresentable)?;
    if href.contains(['?', '#'])
        || node.ancestors().any(|n| n.has_attribute((XML, "base")))
        || node
            .children()
            .any(|n| n.has_tag_name((OFFICE, "binary-data")))
    {
        return Err(Error::Unrepresentable);
    }
    let name = image_path(href)?.ok_or(Error::Unrepresentable)?;
    if name.split('/').any(|part| {
        part.eq_ignore_ascii_case("META-INF")
            || part.eq_ignore_ascii_case("Basic")
            || part.eq_ignore_ascii_case("Scripts")
    }) {
        return Err(Error::Unrepresentable);
    }
    Ok(name)
}

fn inline<'a, 'i>(node: Node<'a, 'i>) -> Result<Option<Node<'a, 'i>>> {
    let mut binaries = node
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "binary-data")));
    let Some(binary) = binaries.next() else {
        return Ok(None);
    };
    if binaries.next().is_some()
        || node.has_attribute((XLINK, "href"))
        || !binary.children().all(|child| child.is_text())
    {
        return Err(Error::Unrepresentable);
    }
    Ok(Some(binary))
}

pub(super) fn read(parts: &Parts, source: Node<'_, '_>, limit: usize) -> Result<Option<Arc<[u8]>>> {
    let Some(node) = preview(source)? else {
        return Ok(None);
    };
    let decoded;
    let bytes = if let Some(binary) = inline(node)? {
        decoded = decode(binary.text().unwrap_or_default(), limit)?;
        decoded.as_slice()
    } else {
        parts.bytes(&path(node)?)?
    };
    if bytes.len() > limit {
        return Err(Error::Limit);
    }
    image_type(bytes)?;
    Ok(Some(Arc::from(bytes)))
}

fn store(parts: &mut Parts, media: &str, ext: &str, bytes: &[u8]) -> Result<String> {
    if parts.entries().len() >= usize::from(u16::MAX) {
        return Err(Error::Limit);
    }
    let index = parse(parts.text(INDEX)?)?;
    let root = index.root_element();
    let occupied: BTreeSet<_> = root
        .children()
        .filter_map(|e| e.attribute((MANIFEST, "full-path")))
        .collect();
    let path = (1..=u16::MAX)
        .map(|i| format!("Pictures/external{i}.{ext}"))
        .find(|name| !parts.contains(name) && !occupied.contains(name.as_str()))
        .ok_or(Error::Limit)?;
    let mut manifest = Edits::default();
    manifest.append(root, format!(
        r#"<manifest:file-entry xmlns:manifest="{MANIFEST}" manifest:full-path="{path}" manifest:media-type="{media}"/>"#
    ))?;
    let next = manifest.apply(index.input_text())?;
    parse(&next)?;
    parts.set(INDEX, next)?;
    parts.add_bytes(&path, bytes.to_vec())?;
    Ok(path)
}

pub(super) fn write(
    parts: &mut Parts,
    source: Node<'_, '_>,
    bytes: &[u8],
    edits: &mut Edits,
) -> Result<()> {
    let (media, ext) = image_type(bytes)?;
    if let Some(node) = preview(source)? {
        if protected(node) || node.has_attribute((DRAW, "filter-name")) {
            return Err(Error::Unrepresentable);
        }
        for attr in node.attributes().filter(|a| a.name() == "mime-type") {
            if !matches!(
                attr.namespace(),
                Some(DRAW | "urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0")
            ) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(attr.range_value(), media.to_owned());
        }
        if let Some(binary) = inline(node)? {
            return edits.set_inner(binary, encode(bytes)?);
        }
        path(node)?;
        let attr = node
            .attribute_node((XLINK, "href"))
            .ok_or(Error::Unrepresentable)?;
        // The old part can also be referenced by styles, other frames or opaque extensions.
        edits.replace(attr.range_value(), store(parts, media, ext, bytes)?);
    } else {
        let path = store(parts, media, ext, bytes)?;
        let at = source.range().end;
        edits.replace(at..at, format!(
            r#"<draw:image xmlns:draw="{DRAW}" xmlns:xlink="{XLINK}" xlink:type="simple" xlink:href="{path}"/>"#
        ));
    }
    Ok(())
}

pub(crate) fn decode(text: &str, limit: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut chars = text
        .bytes()
        .filter(|&b| !matches!(b, b' ' | b'\r' | b'\n' | b'\t'));
    let digit = |b| match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(Error::Unrepresentable),
    };
    while let Some(a) = chars.next() {
        let a = digit(a)?;
        let b = digit(chars.next().ok_or(Error::Unrepresentable)?)?;
        let c = chars.next().ok_or(Error::Unrepresentable)?;
        let d = chars.next().ok_or(Error::Unrepresentable)?;
        let count = match (c, d) {
            (b'=', b'=') if b & 15 == 0 => 1,
            (b'=', _) => return Err(Error::Unrepresentable),
            (_, b'=') if digit(c)? & 3 == 0 => 2,
            (_, b'=') => return Err(Error::Unrepresentable),
            _ => 3,
        };
        if count < 3 && chars.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        if count > limit - out.len() {
            return Err(Error::Limit);
        }
        out.try_reserve(count).map_err(|_| Error::Limit)?;
        out.push(a << 2 | b >> 4);
        if count > 1 {
            let c = digit(c)?;
            out.push(b << 4 | c >> 2);
            if count == 3 {
                out.push(c << 6 | digit(d)?);
            }
        }
    }
    Ok(out)
}

pub(crate) fn encode(bytes: &[u8]) -> Result<String> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let len = bytes
        .len()
        .div_ceil(3)
        .checked_mul(4)
        .filter(|n| *n <= MAX_EXPANDED_BYTES)
        .ok_or(Error::Limit)?;
    let mut out = String::new();
    out.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or_default();
        let c = chunk.get(2).copied().unwrap_or_default();
        let digit = |i: u8| char::from(ALPHABET[usize::from(i & 63)]);
        out.push(digit(a >> 2));
        out.push(digit(a << 4 | b >> 4));
        out.push(if chunk.len() > 1 {
            digit(b << 2 | c >> 6)
        } else {
            '='
        });
        out.push(if chunk.len() > 2 { digit(c) } else { '=' });
    }
    Ok(out)
}
