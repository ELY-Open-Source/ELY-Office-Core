use std::collections::BTreeMap;

use eoc_model::{Model, Object, Snapshot};

use super::tables;
use crate::word::RunningText;
use crate::{
    DocumentApp, Error, FileFormat, Input, MAX_EXPANDED_BYTES, Package, Parts, Result, blocks, odf,
    opc,
};

/// The new file has no table styles, so paragraphs in cells keep what one gave them.
/// Every cell of a Word file holds paragraphs. Markup that only the old file explains stays behind.
pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
) -> Result<Option<Snapshot>> {
    let frames = materialized.as_ref().unwrap_or(source).model().boxes();
    // The source names each of them as lost.
    let materialized = if frames.is_empty() {
        materialized
    } else {
        let base = materialized.as_ref().unwrap_or(source);
        let bare = base
            .preview_edit(|tx| (frames.into_iter()).try_for_each(|id| tx.remove(id).map(|_| ())))?;
        Some(bare)
    };
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let styled: Vec<_> = model
        .walk()
        .filter(|&id| matches!(model.object(id), Ok(Object::Table(t)) if t.has_text_defaults()))
        .collect();
    let plain = match target {
        FileFormat::Docx(_) => blocks::plain_tables(model),
        _ => Vec::new(),
    };
    let opaque = model.walk().any(|id| {
        let properties = model.paragraph_properties(id);
        properties.is_ok_and(|p| p.references.iter().any(|r| r.is_opaque()))
    });
    if styled.is_empty() && plain.is_empty() && !opaque {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        if opaque {
            tx.change_properties(|_, own| own.references.retain(|r| !r.is_opaque()))?;
        }
        styled.into_iter().try_for_each(|id| tx.settle_cells(id))?;
        plain.into_iter().try_for_each(|id| tx.adopt_cells(id))
    })?;
    Ok(Some(output))
}

/// A new file with this content. ODT gets the blocks of table cells in a second step.
pub(super) fn build_from(
    source: &Snapshot,
    target: FileFormat,
    fonts: &odf::DocumentFonts,
    notes: &[odf::NoteStyles],
    columns: &[odf::Columns],
    running: &[RunningText],
) -> Result<Parts> {
    if !matches!(target, FileFormat::Odt(_)) {
        return build(source.model(), target);
    }
    let mut parts = if let Some(flat) = tables::flat(source)? {
        let mut parts = filled(flat.snapshot.model(), target)?;
        odf::assemble_tables(&mut parts, &flat.tables)?;
        parts
    } else {
        filled(source.model(), target)?
    };
    odf::write_note_styles(&mut parts, notes)?;
    odf::write_running_styles(&mut parts, running)?;
    // A picture in a paragraph is no block of its own any more.
    let model = source.model();
    let held: Vec<_> = held(model)?.iter().map(|held| held.picture).collect();
    let place = |index: usize| index - held.partition_point(|at| *at < index);
    let columns: Vec<_> = columns
        .iter()
        .map(|all| odf::Columns {
            blocks: place(all.blocks.start)..place(all.blocks.end),
            section: all.section.clone(),
        })
        .collect();
    odf::write_columns(&mut parts, place(model.order().len()), &columns)?;
    odf::write_fonts(&mut parts, fonts)?;
    odf::separate_formulas(&mut parts)?;
    parts.check_size()?;
    Ok(parts)
}

/// The pictures and formulas of the body that stand in one of its paragraphs, in their order.
fn held(model: &Model) -> Result<Vec<odf::Held>> {
    let places: BTreeMap<_, _> = (0..).zip(model.order()).map(|(at, id)| (*id, at)).collect();
    let mut found = Vec::new();
    for (picture, &id) in model.order().iter().enumerate() {
        let place = match model.object(id)? {
            Object::Drawing(_) => model
                .picture_anchor(id)?
                .and_then(|(owner, byte)| Some((*places.get(&owner)?, byte))),
            // A formula that is all of a paragraph follows its empty text.
            Object::Equation(_) => picture
                .checked_sub(1)
                .filter(|&at| {
                    let before = model.object(model.order()[at]);
                    matches!(before, Ok(Object::Paragraph(text)) if text.is_empty())
                })
                .map(|at| (at, 0)),
            _ => None,
        };
        if let Some((paragraph, byte)) = place {
            found.push(odf::Held {
                picture,
                paragraph,
                byte,
            });
        }
    }
    Ok(found)
}

fn filled(model: &Model, target: FileFormat) -> Result<Parts> {
    let mut parts = build(model, target)?;
    odf::write_held(&mut parts, model.order().len(), &held(model)?)?;
    Ok(parts)
}

pub(super) fn build(model: &Model, target: FileFormat) -> Result<Parts> {
    if target.app() != DocumentApp::Doc {
        return Err(Error::Unsupported);
    }
    if !model.slides().is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    for id in model.walk() {
        let size = match model.object(id)? {
            Object::Paragraph(value) => value.len(),
            Object::Table(grid) => {
                if model.object_style(id)?.is_some()
                    || grid.cells().any(|(_, cell)| cell.style.is_some())
                {
                    return Err(Error::Unrepresentable);
                }
                0
            }
            Object::Drawing(_) | Object::Equation(_) => 0,
            Object::Chart(_) => return Err(Error::Unrepresentable),
        };
        remaining = remaining
            .checked_sub(size_of::<Object>())
            .and_then(|left| left.checked_sub(size))
            .ok_or(Error::Limit)?;
    }
    let (blank, _) = Package::create(target)?;
    let before = blank.base.model();
    let mut parts = blank.parts.clone();
    match target {
        FileFormat::Docx(_) => {
            opc::Opc::open(&blank.parts)?.write(before, model, &mut parts)?;
            if model.has_word_settings() {
                crate::word::write_defaults(&mut parts, &super::fonts::stated(model))?;
                crate::word::write_mode(&mut parts, model.word_settings().mode())?;
            }
        }
        FileFormat::Odt(_) => odf::write(
            Input::Document(target),
            &blank.parts,
            before,
            model,
            &mut parts,
        )?,
        _ => return Err(Error::Unsupported),
    }
    parts.check_size()?;
    Ok(parts)
}

#[cfg(test)]
mod tests;
