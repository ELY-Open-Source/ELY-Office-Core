use eoc_model::DateSystem;
use roxmltree::Node;

use super::super::{
    OFFICE, ROW_GROUPS, TABLE, TEXT, axis, cache, cells, dates, merges, protected, text, typed,
    units,
};
use crate::xml::{Edits, finite_number};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Result};

fn display(
    cell: Node<'_, '_>,
    raw: &str,
    new: &str,
    serial: f64,
    edits: &mut Edits,
    remaining: &mut usize,
) -> Result<()> {
    let mut paragraphs = cell.children().filter(|n| n.has_tag_name((TEXT, "p")));
    let Some(p) = paragraphs.next() else {
        return Ok(());
    };
    if paragraphs.next().is_some() || !text::editable(p) {
        return Err(Error::Unrepresentable);
    }
    let shown = text::read(p, *remaining)?;
    if shown.is_empty()
        || shown == new
        || finite_number(&shown).is_ok_and(|n| n.to_bits() == serial.to_bits())
    {
        return Ok(());
    }
    let replacement = if shown == raw {
        new
    } else if raw.get(..10) == Some(shown.as_str()) {
        new.get(..10).ok_or(Error::Unrepresentable)?
    } else {
        return Err(Error::Unrepresentable);
    };
    *remaining = remaining
        .checked_sub(replacement.len())
        .ok_or(Error::Limit)?;
    text::set(p, replacement, edits)
}

pub(super) fn apply(
    book: Node<'_, '_>,
    old: DateSystem,
    new: DateSystem,
    edits: &mut Edits,
) -> Result<()> {
    let mut remaining = MAX_EXPANDED_BYTES;
    for sheet in units(book, DocumentApp::Table) {
        let complete = merges::complete(sheet)?;
        let locked = protected(sheet)?;
        for row in axis(sheet, "table-row", ROW_GROUPS) {
            for cell in cells(row) {
                let date = cell.attribute_node((OFFICE, "date-value"));
                if cell.attribute((OFFICE, "value-type")) != Some("date") {
                    if date.is_some() {
                        return Err(Error::Unrepresentable);
                    }
                    continue;
                }
                let date = date.ok_or(Error::InvalidXml)?;
                if locked
                    || protected(row)?
                    || protected(cell)?
                    || !complete && merges::ordinary(cell)
                {
                    return Err(Error::Unrepresentable);
                }
                if cell.has_attribute((TABLE, "formula")) {
                    if !cache::eligible(cell, complete)? || typed::formula(cell).is_none() {
                        return Err(Error::Unrepresentable);
                    }
                } else if !typed::scalar(cell) {
                    return Err(Error::Unrepresentable);
                }
                let raw = date.value().trim();
                let (serial, updated) = dates::shifted(raw, old, new)?;
                remaining = remaining.checked_sub(updated.len()).ok_or(Error::Limit)?;
                display(cell, raw, &updated, serial, edits, &mut remaining)?;
                edits.replace(date.range_value(), updated);
            }
        }
    }
    Ok(())
}
