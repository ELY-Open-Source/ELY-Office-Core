use eoc_model::{Model, Object, Snapshot};

use crate::{
    DocumentApp, Error, FileFormat, Input, MAX_EXPANDED_BYTES, Package, Parts, Result, blocks, odf,
    opc,
};

/// The new file has no table styles, so paragraphs in cells keep what one gave them.
/// Every cell of a Word file holds paragraphs.
pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
) -> Result<Option<Snapshot>> {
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
    if styled.is_empty() && plain.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        styled.into_iter().try_for_each(|id| tx.settle_cells(id))?;
        plain.into_iter().try_for_each(|id| tx.adopt_cells(id))
    })?;
    Ok(Some(output))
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
        FileFormat::Docx(_) => opc::Opc::open(&blank.parts)?.write(before, model, &mut parts)?,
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
