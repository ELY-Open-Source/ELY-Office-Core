//! ECMA-376-1 §§17.11, 17.13.6 and 17.16. All ranges refer to visible paragraph UTF-8.
mod emit;
mod fields;
mod insert;
mod lists;
mod merge;
mod note_format;
mod notes;
mod place;
mod read;
mod write;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{BodyField, Model, Note, NoteFormat, ObjectId, ReferenceKind, TextReference};
use roxmltree::Node;

use super::{Segment, collect, model_text, whitespace};
use crate::opc::Opc;
use crate::xml::{self, Edits};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

pub(crate) use lists::Lists;
pub(super) use lists::{Role, closing, removable};
pub(super) use merge::implicit_formats;
pub(super) use notes::drop_notes;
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

pub(super) fn is_note(node: Node<'_, '_>, w: &str) -> bool {
    note_kind(node, w).is_some()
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

/// A run that holds one note reference with its optional custom mark and no other text.
pub(super) fn note_run(run: Node<'_, '_>, w: &str) -> Result<bool> {
    if !run.has_tag_name((w, "r")) || run.attributes().len() != 0 {
        return Ok(false);
    }
    let mut items = run
        .children()
        .filter(|n| !whitespace(*n) && !n.has_tag_name((w, "rPr")));
    let Some(mark) = items.next().filter(|n| note_kind(*n, w).is_some()) else {
        return Ok(false);
    };
    let custom = on(mark, w, "customMarkFollows")?;
    Ok(match items.next() {
        Some(text) => custom && citation(text, w)? && items.next().is_none(),
        None => !custom,
    })
}

pub(super) fn defer(
    (before, id): (&Model, ObjectId),
    after: (&Model, ObjectId),
    p: Node<'_, '_>,
    w: &str,
) -> Result<bool> {
    let properties = before.paragraph_properties(id)?;
    if properties.continues_contents {
        return Ok(true);
    }
    let refs = &properties.references;
    if refs.is_empty() {
        return Ok(false);
    }
    if (refs.iter()).any(|r| fields::control(r) || r.is_opaque())
        || place::applies((before, id), after)?
    {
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
