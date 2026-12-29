use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::slides::PRESENTATION;
use super::{
    CONTENT, DRAW, INDEX, LOEXT, MANIFEST, MIME, OFFICE, STYLES, TABLE, TEXT, XLINK, extension,
    image_path, inspect,
};
use crate::xml::{Edits, decode_uri, parse};
use crate::{Error, Parts, Result};

#[cfg(test)]
mod tests;

const SCRIPT: &str = "urn:oasis:names:tc:opendocument:xmlns:script:1.0";
const LEGACY_SCRIPT: &str = "http://openoffice.org/2000/script";
const XML: &str = "http://www.w3.org/XML/1998/namespace";
const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const MATH: &str = "http://www.w3.org/1998/Math/MathML";
const SVG: &str = "http://www.w3.org/2000/svg";
pub(crate) const DSIG: &str = "urn:oasis:names:tc:opendocument:xmlns:digitalsignature:1.0";
pub(crate) const DS: &str = "http://www.w3.org/2000/09/xmldsig#";
const ODF: &str = "application/vnd.oasis.opendocument.";
const FORMULA: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";

pub(super) fn has_trigger(node: Node<'_, '_>) -> bool {
    if !node.is_element() {
        return false;
    }
    matches!(
        (node.tag_name().namespace(), node.tag_name().name()),
        (Some(OFFICE | TEXT), "script")
            | (Some(TEXT), "execute-macro")
            | (Some(TABLE), "error-macro")
            | (Some(SCRIPT), "event-listener")
            | (Some(LEGACY_SCRIPT), _)
    ) || node.has_attribute((SCRIPT, "macro-name"))
        || (node.has_tag_name((PRESENTATION, "event-listener"))
            && matches!(
                node.attribute((PRESENTATION, "action")),
                Some("execute" | "verb" | "macro" | "script")
            ))
        || node
            .attribute((XLINK, "href"))
            .is_some_and(|href| matches!(link(CONTENT, href), Ok(Link::Trigger)))
}

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Unrepresentable)
}

fn discarded(path: &str) -> bool {
    let mut meta = false;
    for segment in path.split('/') {
        if segment.eq_ignore_ascii_case("Basic") || segment.eq_ignore_ascii_case("Scripts") {
            return true;
        }
        if meta && segment.to_ascii_lowercase().contains("signatures") {
            return true;
        }
        meta |= segment.eq_ignore_ascii_case("META-INF");
    }
    false
}

fn valid_path(path: &str) -> bool {
    !path.contains(['\\', '%', '#', '?', ':'])
        && !path.chars().any(char::is_control)
        && path
            .strip_suffix('/')
            .unwrap_or(path)
            .split('/')
            .all(|s| !matches!(s, "" | "." | ".."))
}

fn manifest_prefix(path: &str) -> Option<&str> {
    path.strip_suffix(INDEX)
        .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
}

fn xml_part(path: &str, media: &str) -> bool {
    let suffix = path
        .rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase());
    matches!(
        suffix.as_deref(),
        Some("xml" | "rdf" | "svg" | "xdl" | "xlb")
    ) || matches!(media, "application/xml" | "text/xml")
        || media.ends_with("+xml")
}

#[derive(Default)]
struct Catalog {
    media: BTreeMap<String, String>,
}

