use eoc_model::{Model, Object};

use crate::{
    DocumentApp, Error, FileFormat, Input, MAX_EXPANDED_BYTES, Package, Parts, Result, odf, opc,
};

pub(super) fn build(model: &Model, target: FileFormat) -> Result<Parts> {
    if target.app() != DocumentApp::Doc {
        return Err(Error::Unsupported);
    }
    if !model.slides().is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    for &id in model.order() {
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
