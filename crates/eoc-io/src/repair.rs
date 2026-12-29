use std::collections::BTreeSet;

use roxmltree::Node;

use crate::opc::relationship::NS as RELS;
use crate::xml::{Edits, escape, parse};
use crate::{Conformance, DocumentApp, Error, Package, Parts, Result, odf, opc};

const ROOT: &str = "_rels/.rels";

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Repair {
    RestoreOfficeDocumentRelationship {
        part: &'static str,
        created_part: bool,
        id: String,
        target: String,
        conformance: Conformance,
    },
    RestoreMimetype {
        part: &'static str,
        media_type: String,
    },
}

#[derive(Debug, Eq, PartialEq)]
pub struct RepairedCopy {
    pub bytes: Vec<u8>,
    pub repairs: Vec<Repair>,
}

pub fn repair_copy(bytes: &[u8]) -> Result<RepairedCopy> {
    Parts::read(bytes)
        .and_then(repair)
        .inspect_err(|code| eprintln!("stage=repair_copy size={} code={code:?}", bytes.len()))
}

fn repair(mut parts: Parts) -> Result<RepairedCopy> {
    let item = match (
        parts.contains(opc::TYPES),
        parts.contains(odf::INDEX),
        parts.contains(odf::MIME),
    ) {
        (true, false, false) => restore_relationship(&mut parts)?,
        (false, true, false) if !parts.contains(ROOT) => restore_mimetype(&mut parts)?,
        _ => return Err(Error::InvalidPackage),
    };
    let bytes = parts.encode()?;
    let (package, document) = Package::open(&bytes)?;
    if document.is_read_only() {
        return Err(Error::ReadOnly);
    }
    if package.input().app() == DocumentApp::Show {
        parts.check_show_comment()?;
        package.check_show_comment()?;
    }
    Ok(RepairedCopy {
        bytes,
        repairs: vec![item],
    })
}

fn restore_mimetype(parts: &mut Parts) -> Result<Repair> {
    const SCRIPT: &str = "urn:oasis:names:tc:opendocument:xmlns:script:1.0";
    let index = parse(parts.text(odf::INDEX)?)?;
    let root = index.root_element();
    let media_type = odf::manifest_entry(root, "/")?
        .attribute((odf::MANIFEST, "media-type"))
        .filter(|s| !s.is_empty() && s.is_ascii())
        .ok_or(Error::InvalidPackage)?
        .to_owned();
    if root.children().any(|n| {
        n.has_tag_name((odf::MANIFEST, "file-entry"))
            && matches!(
                n.attribute((odf::MANIFEST, "full-path")),
                Some(odf::MIME | odf::INDEX)
            )
    }) {
        return Err(Error::InvalidPackage);
    }
    for name in parts.names() {
        if name.starts_with("Basic/") || name.starts_with("Scripts/") {
            return Err(Error::ReadOnly);
        }
        if matches!(name, odf::CONTENT | odf::STYLES)
            && parse(parts.text(name)?)?.descendants().any(|n| {
                n.has_tag_name((odf::OFFICE, "script"))
                    || n.has_tag_name((odf::TEXT, "script"))
                    || n.has_tag_name((SCRIPT, "event-listener"))
            })
        {
            return Err(Error::ReadOnly);
        }
    }
    parts.add(odf::MIME, media_type.clone())?;
    Ok(Repair::RestoreMimetype {
        part: odf::MIME,
        media_type,
    })
}