impl Catalog {
    fn manifest(&mut self, parts: &Parts, out: &mut Parts, name: &str, base: &str) -> Result<()> {
        let input = parts.text(name)?;
        let doc = parse(input)?;
        let root = doc.root_element();
        require(root.has_tag_name((MANIFEST, "manifest")))?;
        require(!doc.descendants().any(|n| n.is_pi()) && !triggered(root, name)?)?;
        let mut seen = BTreeSet::new();
        let mut edits = Edits::default();
        let mut changed = false;
        for entry in root.children().filter(Node::is_element) {
            require(entry.has_tag_name((MANIFEST, "file-entry")))?;
            require(entry.first_element_child().is_none())?;
            let path = entry
                .attribute((MANIFEST, "full-path"))
                .ok_or(Error::InvalidPackage)?;
            require(seen.insert(path) && !matches!(path, INDEX | MIME))?;
            let media = entry
                .attribute((MANIFEST, "media-type"))
                .ok_or(Error::InvalidPackage)?
                .trim()
                .to_ascii_lowercase();
            let full = if path == "/" {
                base.to_owned()
            } else {
                require(valid_path(path))?;
                format!("{base}{path}")
            };
            if discarded(&full) {
                require(!media.starts_with(ODF))?;
                edits.replace(entry.range(), String::new());
                changed = true;
                continue;
            }
            require(!triggered(entry, name)?)?;
            require(!media.contains("script") && !media.contains("basic-library"))?;
            require(full.is_empty() || full.ends_with('/') || parts.contains(&full))?;
            if base.is_empty() {
                self.media.insert(full, media);
            } else {
                require(self.media.get(&full) == Some(&media))?;
            }
        }
        require(seen.contains("/"))?;
        if changed {
            out.set(name, edits.apply(input)?)?;
        }
        Ok(())
    }

    fn check_folders(&self, parts: &Parts) -> Result<()> {
        for (path, media) in &self.media {
            if path.ends_with('/') && !media.is_empty() {
                require(media.starts_with(ODF))?;
                let target = format!("{path}{CONTENT}");
                require(
                    parts.contains(&target)
                        && self.media.get(&target).is_some_and(|m| {
                            matches!(
                                m.as_str(),
                                "text/xml" | "application/xml" | "application/mathml+xml"
                            )
                        }),
                )?;
            }
        }
        Ok(())
    }

    fn object(&self, parts: &Parts, part: &str, node: Node<'_, '_>) -> Result<()> {
        require(
            !node
                .children()
                .any(|n| n.is_text() && n.text().is_some_and(|v| !v.trim().is_empty())),
        )?;
        let mut children = node.children().filter(Node::is_element);
        let Some(href) = node.attribute((XLINK, "href")) else {
            let child = children.next().ok_or(Error::Unrepresentable)?;
            require(children.next().is_none())?;
            if child.has_tag_name((OFFICE, "document")) {
                return check_body(child, child.attribute((OFFICE, "mimetype")));
            }
            return require(child.has_tag_name((MATH, "math")));
        };
        require(children.next().is_none() && !href.contains(['?', '#']))?;
        let Link::Internal(path) = link(part, href)? else {
            return Err(Error::Unrepresentable);
        };
        let directory = format!("{path}/");
        let folder = self
            .media
            .get(&directory)
            .is_some_and(|m| m.starts_with(ODF));
        if parts.contains(&path) {
            require(!folder && !href.ends_with('/') && self.media.contains_key(&path))?;
            return require(parts.bytes(&path)?.starts_with(b"PK\x03\x04"));
        }
        require(folder)
    }
}

fn check_body(root: Node<'_, '_>, media: Option<&str>) -> Result<()> {
    if root.has_tag_name((MATH, "math")) {
        return require(media.is_some_and(|m| m.strip_prefix(ODF) == Some("formula")));
    }
    require(
        root.attribute((OFFICE, "version"))
            .is_none_or(|v| matches!(v, "1.2" | "1.3" | "1.4")),
    )?;
    let mut bodies = root.children().filter(|n| n.has_tag_name((OFFICE, "body")));
    let mut elements = bodies
        .next()
        .ok_or(Error::Unrepresentable)?
        .children()
        .filter(Node::is_element);
    let content = elements.next().ok_or(Error::Unrepresentable)?;
    require(bodies.next().is_none() && elements.next().is_none())?;
    let name = content.tag_name();
    require(name.namespace() == Some(OFFICE))?;
    let expected = match name.name() {
        "drawing" => "graphics",
        kind @ ("text" | "spreadsheet" | "presentation" | "chart" | "formula") => kind,
        _ => return Err(Error::Unrepresentable),
    };
    if let Some(media) = media {
        let kind = media.strip_prefix(ODF).ok_or(Error::Unrepresentable)?;
        require(kind.strip_suffix("-template").unwrap_or(kind) == expected)?;
    }
    Ok(())
}

enum Link {
    Trigger,
    Internal(String),
    Other,
}

