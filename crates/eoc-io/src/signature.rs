use std::collections::BTreeSet;

use roxmltree::Node;

use crate::odf::clean::{DS, DSIG};
use crate::opc::clean::{Kind, Types, media_type, relation_type};
use crate::opc::{Opc, TYPES, relationship};
use crate::xml::{Edits, decode_uri, parse};
use crate::{Error, Parts, Result, odf, opc};

#[cfg(test)]
mod tests;

const ROOT: &str = "_rels/.rels";

fn marker(path: &str, odf: bool) -> bool {
    let mut decoded = Vec::new();
    let path = if path.contains('%') && decode_uri(path, &mut decoded).is_ok() {
        str::from_utf8(&decoded).unwrap_or(path)
    } else {
        path
    };
    let mut segments = path
        .trim()
        .split('/')
        .skip_while(|s| matches!(*s, "" | "." | ".."));
    let first = segments.next().unwrap_or_default();
    if odf {
        first.eq_ignore_ascii_case("META-INF")
            && segments.any(|s| s.to_ascii_lowercase().contains("signatures"))
    } else {
        first.eq_ignore_ascii_case("_xmlsignatures") && segments.next().is_some()
    }
}

pub(crate) fn present(parts: &Parts) -> Result<bool> {
    let odf = match (parts.contains(odf::MIME), parts.contains(TYPES)) {
        (true, false) => true,
        (false, true) => false,
        _ => return Err(Error::InvalidPackage),
    };
    if parts.names().any(|n| !n.ends_with('/') && marker(n, odf)) {
        return Ok(true);
    }
    let index = if odf { odf::INDEX } else { TYPES };
    let tree = parse(parts.text(index)?)?;
    let found =
        tree.descendants()
            .flat_map(|n| n.attributes())
            .any(|attr| match (odf, attr.name()) {
                (true, "full-path") | (false, "PartName") => marker(attr.value(), odf),
                (false, "ContentType") => attr
                    .value()
                    .trim()
                    .to_ascii_lowercase()
                    .starts_with("application/vnd.openxmlformats-package.digital-signature-"),
                _ => false,
            });
    if found || odf {
        return Ok(found);
    }
    for name in parts.names().filter(|n| relationship::source(n).is_some()) {
        let tree = parse(parts.text(name)?)?;
        for node in tree.descendants().filter(Node::is_element) {
            if node
                .attribute("Type")
                .is_some_and(|uri| uri.to_ascii_lowercase().contains("/digital-signature/"))
                || (node.attribute("TargetMode") != Some("External")
                    && node.attribute("Target").is_some_and(|s| marker(s, false)))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Error::Unrepresentable)
}

// Only identify the XML envelope. Neither signature values nor certificates establish trust here.
fn envelope(root: Node<'_, '_>) -> Result<()> {
    require(root.has_tag_name((DS, "Signature")))?;
    let mut children = root.children().filter(Node::is_element);
    require(
        children
            .next()
            .is_some_and(|n| n.has_tag_name((DS, "SignedInfo"))),
    )?;
    require(children.next().is_some_and(|n| {
        n.has_tag_name((DS, "SignatureValue"))
            && n.first_element_child().is_none()
            && n.text().is_some_and(|s| !s.trim().is_empty())
    }))?;
    let mut rest = children.peekable();
    rest.next_if(|n| n.has_tag_name((DS, "KeyInfo")));
    require(rest.all(|n| n.has_tag_name((DS, "Object"))))
}

fn odf_signatures(source: &Parts, out: &mut Parts) -> Result<BTreeSet<String>> {
    require(!odf::has_macros(source)?)?;
    let mut removed = BTreeSet::new();
    for path in source.names().filter(|name| marker(name, true)) {
        let name = path
            .strip_prefix("META-INF/")
            .ok_or(Error::Unrepresentable)?;
        require(
            !name.contains('/')
                && name.contains("signatures")
                && name.ends_with(".xml")
                && name != "macrosignatures.xml",
        )?;
        let doc = parse(source.text(path)?)?;
        let root = doc.root_element();
        require(root.has_tag_name((DSIG, "document-signatures")))?;
        require(root.first_element_child().is_some())?;
        for child in root.children().filter(Node::is_element) {
            envelope(child)?;
        }
        removed.insert(path.to_owned());
    }
    require(!removed.is_empty())?;
    let index = source.text(odf::INDEX)?;
    let doc = parse(index)?;
    let mut edits = Edits::default();
    for entry in doc.root_element().children().filter(Node::is_element) {
        let path = entry
            .attribute((odf::MANIFEST, "full-path"))
            .ok_or(Error::InvalidPackage)?;
        if !marker(path, true) {
            continue;
        }
        require(removed.contains(path))?;
        require(
            entry
                .children()
                .all(|n| n.is_text() && n.text().is_none_or(|s| s.trim().is_empty())),
        )?;
        require(matches!(
            entry.attribute((odf::MANIFEST, "media-type")),
            Some("" | "text/xml" | "application/xml")
        ))?;
        require(entry.attributes().all(|a| {
            a.namespace() == Some(odf::MANIFEST)
                && matches!(a.name(), "full-path" | "media-type" | "version" | "size")
        }))?;
        edits.replace(entry.range(), String::new());
    }
    odf::clean::clean(out)?;
    require(out.text(odf::INDEX)? == edits.apply(index)?)?;
    Ok(removed)
}

fn opc_signatures(source: &Parts, out: &mut Parts) -> Result<BTreeSet<String>> {
    let book = Opc::open(source)?;
    require(!book.has_macros)?;
    let index = source.text(TYPES)?;
    let doc = parse(index)?;
    let root = doc.root_element();
    let types = Types::read(root, source)?;
    let mut origin = None;
    for link in book.links.get("").ok_or(Error::InvalidPackage)?.values() {
        if let Some(kind) = relation_type(&link.kind)? {
            require(kind == Kind::Origin && origin.is_none())?;
            origin = Some(link.internal("", source)?);
        }
    }
    let origin = origin.ok_or(Error::Unrepresentable)?;
    require(media_type(types.get(&origin)?)? == Some(Kind::Origin))?;
    require(source.bytes(&origin)?.is_empty())?;
    let mut removed = BTreeSet::from([origin.clone(), relationship::path(&origin)]);
    let signatures = book.links.get(&origin).ok_or(Error::Unrepresentable)?;
    require(!signatures.is_empty())?;
    for link in signatures.values() {
        require(relation_type(&link.kind)? == Some(Kind::Signature))?;
        let name = link.internal(&origin, source)?;
        require(removed.insert(name.clone()))?;
        require(media_type(types.get(&name)?)? == Some(Kind::Signature))?;
        envelope(parse(source.text(&name)?)?.root_element())?;
        if let Some(certs) = book.links.get(&name) {
            require(!certs.is_empty())?;
            removed.insert(relationship::path(&name));
            for cert in certs.values() {
                require(relation_type(&cert.kind)? == Some(Kind::Certificate))?;
                let path = cert.internal(&name, source)?;
                require(media_type(types.get(&path)?)? == Some(Kind::Certificate))?;
                require(!source.bytes(&path)?.is_empty() && !book.links.contains_key(&path))?;
                removed.insert(path);
            }
        }
    }
    require(!opc::clean::clean(out)?)?;
    let mut edits = Edits::default();
    let mut defaults = BTreeSet::new();
    let mut overrides = BTreeSet::new();
    for node in root.children().filter(Node::is_element) {
        let content = node.attribute("ContentType").ok_or(Error::InvalidPackage)?;
        let kind = media_type(content)?;
        require(matches!(
            kind,
            None | Some(Kind::Origin | Kind::Signature | Kind::Certificate)
        ))?;
        if let Some(name) = node.attribute("PartName").and_then(|s| s.strip_prefix('/')) {
            if !removed.contains(name) {
                require(kind.is_none())?;
                continue;
            }
            overrides.insert(name);
        } else if kind.is_some() {
            let ext = node.attribute("Extension").ok_or(Error::InvalidPackage)?;
            defaults.insert(ext.to_ascii_lowercase());
        } else {
            continue;
        }
        edits.replace(node.range(), String::new());
    }
    for name in &removed {
        if !overrides.contains(name.as_str())
            && let Some((_, ext)) = name.rsplit_once('.')
        {
            defaults.remove(&ext.to_ascii_lowercase());
        }
    }
    require(defaults.is_empty())?;
    out.set(TYPES, edits.apply(index)?)?;
    Ok(removed)
}

pub(crate) fn strip(source: &Parts) -> Result<Parts> {
    if !present(source)? {
        return Err(Error::Unsupported);
    }
    let mut out = source.clone();
    let odf = source.contains(odf::MIME);
    let removed = if odf {
        odf_signatures(source, &mut out)?
    } else {
        opc_signatures(source, &mut out)?
    };
    for name in source.names() {
        if removed.contains(name) {
            require(!out.contains(name))?;
        } else if !(odf && name == odf::INDEX || !odf && matches!(name, ROOT | TYPES)) {
            require(source.unchanged(&out, name))?;
        }
    }
    require(!present(&out)?)?;
    Ok(out)
}
