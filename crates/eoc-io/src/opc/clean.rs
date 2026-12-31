use std::collections::{BTreeMap, BTreeSet};

use roxmltree::Node;

use super::{CONTENT_TYPES, NS, Opc, TYPES, declaration, main_type, relationship};
use crate::xml::{Edits, decode_uri, parse};
use crate::{Conformance, Error, Input, Parts, Result};

const RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";
const OFFICE: &str = "http://schemas.microsoft.com/office/";

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Kind {
    Project,
    Data,
    ProjectSignature,
    Origin,
    Signature,
    Certificate,
    Ribbon,
}

pub(crate) fn media_type(content: &str) -> Result<Option<Kind>> {
    let lower = content.to_ascii_lowercase();
    Ok(Some(match lower.as_str() {
        "application/vnd.ms-office.vbaproject" => Kind::Project,
        "application/vnd.ms-word.vbadata+xml" => Kind::Data,
        "application/vnd.ms-office.vbaprojectsignature"
        | "application/vnd.ms-office.vbaprojectsignatureagile"
        | "application/vnd.ms-office.vbaprojectsignaturev3" => Kind::ProjectSignature,
        "application/vnd.openxmlformats-package.digital-signature-origin" => Kind::Origin,
        "application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml" => {
            Kind::Signature
        }
        "application/vnd.openxmlformats-package.digital-signature-certificate" => Kind::Certificate,
        _ if lower.starts_with("application/vnd.ms-office.vba")
            || lower.starts_with("application/vnd.ms-word.vba")
            || lower.starts_with("application/vnd.openxmlformats-package.digital-signature-")
            || lower.contains("macrosheet")
            || lower.contains("macroenabled")
                && lower.ends_with(".main+xml")
                && !CONTENT_TYPES.iter().any(|types| types.3 == content) =>
        {
            return Err(Error::Unrepresentable);
        }
        _ => return Ok(None),
    }))
}

pub(crate) fn relation_type(uri: &str) -> Result<Option<Kind>> {
    if let Some(suffix) = uri.strip_prefix(OFFICE) {
        return Ok(Some(match suffix {
            "2006/relationships/vbaProject" => Kind::Project,
            "2006/relationships/wordVbaData" => Kind::Data,
            "2006/relationships/vbaProjectSignature"
            | "2006/relationships/vbaProjectSignatureAgile"
            | "2014/relationships/vbaProjectSignatureAgile"
            | "2006/relationships/vbaProjectSignatureV3"
            | "2020/07/relationships/vbaProjectSignatureV3" => Kind::ProjectSignature,
            "2006/relationships/ui/extensibility" | "2007/relationships/ui/extensibility" => {
                Kind::Ribbon
            }
            _ => {
                let lower = suffix.to_ascii_lowercase();
                if lower.contains("vba")
                    || lower.contains("macrosheet")
                    || lower.ends_with("/ui/extensibility")
                {
                    return Err(Error::Unrepresentable);
                }
                return Ok(None);
            }
        }));
    }
    for namespace in [
        relationship::NS,
        "http://schemas.microsoft.com/package/2006/relationships",
    ] {
        if let Some(suffix) = uri
            .strip_prefix(namespace)
            .and_then(|s| s.strip_prefix("/digital-signature/"))
        {
            return Ok(Some(match suffix {
                "origin" => Kind::Origin,
                "signature" => Kind::Signature,
                "certificate" => Kind::Certificate,
                _ => return Err(Error::Unrepresentable),
            }));
        }
    }
    Ok(None)
}

fn xml_kind(root: Node<'_, '_>) -> Result<Option<Kind>> {
    let tag = root.tag_name();
    match (
        tag.namespace().and_then(|s| s.strip_prefix(OFFICE)),
        tag.name(),
    ) {
        (Some("2006/01/customui" | "2007/10/customui" | "2009/07/customui"), "customUI") => {
            Ok(Some(Kind::Ribbon))
        }
        (Some("word/2006/wordml"), "vbaSuppData") => Ok(Some(Kind::Data)),
        (Some("excel/2006/main"), "macrosheet") => Err(Error::Unrepresentable),
        _ => Ok(None),
    }
}

fn metadata(root: Node<'_, '_>) -> Result<()> {
    let non_space = |n: Node<'_, '_>| n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty());
    if root.attributes().next().is_some() || root.children().any(non_space) {
        return Err(Error::Unrepresentable);
    }
    for node in root.children().filter(Node::is_element) {
        let attrs: &[&str] = if root.has_tag_name((NS, "Types")) {
            if node.has_tag_name((NS, "Default")) {
                &["Extension", "ContentType"]
            } else if node.has_tag_name((NS, "Override")) {
                &["PartName", "ContentType"]
            } else {
                return Err(Error::Unrepresentable);
            }
        } else if root.has_tag_name((relationship::NS, "Relationships"))
            && node.has_tag_name((relationship::NS, "Relationship"))
        {
            &["Id", "Type", "Target", "TargetMode"]
        } else {
            return Err(Error::Unrepresentable);
        };
        if node.children().any(|n| n.is_element() || non_space(n))
            || node.attributes().any(|a| {
                a.namespace().is_some()
                    || !attrs.contains(&a.name())
                    || a.value().trim() != a.value()
                    || a.value().is_empty()
            })
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Types<'a> {
    specific: BTreeMap<&'a str, &'a str>,
    defaults: BTreeMap<String, &'a str>,
}