fn link(part: &str, href: &str) -> Result<Link> {
    let href = href.trim();
    require(!href.chars().any(char::is_control))?;
    let path = href.split(['?', '#']).next().unwrap_or_default();
    if path.is_empty() || path.starts_with('/') {
        return Ok(Link::Other);
    }
    let first = path.split('/').next().unwrap_or_default();
    let mut decoded = Vec::new();
    let head = if first.contains('%') {
        decode_uri(first, &mut decoded)?;
        std::str::from_utf8(&decoded).map_err(|_| Error::InvalidPackage)?
    } else {
        first
    };
    if let Some((scheme, _)) = head.split_once(':') {
        require(!scheme.chars().any(char::is_whitespace))?;
        return match scheme.to_ascii_lowercase().as_str() {
            "macro"
            | "vnd.sun.star.script"
            | "vnd.sun.star.basic"
            | "script"
            | "javascript"
            | "vbscript"
            | "basic" => Ok(Link::Trigger),
            "data" => Err(Error::Unrepresentable),
            name if name.starts_with("vnd.sun.star.") => Err(Error::Unrepresentable),
            _ if !first.starts_with(scheme) => Err(Error::Unrepresentable),
            _ => Ok(Link::Other),
        };
    }
    if matches!(path, "." | "./" | ".." | "../") {
        return Ok(Link::Other);
    }
    let relative = path.strip_suffix('/').unwrap_or(path);
    let resolved = match part.rsplit_once('/') {
        Some((folder, _)) => image_path(&format!("{folder}/{relative}"))?,
        None => image_path(relative)?,
    };
    let Some(resolved) = resolved else {
        return Ok(Link::Other);
    };
    require(valid_path(&resolved))?;
    if discarded(&resolved) {
        Ok(Link::Trigger)
    } else {
        Ok(Link::Internal(resolved))
    }
}

fn listener(node: Node<'_, '_>, part: &str) -> Result<bool> {
    if node.has_tag_name((SCRIPT, "event-listener")) {
        return Ok(true);
    }
    require(node.has_tag_name((PRESENTATION, "event-listener")))?;
    if node.has_attribute((SCRIPT, "macro-name")) {
        return Ok(true);
    }
    if let Some(href) = node.attribute((XLINK, "href"))
        && matches!(link(part, href)?, Link::Trigger)
    {
        return Ok(true);
    }
    match node.attribute((PRESENTATION, "action")) {
        Some("execute" | "verb" | "macro" | "script") => Ok(true),
        Some(
            "none" | "previous-page" | "next-page" | "first-page" | "last-page" | "hide" | "stop"
            | "show" | "fade-out" | "sound" | "last-visited-page",
        ) => Ok(false),
        _ => Err(Error::Unrepresentable),
    }
}

fn listeners(node: Node<'_, '_>, part: &str) -> Result<bool> {
    let mut remove = true;
    for child in node.children().filter(Node::is_element) {
        remove &= listener(child, part)?;
    }
    Ok(remove)
}

fn remove_element(node: Node<'_, '_>, part: &str) -> Result<bool> {
    match (node.tag_name().namespace(), node.tag_name().name()) {
        (Some(OFFICE), "scripts") => {
            let mut remove = true;
            for child in node.children().filter(Node::is_element) {
                if child.has_tag_name((OFFICE, "event-listeners")) {
                    remove &= listeners(child, part)?;
                } else {
                    require(child.has_tag_name((OFFICE, "script")))?;
                }
            }
            Ok(remove)
        }
        (Some(OFFICE), "event-listeners") => listeners(node, part),
        (Some(SCRIPT | PRESENTATION), "event-listener") => listener(node, part),
        (Some(OFFICE | TEXT), "script") | (Some(TABLE), "error-macro") => Ok(true),
        (Some(DRAW), "object-ole" | "applet" | "plugin" | "floating-frame")
        | (Some(OFFICE), "binary-data")
        | (Some(SCRIPT | LEGACY_SCRIPT | DSIG | DS), _)
        | (Some(SVG), "foreignObject" | "animate" | "animateTransform" | "set")
        | (
            _,
            "script" | "scripts" | "macro" | "error-macro" | "event-listener" | "event-listeners",
        ) => Err(Error::Unrepresentable),
        (_, "execute-macro") if !node.has_tag_name((TEXT, "execute-macro")) => {
            Err(Error::Unrepresentable)
        }
        _ => Ok(false),
    }
}

