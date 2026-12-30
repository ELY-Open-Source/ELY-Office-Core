use std::collections::{BTreeMap, BTreeSet};

use eoc_model::Model;
use roxmltree::Node;

use super::{Sheet, Visibility};
use crate::odf::{self, OFFICE, STYLE, TABLE};
use crate::sheet::{self, order};
use crate::{
    DocumentApp, Error, FileFormat, Input, MAX_EXPANDED_BYTES, Package, Parts, Result, opc, xml,
};

pub(super) fn read(package: &Package, model: &Model) -> Result<Vec<Sheet>> {
    let before = package.base.model();
    let (original, limit) = match package.input {
        Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_)) => {
            (xlsx(&package.parts)?, 31)
        }
        Input::Document(FileFormat::Ods(v)) | Input::Template(FileFormat::Ods(v)) => {
            (ods(&package.parts, v.as_str())?, usize::MAX)
        }
        _ => return Err(Error::Unsupported),
    };
    if original.len() != before.order().len() {
        return Err(Error::InvalidPackage);
    }
    // Native saves reserve every original name, even when its sheet was deleted.
    let mut taken = BTreeSet::new();
    for sheet in &original {
        if sheet.name.is_empty() || !taken.insert(sheet.name.to_uppercase()) {
            return Err(Error::Unrepresentable);
        }
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    order::sources(before, model)?
        .into_iter()
        .zip(model.order())
        .map(|(index, &id)| {
            let source = &original[index];
            let name = if before.order()[index] == id {
                source.name.clone()
            } else {
                order::copy_name(&source.name, &mut taken, limit)?
            };
            remaining = remaining.checked_sub(name.len()).ok_or(Error::Limit)?;
            Ok(Sheet {
                name,
                visibility: source.visibility,
            })
        })
        .collect()
}

pub(crate) fn xlsx(parts: &Parts) -> Result<Vec<Sheet>> {
    let (workbook, _) = sheet::worksheets(&opc::Opc::open(parts)?)?;
    let list = sheet::child(workbook.root_element(), "sheets")?.ok_or(Error::InvalidXml)?;
    sheet::children(list, "sheet")
        .map(|node| {
            let name = sheet::decode_name(node.attribute("name").ok_or(Error::InvalidXml)?)?;
            let visibility = match node.attribute("state") {
                None | Some("visible") => Visibility::Visible,
                Some("hidden") => Visibility::Hidden,
                Some("veryHidden") => Visibility::VeryHidden,
                _ => return Err(Error::InvalidXml),
            };
            Ok(Sheet { name, visibility })
        })
        .collect()
}

fn display(node: Node<'_, '_>) -> Result<Option<bool>> {
    match node.attribute((TABLE, "display")) {
        None => Ok(None),
        Some("true" | "1") => Ok(Some(true)),
        Some("false" | "0") => Ok(Some(false)),
        _ => Err(Error::InvalidXml),
    }
}

enum Display<'a> {
    Fixed(bool),
    Parent(&'a str),
    Resolving,
}

type Styles<'a> = BTreeMap<&'a str, Display<'a>>;

fn table_styles<'a, 'i>(root: Node<'a, 'i>, external: Option<Node<'a, 'i>>) -> Result<Styles<'a>> {
    let mut styles = Styles::new();
    let common = external
        .into_iter()
        .flat_map(|s| s.children())
        .filter(|n| n.has_tag_name((OFFICE, "styles")));
    let automatic = root
        .children()
        .filter(|n| n.has_tag_name((OFFICE, "automatic-styles")));
    for style in common.chain(automatic).flat_map(|n| n.children()) {
        if style.attribute((STYLE, "family")) != Some("table") {
            continue;
        }
        let name = if style.has_tag_name((STYLE, "default-style")) {
            ""
        } else if style.has_tag_name((STYLE, "style")) {
            style
                .attribute((STYLE, "name"))
                .filter(|name| !name.is_empty())
                .ok_or(Error::InvalidXml)?
        } else {
            continue;
        };
        let parent = style.attribute((STYLE, "parent-style-name"));
        if parent == Some("") || (name.is_empty() && parent.is_some()) {
            return Err(Error::InvalidXml);
        }
        let mut props = style
            .children()
            .filter(|n| n.has_tag_name((STYLE, "table-properties")));
        let value = props.next().map(display).transpose()?.flatten();
        if props.next().is_some() {
            return Err(Error::InvalidXml);
        }
        let rule = match value {
            Some(value) => Display::Fixed(value),
            None if name.is_empty() => Display::Fixed(true),
            None => Display::Parent(parent.unwrap_or("")),
        };
        if styles.insert(name, rule).is_some() {
            return Err(Error::Unrepresentable);
        }
    }
    styles.entry("").or_insert(Display::Fixed(true));
    Ok(styles)
}

fn visible<'a>(mut name: &'a str, styles: &mut Styles<'a>) -> Result<bool> {
    // Resolve each inheritance chain once, without recursing on document input.
    let mut chain = Vec::new();
    let value = loop {
        let rule = styles.get_mut(name).ok_or(Error::Unrepresentable)?;
        match *rule {
            Display::Fixed(value) => break value,
            Display::Parent(parent) => {
                chain.push(name);
                *rule = Display::Resolving;
                name = parent;
            }
            Display::Resolving => return Err(Error::Unrepresentable),
        }
    };
    for name in chain {
        styles.insert(name, Display::Fixed(value));
    }
    Ok(value)
}

pub(crate) fn ods(parts: &Parts, version: &str) -> Result<Vec<Sheet>> {
    let content = xml::parse(parts.text(odf::CONTENT)?)?;
    let root = content.root_element();
    let body = odf::body(root, DocumentApp::Table)?;
    let external = parts
        .contains(odf::STYLES)
        .then(|| odf::styles(parts, version))
        .transpose()?;
    let mut styles = table_styles(root, external.as_ref().map(|doc| doc.root_element()))?;
    odf::units(body, DocumentApp::Table)
        .map(|node| {
            let name = node
                .attribute((TABLE, "name"))
                .ok_or(Error::Unrepresentable)?;
            let style = node.attribute((TABLE, "style-name"));
            if style == Some("") {
                return Err(Error::InvalidXml);
            }
            let direct = display(node)?.unwrap_or(true);
            let visibility = if visible(style.unwrap_or(""), &mut styles)? && direct {
                Visibility::Visible
            } else {
                Visibility::Hidden
            };
            Ok(Sheet {
                name: name.to_owned(),
                visibility,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests;