fn main_part(parts: &Parts) -> Result<(String, Conformance)> {
    let types = parse(parts.text(opc::TYPES)?)?;
    let root = types.root_element();
    if opc::declaration(root, ROOT)?.attribute("ContentType")
        != Some("application/vnd.openxmlformats-package.relationships+xml")
    {
        return Err(Error::InvalidPackage);
    }
    let mut main = None;
    let mut overrides = BTreeSet::new();
    for node in root.children().filter(Node::is_element) {
        let kind = node.attribute("ContentType").ok_or(Error::InvalidPackage)?;
        let lower = kind.to_ascii_lowercase();
        if lower.contains(".macroenabled")
            || lower.starts_with("application/vnd.ms-office.vbaproject")
            || lower.starts_with("application/vnd.openxmlformats-package.digital-signature-")
        {
            return Err(Error::ReadOnly);
        }
        if node.has_tag_name((opc::NS, "Override")) {
            let path = node
                .attribute("PartName")
                .and_then(|s| s.strip_prefix('/'))
                .ok_or(Error::InvalidPackage)?;
            if !overrides.insert(path) {
                return Err(Error::InvalidPackage);
            }
        } else if !node.has_tag_name((opc::NS, "Default")) {
            return Err(Error::Unsupported);
        }
        if opc::CONTENT_TYPES
            .iter()
            .any(|&(_, native, template, _)| kind == native || kind == template)
        {
            if main.replace(node).is_some() {
                return Err(Error::InvalidPackage);
            }
        } else if lower.ends_with(".main+xml") {
            return Err(Error::Unsupported);
        }
    }
    let main = main.ok_or(Error::InvalidPackage)?;
    let target = if main.has_tag_name((opc::NS, "Override")) {
        main.attribute("PartName")
            .and_then(|s| s.strip_prefix('/'))
            .ok_or(Error::InvalidPackage)?
    } else {
        let extension = main.attribute("Extension").ok_or(Error::InvalidPackage)?;
        let mut names = parts.names().filter(|name| {
            *name != opc::TYPES
                && !overrides.contains(*name)
                && name
                    .rsplit_once('.')
                    .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(extension))
        });
        let first = names.next().ok_or(Error::InvalidPackage)?;
        if names.next().is_some() {
            return Err(Error::InvalidPackage);
        }
        first
    };
    let xml = parse(parts.text(target)?)?;
    let ns = xml
        .root_element()
        .tag_name()
        .namespace()
        .ok_or(Error::InvalidPackage)?;
    let class = [Conformance::Strict, Conformance::Transitional]
        .into_iter()
        .find(|c| [c.word(), c.sheet(), c.presentation()].contains(&ns))
        .ok_or(Error::InvalidPackage)?;
    Ok((target.to_owned(), class))
}

fn restore_relationship(parts: &mut Parts) -> Result<Repair> {
    if parts.names().any(|name| {
        name.starts_with("_xmlsignatures/")
            || name.rsplit('/').next().is_some_and(|file| {
                file.eq_ignore_ascii_case("vbaProject.bin")
                    || file.eq_ignore_ascii_case("vbaProjectSignature.bin")
            })
    }) {
        return Err(Error::ReadOnly);
    }
    let (target, conformance) = main_part(parts)?;
    let created_part = !parts.contains(ROOT);
    let empty = format!(r#"<Relationships xmlns="{RELS}"/>"#);
    let source = if created_part {
        &empty
    } else {
        parts.text(ROOT)?
    };
    let tree = parse(source)?;
    let root = tree.root_element();
    if !root.has_tag_name((RELS, "Relationships")) {
        return Err(Error::InvalidPackage);
    }
    let mut ids = BTreeSet::new();
    for rel in root.children().filter(Node::is_element) {
        let kind = rel.attribute("Type").ok_or(Error::InvalidPackage)?;
        if !rel.has_tag_name((RELS, "Relationship"))
            || kind.ends_with("/officeDocument")
            || !ids.insert(rel.attribute("Id").ok_or(Error::InvalidPackage)?)
        {
            return Err(Error::InvalidPackage);
        }
    }
    let id = (1..=ids.len() + 1)
        .map(|n| format!("rId{n}"))
        .find(|id| !ids.contains(id.as_str()))
        .ok_or(Error::Limit)?;
    let mut edits = Edits::default();
    edits.append(
        root,
        format!(
            r#"<Relationship xmlns="{RELS}" Id="{id}" Type="{}/officeDocument" Target="/{}"/>"#,
            conformance.rel(),
            escape(&target)?
        ),
    )?;
    let xml = edits.apply(source)?;
    if created_part {
        parts.add(ROOT, xml)?;
    } else {
        parts.set(ROOT, xml)?;
    }
    Ok(Repair::RestoreOfficeDocumentRelationship {
        part: ROOT,
        created_part,
        id,
        target,
        conformance,
    })
}