fn check_removed(node: Node<'_, '_>, part: &str) -> Result<()> {
    for removed in node.descendants().filter(Node::is_element) {
        require(!removed.has_attribute((XML, "id")) && !removed.has_attribute((DRAW, "id")))?;
        if removed.has_tag_name((TEXT, "script"))
            || removed.has_tag_name((SCRIPT, "event-listener"))
        {
            require(removed.first_element_child().is_none())?;
        }
        if removed.has_tag_name((TABLE, "error-macro")) {
            for child in removed.children().filter(Node::is_element) {
                require(
                    child.has_tag_name((OFFICE, "event-listeners")) && listeners(child, part)?,
                )?;
            }
        }
        if let Some(href) = removed.attribute((XLINK, "href"))
            && matches!(link(part, href)?, Link::Internal(_))
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

// Keep the original namespace declarations and styled children when disabling a link or field.
fn inert_container(node: Node<'_, '_>, part: &str, edits: &mut Edits) -> Result<()> {
    let replacement = match (node.tag_name().namespace(), node.tag_name().name()) {
        (Some(TEXT), "a" | "execute-macro") => "span",
        (Some(DRAW), "a") => "g",
        _ => return Err(Error::Unrepresentable),
    };
    for child in node
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "event-listeners")))
    {
        require(listeners(child, part)?)?;
    }
    let range = node.range();
    let source = &node.document().input_text()[range.clone()];
    let end = source
        .find([' ', '\t', '\r', '\n', '/', '>'])
        .ok_or(Error::InvalidXml)?;
    let start = end
        .checked_sub(node.tag_name().name().len())
        .ok_or(Error::InvalidXml)?;
    edits.replace(range.start + start..range.start + end, replacement.into());
    if !source.ends_with("/>") {
        let close = source.rfind("</").ok_or(Error::InvalidXml)?;
        let offset = range.start + close + 1;
        edits.replace(offset + start..offset + end, replacement.into());
    }
    for attr in node.attributes() {
        if matches!(
            (attr.namespace(), attr.name()),
            (Some(XLINK | SCRIPT), _)
                | (Some(TEXT), "name" | "visited-style-name")
                | (Some(OFFICE), "name" | "target-frame-name")
        ) {
            edits.replace(attr.range(), String::new());
        }
    }
    Ok(())
}

fn triggered(node: Node<'_, '_>, part: &str) -> Result<bool> {
    let mut active = node.has_tag_name((TEXT, "execute-macro"));
    for attr in node.attributes() {
        match (attr.namespace(), attr.name()) {
            (Some(XLINK), "href") => {
                active |= matches!(link(part, attr.value())?, Link::Trigger);
            }
            (Some(SCRIPT), "event-name") if node.has_tag_name((PRESENTATION, "event-listener")) => {
            }
            (Some(SCRIPT), "macro-name") => active = true,
            (Some(XML), "base")
            | (Some(SCRIPT | LEGACY_SCRIPT), _)
            | (_, "macro-name" | "macro" | "macroName" | "script-url" | "onload" | "onclick") => {
                return Err(Error::Unrepresentable);
            }
            (Some(RDF), "resource" | "about") | (_, "href" | "src" | "target-location") => {
                require(!matches!(link(part, attr.value())?, Link::Trigger))?;
            }
            (_, "formula" | "expression" | "condition") => {
                let value = attr.value().to_ascii_lowercase();
                require(
                    !["vnd.sun.star.script:", "macro:", "javascript:", "vbscript:"]
                        .into_iter()
                        .any(|s| value.contains(s)),
                )?;
                if attr.namespace() == Some(TABLE) && attr.name() != "condition" {
                    let (prefix, value) = attr
                        .value()
                        .split_once(":=")
                        .ok_or(Error::Unrepresentable)?;
                    require(node.lookup_namespace_uri(Some(prefix)) == Some(FORMULA))?;
                    crate::opc::triggers::check_formula(value)?;
                }
            }
            _ if node.tag_name().namespace() == Some(SVG) => {
                let name = attr.name().to_ascii_lowercase();
                require(
                    !name.starts_with("on")
                        && !attr.value().to_ascii_lowercase().contains("javascript:"),
                )?;
            }
            _ => {}
        }
    }
    Ok(active)
}

