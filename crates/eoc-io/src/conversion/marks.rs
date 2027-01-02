//! ODF has no format for the end of a paragraph, which takes the one of the last text before it.
use eoc_model::{Format, Object, Snapshot};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::Result;

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut marked = Vec::new();
    for id in model.walk() {
        let Object::Paragraph(text) = model.object(id)? else {
            continue;
        };
        let properties = model.paragraph_properties(id)?;
        if properties.mark == Format::default() {
            continue;
        }
        let last = model.text_formats(id)?.last();
        if last.is_none_or(|run| run.bytes.end < text.len() || run.format != properties.mark) {
            differences.push(ConversionDifference {
                subject: ConversionSubject::Layout {
                    object: Some(id),
                    setting: "paragraph-mark",
                },
                effect: ConversionEffect::Flatten,
            });
        }
        let mut properties = properties.clone();
        properties.mark = Format::default();
        marked.push((id, properties));
    }
    if marked.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, properties) in marked {
            tx.set_paragraph_properties(id, properties)?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