impl<'a> Types<'a> {
    pub(crate) fn read(root: Node<'a, '_>, parts: &Parts) -> Result<Self> {
        metadata(root)?;
        let mut types = Self::default();
        let mut names = BTreeSet::new();
        for node in root.children().filter(Node::is_element) {
            let content = node.attribute("ContentType").ok_or(Error::InvalidPackage)?;
            if !content.is_ascii() || content.contains([';', ' ', '\t', '\n', '\r']) {
                return Err(Error::Unrepresentable);
            }
            if node.has_tag_name((NS, "Override")) {
                let path = part_name(node)?;
                if !names.insert(path.to_ascii_lowercase())
                    || !parts.contains(path) && media_type(content)?.is_none()
                    || path == TYPES
                    || path.ends_with('/')
                {
                    return Err(Error::Unrepresentable);
                }
                types.specific.insert(path, content);
            } else {
                let ext = node.attribute("Extension").ok_or(Error::InvalidPackage)?;
                if ext.contains(['.', '/', '\\'])
                    || types
                        .defaults
                        .insert(ext.to_ascii_lowercase(), content)
                        .is_some()
                {
                    return Err(Error::Unrepresentable);
                }
            }
        }
        Ok(types)
    }

    pub(crate) fn get(&self, name: &str) -> Result<&str> {
        self.specific
            .get(name)
            .or_else(|| self.defaults.get(&extension(name)?))
            .copied()
            .ok_or(Error::Unrepresentable)
    }
}

fn extension(name: &str) -> Option<String> {
    Some(
        name.rsplit('/')
            .next()?
            .rsplit_once('.')?
            .1
            .to_ascii_lowercase(),
    )
}

fn part_name<'a>(node: Node<'a, '_>) -> Result<&'a str> {
    node.attribute("PartName")
        .and_then(|s| s.strip_prefix('/'))
        .filter(|s| !s.is_empty())
        .ok_or(Error::InvalidPackage)
}

#[derive(Default)]
struct Plan {
    active: bool,
    removed: BTreeSet<String>,
    edits: BTreeMap<String, Edits>,
}

impl Plan {
    fn empty(&self) -> bool {
        self.removed.is_empty() && self.edits.is_empty()
    }

    fn edit(&mut self, path: &str) -> &mut Edits {
        self.edits.entry(path.into()).or_default()
    }

    fn apply(self, parts: &Parts) -> Result<Parts> {
        let mut out = parts.clone();
        for name in self.removed {
            out.remove(&name)?;
        }
        for (name, edits) in self.edits {
            if out.contains(&name) {
                out.set(&name, edits.apply(parts.text(&name)?)?)?;
            }
        }
        Ok(out)
    }
}

type Active = BTreeMap<String, Kind>;

