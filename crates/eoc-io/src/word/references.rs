//! ECMA-376-1 §§17.11, 17.13.6 and 17.16. All ranges refer to visible paragraph UTF-8.
mod emit;
mod merge;
mod notes;
mod read;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{BodyField, Model, Note, ObjectId, ReferenceKind, TextReference};
use roxmltree::Node;

use super::{Segment, collect, model_text, whitespace};
use crate::opc::Opc;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(super) use merge::implicit_formats;
pub(super) use read::Reader;
pub(super) use write::write;

fn valid(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(char::is_control)
}

fn charge(remaining: &mut usize, amount: usize) -> Result<()> {
    *remaining = remaining.checked_sub(amount).ok_or(Error::Limit)?;
    Ok(())
}

fn attribute(text: &str) -> Result<String> {
    Ok(xml::escape(text)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;"))
}

fn on(node: Node<'_, '_>, w: &str, key: &str) -> Result<bool> {
    super::sections::on(node.attribute((w, key)), false).map_err(|_| Error::Unsupported)
}

fn note_kind(node: Node<'_, '_>, w: &str) -> Option<notes::Kind> {
    if node.has_tag_name((w, "footnoteReference")) {
        Some(notes::Kind::Foot)
    } else if node.has_tag_name((w, "endnoteReference")) {
        Some(notes::Kind::End)
    } else {
        None
    }
}

pub(super) fn citation(node: Node<'_, '_>, w: &str) -> Result<bool> {
    if node.has_tag_name((w, "t"))
        && let Some(mark) = node
            .prev_sibling_element()
            .filter(|n| note_kind(*n, w).is_some())
    {
        return super::sections::on(mark.attribute((w, "customMarkFollows")), false);
    }
    Ok(false)
}

pub(super) fn defer(before: &Model, id: ObjectId, p: Node<'_, '_>, w: &str) -> Result<bool> {
    let refs = &before.paragraph_properties(id)?.references;
    if refs.is_empty() {
        return Ok(false);
    }
    if refs.iter().any(|r| {
        matches!(
            r.kind,
            ReferenceKind::Field(_) | ReferenceKind::IndexEntry(_)
        )
    }) {
        return Ok(true);
    }
    if let [
        TextReference {
            bytes,
            kind: ReferenceKind::Hyperlink(_),
        },
    ] = refs.as_slice()
        && *bytes == (0..model_text(before, id)?.len())
    {
        return Ok(false);
    }
    Ok(emit::ordinary(p, w, None))
}

#[cfg(test)]
mod tests;
