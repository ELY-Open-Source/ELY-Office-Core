use eoc_model::{Model, Object};

use crate::{
    DocumentApp, Error, FileFormat, MAX_EXPANDED_BYTES, Parts, Result, odf, opc, word, xml,
};

pub(super) fn build(model: &Model, target: FileFormat) -> Result<Parts> {
    if !model.slides().is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut parts = match target {
        FileFormat::Docx(class) => write(
            model,
            opc::blank(DocumentApp::Doc, class)?,
            "word/document.xml",
            "<w:p/>",
            |value| word::new_paragraph("w:", value),
        ),
        FileFormat::Odt(version) => write(
            model,
            odf::blank(DocumentApp::Doc, version)?,
            odf::CONTENT,
            "<text:p/>",
            odf::paragraph,
        ),
        _ => Err(Error::Unsupported),
    }?;
    match target {
        FileFormat::Docx(class) => {
            let path = "word/document.xml";
            let output = word::write_properties(parts.text(path)?, class, model, model.order())?;
            parts.set(path, output)?;
            let baseline = parts.clone();
            let book = opc::Opc::open(&baseline)?;
            word::write_structure(&book, &Model::default(), model, &mut parts)?;
        }
        FileFormat::Odt(_) => odf::write_word_properties(
            &parts.clone(),
            &Model::default(),
            model,
            &mut parts,
            model.order(),
        )?,
        _ => return Err(Error::Unsupported),
    }
    Ok(parts)
}

fn write(
    model: &Model,
    mut parts: Parts,
    path: &str,
    placeholder: &str,
    paragraph: impl Fn(&str) -> Result<String>,
) -> Result<Parts> {
    let (head, tail) = parts
        .text(path)?
        .split_once(placeholder)
        .ok_or(Error::InvalidPackage)?;
    let mut remaining = parts
        .entries()
        .filter(|part| part.name != path)
        .try_fold(MAX_EXPANDED_BYTES, |left, part| {
            left.checked_sub(part.size).ok_or(Error::Limit)
        })?;
    let mut output = String::new();
    let mut append = |fragment: &str| -> Result<()> {
        remaining = remaining.checked_sub(fragment.len()).ok_or(Error::Limit)?;
        output
            .try_reserve(fragment.len())
            .map_err(|_| Error::Limit)?;
        output.push_str(fragment);
        Ok(())
    };
    append(head)?;
    // Compact space runs can fit in the XML but exceed the reader's text budget.
    let mut decoded = MAX_EXPANDED_BYTES;
    for &id in model.order() {
        let Object::Paragraph(value) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        decoded = decoded
            .checked_sub(size_of::<Object>())
            .and_then(|left| left.checked_sub(value.len()))
            .ok_or(Error::Limit)?;
        append(&paragraph(value)?)?;
    }
    append(tail)?;
    xml::parse(&output)?;
    parts.set(path, output)?;
    Ok(parts)
}

#[cfg(test)]
mod tests;
