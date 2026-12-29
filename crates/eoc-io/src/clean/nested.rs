use crate::opc::relationship;
use crate::xml::{Edits, escape, parse};
use crate::{Error, FileFormat, Input, Parts, Result, odf, opc, xml};

const TYPES: [(&str, &str, &str); 3] = [
    (
        "application/vnd.ms-word.document.macroEnabled.12",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "application/vnd.oasis.opendocument.text",
    ),
    (
        "application/vnd.ms-excel.sheet.macroEnabled.12",
        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "application/vnd.oasis.opendocument.spreadsheet",
    ),
    (
        "application/vnd.ms-powerpoint.presentation.macroEnabled.12",
        "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "application/vnd.oasis.opendocument.presentation",
    ),
];

pub(super) fn is_package(kind: &str) -> bool {
    TYPES
        .iter()
        .any(|(m, n, o)| [m, n, o].iter().any(|v| v.eq_ignore_ascii_case(kind)))
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

pub(super) fn remove_macro_defaults(parts: &mut Parts) -> Result<()> {
    let source = parts.text(opc::TYPES)?;
    let doc = parse(source)?;
    let mut edits = Edits::default();
    let mut changed = false;
    for node in doc
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
    {
        let kind = node.attribute("ContentType").ok_or(Error::InvalidPackage)?;
        if !kind.to_ascii_lowercase().contains("macroenabled") {
            continue;
        }
        if !node.has_tag_name((opc::NS, "Default")) || !is_package(kind) {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), String::new());
        changed = true;
    }
    if changed {
        parts.set(opc::TYPES, edits.apply(source)?)?;
    }
    Ok(())
}

fn retarget_opc(parts: &mut Parts, name: &str, new: &str, kind: &str) -> Result<()> {
    let original = parts.clone();
    let source = original.text(opc::TYPES)?;
    let doc = parse(source)?;
    let root = doc.root_element();
    let entry = opc::declaration(root, name)?;
    let mut edits = Edits::default();
    if let Some(part) = entry.attribute_node("PartName") {
        edits.replace(part.range_value(), escape(&format!("/{new}"))?);
        let media = entry
            .attribute_node("ContentType")
            .ok_or(Error::InvalidPackage)?;
        edits.replace(media.range_value(), kind.into());
    } else {
        edits.append(root, opc::override_xml(new, kind)?)?;
    }
    parts.set(opc::TYPES, edits.apply(source)?)?;
    if name == new {
        return Ok(());
    }
    if original.contains(&relationship::path(name)) {
        return Err(Error::Unrepresentable);
    }
    for path in original.names().filter(|n| n.ends_with(".rels")) {
        let from = relationship::source(path).ok_or(Error::InvalidPackage)?;
        let source = original.text(path)?;
        let doc = parse(source)?;
        let mut edits = Edits::default();
        let mut changed = false;
        for node in doc
            .root_element()
            .children()
            .filter(roxmltree::Node::is_element)
        {
            if node.attribute("TargetMode") == Some("External") {
                continue;
            }
            let target = node.attribute_node("Target").ok_or(Error::InvalidPackage)?;
            let (part, fragment) = target
                .value()
                .split_once('#')
                .map_or((target.value(), None), |(part, id)| (part, Some(id)));
            if part.is_empty() || relationship::resolve(&from, part)? != name {
                continue;
            }
            let suffix = fragment.map_or(String::new(), |id| format!("#{id}"));
            edits.replace(target.range_value(), escape(&format!("/{new}{suffix}"))?);
            changed = true;
        }
        if changed {
            parts.set(path, edits.apply(source)?)?;
        }
    }
    Ok(())
}

fn retarget_odf(parts: &mut Parts, name: &str, new: &str, kind: &str) -> Result<()> {
    let original = parts.clone();
    let source = original.text(odf::INDEX)?;
    let doc = parse(source)?;
    let entry = odf::manifest_entry(doc.root_element(), name)?;
    let mut edits = Edits::default();
    for (attr, value) in [("media-type", kind), ("full-path", new)] {
        let item = entry
            .attribute_node((odf::MANIFEST, attr))
            .ok_or(Error::InvalidPackage)?;
        edits.replace(item.range_value(), escape(value)?);
    }
    parts.set(odf::INDEX, edits.apply(source)?)?;
    if name == new {
        return Ok(());
    }
    for file in original
        .names()
        .filter(|n| n.ends_with(".xml") && *n != odf::INDEX)
    {
        let data = original.text(file)?;
        let doc = parse(data)?;
        let mut edits = Edits::default();
        let mut changed = false;
        for attr in doc
            .descendants()
            .flat_map(|n| n.attributes())
            .filter(|a| a.name() == "href")
        {
            let raw = attr.value().strip_prefix("./").unwrap_or(attr.value());
            let raw = raw.split('#').next().ok_or(Error::InvalidPackage)?;
            let mut bytes = Vec::new();
            xml::decode_uri(raw, &mut bytes)?;
            if bytes != name.as_bytes() {
                continue;
            }
            if file.contains('/') || attr.value().contains('#') || raw != name {
                return Err(Error::Unrepresentable);
            }
            let prefix = if attr.value().starts_with("./") {
                "./"
            } else {
                ""
            };
            edits.replace(attr.range_value(), escape(&format!("{prefix}{new}"))?);
            changed = true;
        }
        if changed {
            parts.set(file, edits.apply(data)?)?;
        }
    }
    Ok(())
}

pub(super) fn retarget(parts: &mut Parts, name: &str, kind: &str, target: Input) -> Result<String> {
    let Input::Document(format) = target else {
        return Err(Error::Unrepresentable);
    };
    let app = format.app();
    let (macro_type, native, odf_kind) = TYPES[app as usize];
    let is_odf = matches!(
        format,
        FileFormat::Odt(_) | FileFormat::Ods(_) | FileFormat::Odp(_)
    );
    if is_odf {
        return if kind == odf_kind {
            Ok(name.into())
        } else {
            Err(Error::Unrepresentable)
        };
    }
    if !kind.eq_ignore_ascii_case(native) && !kind.eq_ignore_ascii_case(macro_type) {
        return Err(Error::Unrepresentable);
    }
    let ext = extension(name);
    let new = if ext.eq_ignore_ascii_case(Input::MacroEnabled(app).extension()) {
        format!("{}{}", &name[..name.len() - ext.len()], target.extension())
    } else if kind == native {
        return Ok(name.into());
    } else {
        name.to_owned()
    };
    if name != new && parts.names().any(|n| n.eq_ignore_ascii_case(&new)) {
        return Err(Error::Unrepresentable);
    }
    if parts.contains(odf::MIME) {
        retarget_odf(parts, name, &new, native)?;
    } else {
        retarget_opc(parts, name, &new, native)?;
    }
    if name != new {
        parts.rename(name, &new)?;
    }
    Ok(new)
}