pub(crate) fn check_external(target: &str) -> Result<()> {
    let head = target
        .split(['/', '\\', '?', '#'])
        .next()
        .unwrap_or_default();
    let mut bytes = Vec::new();
    decode_uri(head, &mut bytes)?;
    let head = std::str::from_utf8(&bytes).map_err(|_| Error::Unrepresentable)?;
    let Some((scheme, _)) = head.split_once(':') else {
        return Ok(());
    };
    let scheme: String = scheme
        .chars()
        .filter(|c| !c.is_whitespace() && !c.is_control() && *c != '\u{feff}')
        .collect();
    if matches!(
        scheme.to_ascii_lowercase().as_str(),
        "script"
            | "macro"
            | "vnd.sun.star.script"
            | "vnd.sun.star.macro"
            | "vnd.sun.star.basic"
            | "javascript"
            | "jscript"
            | "vbscript"
            | "vba"
            | "basic"
            | "ppaction"
            | "shell"
            | "powershell"
            | "cmd"
            | "data"
    ) {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn relationships(book: &Opc<'_>, plan: &mut Plan) -> Result<Active> {
    let mut active = Active::new();
    for (from, links) in &book.links {
        if !from.is_empty()
            && (!book.parts.contains(from)
                || from == TYPES
                || from.ends_with('/')
                || from.ends_with(".rels"))
        {
            return Err(Error::Unrepresentable);
        }
        let path = relationship::path(from);
        let doc = parse(book.xml(&path)?)?;
        let root = doc.root_element();
        metadata(root)?;
        let mut removed = 0;
        for node in root.children().filter(Node::is_element) {
            let id = node.attribute("Id").ok_or(Error::InvalidPackage)?;
            let link = links.get(id).ok_or(Error::InvalidPackage)?;
            if link.kind.chars().any(char::is_whitespace) || id.chars().any(char::is_whitespace) {
                return Err(Error::Unrepresentable);
            }
            if link.external {
                check_external(&link.target)?;
            }
            let Some(kind) = relation_type(&link.kind)? else {
                continue;
            };
            let target = link.internal(from, book.parts)?;
            if target == book.main
                || target == TYPES
                || target.ends_with(".rels")
                || target.ends_with('/')
                || active
                    .insert(target, kind)
                    .is_some_and(|prior| prior != kind)
            {
                return Err(Error::Unrepresentable);
            }
            plan.edit(&path).replace(node.range(), String::new());
            removed += 1;
        }
        if removed > 0 && removed == links.len() {
            plan.removed.insert(path);
        }
    }
    Ok(active)
}

fn check_references(book: &Opc<'_>, name: &str, root: Node<'_, '_>) -> Result<()> {
    let links = book.links.get(name);
    for node in root.descendants().filter(Node::is_element) {
        for attr in node.attributes() {
            let related = [Conformance::Strict, Conformance::Transitional]
                .iter()
                .any(|class| attr.namespace() == Some(class.rel()))
                || (attr.namespace() == Some("urn:schemas-microsoft-com:office:office")
                    && attr.name() == "relid");
            if related
                && !attr.value().is_empty()
                && links.is_none_or(|entries| !entries.contains_key(attr.value()))
            {
                return Err(Error::Unrepresentable);
            }
        }
    }
    Ok(())
}

fn check_name(name: &str, names: &mut BTreeSet<String>) -> Result<String> {
    let mut decoded = Vec::new();
    decode_uri(name, &mut decoded)?;
    let value = std::str::from_utf8(&decoded).map_err(|_| Error::Unrepresentable)?;
    let path = value.to_ascii_lowercase();
    if value.contains(['\\', '?', '#', ':'])
        || value.chars().any(char::is_control)
        || value.split('/').count() != name.split('/').count()
        || value.split('/').any(|s| s.ends_with('.'))
        || !names.insert(path.clone())
    {
        return Err(Error::Unrepresentable);
    }
    Ok(path)
}

fn parts_to_remove(book: &Opc<'_>, types: &Types<'_>, active: &mut Active) -> Result<()> {
    let rels: BTreeSet<_> = book.links.keys().map(|s| relationship::path(s)).collect();
    let mut names = BTreeSet::new();
    for name in book.parts.names().filter(|s| !s.ends_with('/')) {
        let path = check_name(name, &mut names)?;
        if name == TYPES {
            continue;
        }
        let content = types.get(name)?;
        let lower = content.to_ascii_lowercase();
        if rels.contains(name) {
            if lower != RELS {
                return Err(Error::Unrepresentable);
            }
            continue;
        }
        if lower == RELS || path.ends_with(".rels") || path.split('/').any(|s| s == "_rels") {
            return Err(Error::Unrepresentable);
        }
        if CONTENT_TYPES.iter().any(|t| t.3 == content) && name != book.main {
            return Err(Error::Unrepresentable);
        }
        let mut kind = media_type(content)?;
        if kind.is_none()
            && (lower.ends_with("+xml")
                || matches!(lower.as_str(), "application/xml" | "text/xml")
                || path.ends_with(".xml")
                || path.ends_with(".vml"))
        {
            let doc = parse(book.xml(name)?)?;
            let root = doc.root_element();
            kind = xml_kind(root)?;
            if kind.is_none() {
                check_references(book, name, root)?;
            }
        }
        if let Some(marked) = active.get(name) {
            if kind.as_ref() != Some(marked)
                && !(kind.is_none()
                    && lower == "application/octet-stream"
                    && matches!(
                        marked,
                        Kind::Project | Kind::ProjectSignature | Kind::Certificate
                    ))
            {
                return Err(Error::Unrepresentable);
            }
        } else if let Some(kind) = kind {
            active.insert(name.into(), kind);
        } else if path.starts_with("_xmlsignatures/")
            || matches!(
                path.rsplit('/').next(),
                Some(
                    "vbaproject.bin"
                        | "vbaprojectsignature.bin"
                        | "vbaprojectsignatureagile.bin"
                        | "vbaprojectsignaturev3.bin"
                        | "vbadata.xml"
                )
            )
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn target(book: &Opc<'_>, from: &str, link: &relationship::Relation) -> Result<String> {
    let Some((path, fragment)) = link.target.split_once('#') else {
        return link.internal(from, book.parts);
    };
    if fragment.is_empty() || from.is_empty() {
        return Err(Error::Unrepresentable);
    }
    if path.is_empty() {
        return Ok(from.into());
    }
    relationship::Relation {
        target: path.into(),
        kind: String::new(),
        external: false,
    }
    .internal(from, book.parts)
}

fn dependencies(book: &Opc<'_>, types: &Types<'_>, active: &Active, plan: &mut Plan) -> Result<()> {
    let mut icons = BTreeSet::new();
    let mut retained = BTreeSet::new();
    for (from, links) in &book.links {
        for link in links.values() {
            if link.external || relation_type(&link.kind)?.is_some() {
                continue;
            }
            let name = target(book, from, link)?;
            if active.contains_key(&name)
                || name == TYPES
                || name.ends_with(".rels")
                || name.ends_with('/')
            {
                return Err(Error::Unrepresentable);
            }
            if let Some(kind) = active.get(from) {
                if *kind != Kind::Ribbon
                    || !link.matches(book.class, "image")
                    || !types.get(&name)?.to_ascii_lowercase().starts_with("image/")
                {
                    return Err(Error::Unrepresentable);
                }
                icons.insert(name);
            } else {
                retained.insert(name);
            }
        }
    }
    for icon in icons.difference(&retained) {
        if book.links.contains_key(icon) {
            return Err(Error::Unrepresentable);
        }
        plan.removed.insert(icon.clone());
    }
    for name in active.keys() {
        if book.links.contains_key(name) {
            plan.removed.insert(relationship::path(name));
        }
        plan.removed.insert(name.clone());
    }
    Ok(())
}

fn declarations(book: &Opc<'_>, root: Node<'_, '_>, plan: &mut Plan) -> Result<()> {
    let main = declaration(root, book.main)?;
    let mut removed = BTreeSet::new();
    let mut retained = BTreeSet::new();
    for name in book
        .parts
        .names()
        .filter(|s| *s != TYPES && !s.ends_with('/'))
    {
        if let Some(ext) = extension(name) {
            if plan.removed.contains(name) {
                removed.insert(ext);
            } else {
                retained.insert(ext);
            }
        }
    }
    for node in root.children().filter(Node::is_element) {
        let attr = node
            .attribute_node("ContentType")
            .ok_or(Error::InvalidPackage)?;
        if CONTENT_TYPES.iter().any(|t| t.3 == attr.value()) {
            if node != main {
                return Err(Error::Unrepresentable);
            }
            plan.edit(TYPES)
                .replace(attr.range_value(), main_type(book.input.app()).into());
            continue;
        }
        let remove = if node.has_tag_name((NS, "Override")) {
            plan.removed.contains(part_name(node)?)
        } else {
            let ext = node
                .attribute("Extension")
                .ok_or(Error::InvalidPackage)?
                .to_ascii_lowercase();
            removed.contains(&ext) && !retained.contains(&ext)
        };
        if remove || media_type(attr.value())?.is_some() {
            plan.edit(TYPES).replace(node.range(), String::new());
        }
    }
    Ok(())
}

fn inspect(parts: &Parts) -> Result<(Plan, Input)> {
    let book = Opc::open(parts)?;
    let doc = parse(parts.text(TYPES)?)?;
    let root = doc.root_element();
    let types = Types::read(root, parts)?;
    let mut plan = Plan::default();
    let mut active = relationships(&book, &mut plan)?;
    parts_to_remove(&book, &types, &mut active)?;
    plan.active = book.has_macros
        || active.values().any(|kind| {
            matches!(
                kind,
                Kind::Project | Kind::ProjectSignature | Kind::Data | Kind::Ribbon
            )
        });
    dependencies(&book, &types, &active, &mut plan)?;
    declarations(&book, root, &mut plan)?;
    if plan.empty() && (book.has_macros || book.signed) {
        return Err(Error::Unrepresentable);
    }
    Ok((plan, book.input))
}

fn cleaned(parts: &Parts) -> Result<Option<(Parts, bool)>> {
    let (plan, input) = inspect(parts)?;
    if plan.empty() {
        return Ok(None);
    }
    let active = plan.active;
    let out = plan.apply(parts)?;
    let (remaining, actual) = inspect(&out)?;
    let expected = match input {
        Input::MacroEnabled(app) => Input::Document(app.default_format()),
        other => other,
    };
    if !remaining.empty() || actual != expected {
        return Err(Error::Unrepresentable);
    }
    Ok(Some((out, active)))
}

pub(crate) fn clean(parts: &mut Parts) -> Result<bool> {
    if let Some((out, active)) = cleaned(parts).map_err(|err| match err {
        Error::Limit | Error::Memory(_) => err,
        _ => Error::Unrepresentable,
    })? {
        *parts = out;
        return Ok(active);
    }
    Ok(false)
}

#[cfg(test)]
mod tests;
