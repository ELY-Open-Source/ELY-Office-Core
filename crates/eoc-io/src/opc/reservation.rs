use roxmltree::Node;

use super::Opc;
use crate::{DocumentApp, Error, Result, xml};

#[cfg(test)]
mod tests;

fn recommendation(value: Option<&str>) -> Result<bool> {
    match value {
        Some("true" | "1" | "on") => Ok(true),
        Some("false" | "0" | "off") | None => Ok(false),
        _ => Err(Error::InvalidXml),
    }
}

pub(super) fn read(book: &Opc<'_>, root: Node<'_, '_>) -> Result<bool> {
    let settings;
    let (parent, ns, tag) = match book.input.app() {
        DocumentApp::Doc => {
            let Some(path) = book.single_related(book.main, "settings")? else {
                return Ok(false);
            };
            settings = xml::parse(book.xml(&path)?)?;
            let ns = book.class.word();
            if !settings.root_element().has_tag_name((ns, "settings")) {
                return Err(Error::InvalidPackage);
            }
            (settings.root_element(), ns, "writeProtection")
        }
        DocumentApp::Table => (root, book.class.sheet(), "fileSharing"),
        DocumentApp::Show => (root, book.class.presentation(), "modifyVerifier"),
    };
    let mut rules = xml::children(parent).filter(|n| n.has_tag_name((ns, tag)));
    let Some(rule) = rules.next() else {
        return Ok(false);
    };
    if rules.next().is_some() {
        return Err(Error::InvalidPackage);
    }
    match book.input.app() {
        DocumentApp::Doc => {
            if rule.attributes().len() == 1 && rule.has_attribute((ns, "recommended")) {
                return recommendation(rule.attribute((ns, "recommended")));
            }
            Ok(true)
        }
        DocumentApp::Table => {
            let reserved = rule.attributes().any(|attr| {
                matches!(
                    attr.name(),
                    "reservationPassword"
                        | "hashValue"
                        | "saltValue"
                        | "spinCount"
                        | "algorithmName"
                )
            });
            Ok(reserved || recommendation(rule.attribute("readOnlyRecommended"))?)
        }
        DocumentApp::Show => Ok(true),
    }
}
