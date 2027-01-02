//! Borders, shading and frames of paragraphs have no ODT form yet. Each paragraph that loses one is listed.
use eoc_model::{Location, Object, Snapshot};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::Result;

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut bare = Vec::new();
    for &id in model.order() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let flow = model.resolved_paragraph(id)?.1;
        if flow.borders.is_some_and(|lines| lines.shows())
            || flow.shading.is_some_and(|shade| shade.shows())
            || flow.frame.is_some()
        {
            differences.push(ConversionDifference {
                subject: ConversionSubject::Diagnostic(Location::Object(id)),
                effect: ConversionEffect::Discard,
            });
        }
        let mut properties = model.paragraph_properties(id)?.clone();
        let flow = &mut properties.flow;
        let held = flow.borders.take().is_some()
            | flow.shading.take().is_some()
            | flow.frame.take().is_some();
        if held {
            bare.push((id, properties));
        }
    }
    if bare.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, properties) in bare {
            tx.set_paragraph_properties(id, properties)?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