fn keep_extension(root: Node<'_, '_>, edited: &mut String) -> Result<()> {
    let parsed = parse(edited)?;
    if extension(root).is_none() || extension(parsed.root_element()).is_some() {
        return Ok(());
    }
    let mut prefix = "loext".to_owned();
    let mut n = 0;
    while root.lookup_namespace_uri(Some(&prefix)).is_some() {
        n += 1;
        prefix = format!("loext{n}");
    }
    let at = parsed
        .root_element()
        .attribute_node((OFFICE, "version"))
        .ok_or(Error::Unrepresentable)?
        .range()
        .start;
    edited.insert_str(at, &format!(r#"xmlns:{prefix}="{LOEXT}" "#));
    Ok(())
}

fn clean_xml(parts: &Parts, out: &mut Parts, catalog: &Catalog, part: &str) -> Result<()> {
    let input = parts.text(part)?;
    let doc = parse(input)?;
    let root = doc.root_element();
    let leaf = part.rsplit('/').next().ok_or(Error::InvalidPackage)?;
    if leaf == CONTENT {
        require(
            root.has_tag_name((OFFICE, "document-content")) || root.has_tag_name((MATH, "math")),
        )?;
        if part != CONTENT {
            let folder = part.strip_suffix(CONTENT).ok_or(Error::InvalidPackage)?;
            let media = catalog.media.get(folder).ok_or(Error::Unrepresentable)?;
            check_body(root, Some(media))?;
        }
    }
    let mut edits = Edits::default();
    let mut skip_until = 0;
    let mut changed = false;
    for node in doc.descendants() {
        if node.range().start < skip_until {
            continue;
        }
        require(!node.is_pi())?;
        if !node.is_element() {
            continue;
        }
        if remove_element(node, part)? {
            require(node != root)?;
            check_removed(node, part)?;
            skip_until = node.range().end;
            edits.replace(node.range(), String::new());
            changed = true;
            continue;
        }
        if node.has_tag_name((DRAW, "object")) {
            catalog.object(parts, part, node)?;
        }
        if triggered(node, part)? {
            inert_container(node, part, &mut edits)?;
            changed = true;
        }
    }
    if changed {
        let mut edited = edits.apply(input)?;
        if matches!(leaf, CONTENT | STYLES) && root.attribute((OFFICE, "version")) == Some("1.4") {
            keep_extension(root, &mut edited)?;
        }
        parse(&edited)?;
        out.set(part, edited)?;
    }
    Ok(())
}

pub(crate) fn clean(parts: &mut Parts) -> Result<()> {
    let (input, _) = inspect(parts)?;
    let mut out = parts.clone();
    let mut catalog = Catalog::default();
    catalog.manifest(parts, &mut out, INDEX, "")?;
    for name in parts.names() {
        require(valid_path(name))?;
        if discarded(name) {
            out.remove(name)?;
        } else if name != INDEX
            && let Some(base) = manifest_prefix(name)
        {
            catalog.manifest(parts, &mut out, name, base)?;
        }
    }
    catalog.check_folders(parts)?;
    for name in parts.names() {
        if !out.contains(name)
            || name == MIME
            || name.ends_with('/')
            || manifest_prefix(name).is_some()
        {
            continue;
        }
        let media = catalog.media.get(name).map(String::as_str);
        require(media.is_some() || name.starts_with("META-INF/") || name.contains("/META-INF/"))?;
        if xml_part(name, media.unwrap_or_default()) {
            clean_xml(parts, &mut out, &catalog, name)?;
        }
    }
    require(inspect(&out)? == (input, false))?;
    *parts = out;
    Ok(())
}
