//! Keys of protected parts in ODF files, and the protected list of worksheets of a workbook.
use eoc_model::{KeyMethod, Model, SheetProtection, StoredKey};
use roxmltree::Node;

use super::word::attributes;
use super::{CONTENT, TABLE, body};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, Parts, Result, base64, keys};

pub(super) const KEYS: [&str; 2] = ["protection-key", "protection-key-digest-algorithm"];
const STRUCTURE: &str = "structure-protected";

/// The key of this element. One that is stored in no known way is an error.
pub(super) fn key(node: Node<'_, '_>, space: &str) -> Result<Option<StoredKey>> {
    let mut all = node.attributes();
    let known =
        |a: roxmltree::Attribute<'_, '_>| a.namespace() == Some(space) && KEYS.contains(&a.name());
    if all.any(|a| a.name().starts_with("protection-key") && !known(a)) {
        return Err(Error::Unsupported);
    }
    let method = node.attribute((space, KEYS[1]));
    match node.attribute((space, KEYS[0])) {
        Some(hash) if !hash.is_empty() => keys::digest(method, hash).map(Some),
        _ => Ok(None),
    }
}

/// The values of both attributes.
pub(super) fn values(key: Option<&StoredKey>) -> Result<[Option<String>; 2]> {
    let Some(key) = key else {
        return Ok([None, None]);
    };
    let StoredKey::Digest { method, hash } = key else {
        return Err(Error::Unrepresentable);
    };
    let method = match method {
        KeyMethod::Sha1 => keys::SHA1,
        KeyMethod::Sha256 => "http://www.w3.org/2001/04/xmlenc#sha256",
        _ => return Err(Error::Unrepresentable),
    };
    let mut text = String::new();
    base64::encode(hash, &mut text);
    Ok([Some(text), Some(method.to_owned())])
}

pub(super) fn structure(book: Node<'_, '_>) -> (SheetProtection, Option<StoredKey>) {
    match book.attribute((TABLE, STRUCTURE)) {
        None | Some("false" | "0") => (SheetProtection::None, None),
        Some("true" | "1") => match key(book, TABLE) {
            Ok(key) => (SheetProtection::Locked, key),
            Err(_) => (SheetProtection::Source, None),
        },
        Some(_) => (SheetProtection::Source, None),
    }
}

pub(super) fn write_structure(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let of = |model: &Model| {
        let key = model.protection_key(None).cloned();
        (model.structure_protection(), key)
    };
    let (old, wanted) = (of(before), of(after));
    if old == wanted {
        return Ok(());
    }
    if [old.0, wanted.0].contains(&SheetProtection::Source) {
        return Err(Error::Unrepresentable);
    }
    let source = out.text(CONTENT)?;
    let tree = parse(source)?;
    let book = body(tree.root_element(), DocumentApp::Table)?;
    let on = (wanted.0 == SheetProtection::Locked).then_some("true");
    let [hash, method] = values(wanted.1.as_ref())?;
    let mut edits = Edits::default();
    let changes = [
        (STRUCTURE, on),
        (KEYS[0], hash.as_deref()),
        (KEYS[1], method.as_deref()),
    ];
    attributes(book, TABLE, "table", &changes, &mut edits)?;
    let text = edits.apply(source)?;
    let tree = parse(&text)?;
    if structure(body(tree.root_element(), DocumentApp::Table)?) != wanted {
        return Err(Error::Unrepresentable);
    }
    out.set(CONTENT, text)
}
