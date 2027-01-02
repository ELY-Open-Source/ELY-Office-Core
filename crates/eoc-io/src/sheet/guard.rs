//! The key of a protected worksheet or workbook structure, and the protection of that structure
//! (ISO/IEC 29500-1 §§18.2.29 and 18.3.1.85).
use eoc_model::{KeyMethod, Model, SheetProtection, StoredKey};
use roxmltree::Node;

use super::{child, constraints::flag, number, root};
use crate::opc::picture::set_attribute;
use crate::xml::{Edits, parse};
use crate::{Error, Parts, Result, base64, keys};

/// Names of the attributes: method, hash, salt and rounds, then the short hash of older files.
pub(super) type Names = [&'static str; 5];
pub(super) const SHEET: Names = [
    "algorithmName",
    "hashValue",
    "saltValue",
    "spinCount",
    "password",
];
const BOOK: Names = [
    "workbookAlgorithmName",
    "workbookHashValue",
    "workbookSaltValue",
    "workbookSpinCount",
    "workbookPassword",
];
const ELEMENT: &str = "workbookProtection";
const STRUCTURE: &str = "lockStructure";

/// A key that is stored in no known way is an error.
pub(super) fn key(node: Node<'_, '_>, names: &Names) -> Result<Option<StoredKey>> {
    match names.map(|name| node.attribute(name)) {
        [None, None, None, None, None] => Ok(None),
        [None, None, None, None, Some(short)] => keys::short_key(short).map(Some),
        [Some(method), Some(hash), Some(salt), Some(rounds), None] => {
            keys::salted(method, hash, salt, number(rounds)?).map(Some)
        }
        _ => Err(Error::Unsupported),
    }
}

/// States this key in place of the one that the element has.
fn set_key(
    node: Node<'_, '_>,
    names: &Names,
    key: Option<&StoredKey>,
    edits: &mut Edits,
) -> Result<()> {
    let text = |bytes: &[u8]| {
        let mut text = String::new();
        base64::encode(bytes, &mut text);
        Some(text)
    };
    let values = match key {
        None => [const { None }; 5],
        Some(StoredKey::Digest { .. }) => return Err(Error::Unrepresentable),
        Some(StoredKey::Short(hash)) => [None, None, None, None, Some(format!("{hash:04X}"))],
        Some(StoredKey::Salted {
            method,
            hash,
            salt,
            rounds,
        }) => {
            let method = match method {
                KeyMethod::Sha1 => return Err(Error::Unrepresentable),
                KeyMethod::Sha256 => "SHA-256",
                KeyMethod::Sha384 => "SHA-384",
                KeyMethod::Sha512 => "SHA-512",
            };
            let rounds = rounds.to_string();
            [
                Some(method.to_owned()),
                text(hash),
                text(salt),
                Some(rounds),
                None,
            ]
        }
    };
    for (name, value) in names.iter().zip(values) {
        match (value, node.attribute_node(*name)) {
            (Some(value), _) => set_attribute(node, name, &value, edits)?,
            (None, Some(old)) => edits.replace(old.range(), String::new()),
            (None, None) => {}
        }
    }
    Ok(())
}

/// The protected worksheet with this key, or without one.
pub(super) fn sheet_key(xml: String, ns: &str, wanted: Option<&StoredKey>) -> Result<String> {
    crate::xml::blocks::in_frame(xml, |source| {
        let doc = parse(&source)?;
        let Some(node) = child(root(&doc, ns, "worksheet")?, "sheetProtection")? else {
            return if wanted.is_none() {
                Ok(source.clone())
            } else {
                Err(Error::Unrepresentable)
            };
        };
        let mut edits = Edits::default();
        set_key(node, &SHEET, wanted, &mut edits)?;
        let output = edits.apply(&source)?;
        let doc = parse(&output)?;
        let node = child(root(&doc, ns, "worksheet")?, "sheetProtection")?;
        let node = node.ok_or(Error::Unrepresentable)?;
        if key(node, &SHEET)?.as_ref() != wanted {
            return Err(Error::Unrepresentable);
        }
        Ok(output)
    })
}

/// How the structure of the workbook is protected. What is not understood stays as it is.
pub(super) fn structure(main: Node<'_, '_>) -> Result<(SheetProtection, Option<StoredKey>)> {
    let Some(node) = child(main, ELEMENT)? else {
        return Ok((SheetProtection::None, None));
    };
    if flag(node, STRUCTURE)? != Some(true) {
        return Ok((SheetProtection::None, None));
    }
    let known = node.attributes().all(|a| {
        let name = a.name();
        a.namespace().is_none()
            && (name == STRUCTURE || name == "lockWindows" || BOOK.contains(&name))
    });
    Ok(match key(node, &BOOK) {
        Ok(key) if known && !node.children().any(|n| n.is_element()) => {
            (SheetProtection::Locked, key)
        }
        _ => (SheetProtection::Source, None),
    })
}

pub(super) fn write_structure(
    before: &Model,
    after: &Model,
    path: &str,
    ns: &str,
    out: &mut Parts,
) -> Result<()> {
    let of = |model: &Model| {
        let key = model.protection_key(None).cloned();
        (model.structure_protection(), key)
    };
    let (old, new) = (of(before), of(after));
    if old == new {
        return Ok(());
    }
    if [old.0, new.0].contains(&SheetProtection::Source) {
        return Err(Error::Unrepresentable);
    }
    let mut text = out.text(path)?.to_owned();
    let doc = parse(&text)?;
    let main = root(&doc, ns, "workbook")?;
    if child(main, ELEMENT)?.is_none() {
        let mut edits = Edits::default();
        let before = ["fileVersion", "fileSharing", "workbookPr"];
        let empty = format!(r#"<{ELEMENT} xmlns="{ns}"/>"#);
        super::tracks::after(main, &before, empty, &mut edits)?;
        text = edits.apply(&text)?;
    }
    let doc = parse(&text)?;
    let node = child(root(&doc, ns, "workbook")?, ELEMENT)?.ok_or(Error::Unrepresentable)?;
    let mut edits = Edits::default();
    let locked = new.0 == SheetProtection::Locked;
    set_attribute(node, STRUCTURE, if locked { "1" } else { "0" }, &mut edits)?;
    set_key(node, &BOOK, new.1.as_ref(), &mut edits)?;
    let text = edits.apply(&text)?;
    if structure(root(&parse(&text)?, ns, "workbook")?)? != new {
        return Err(Error::Unrepresentable);
    }
    out.set(path, text)
}
