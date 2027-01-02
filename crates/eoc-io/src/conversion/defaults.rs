//! Word keeps defaults of a document apart from its styles. ODT gets them in its paragraph styles.
use eoc_model::{NamedStyle, Object, Snapshot, Style, StyleKind, WordSettings};

use crate::Result;

/// Gives the defaults to every style without a parent and a style to the paragraphs without one.
pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let plain = WordSettings::default();
    let settings = model.word_settings();
    if settings.default_flow == plain.default_flow
        && settings.default_format == plain.default_format
        && settings.default_paragraph == plain.default_paragraph
    {
        return Ok(materialized);
    }
    let complete = |mut name: NamedStyle, style: &Style| {
        let mut format = settings.default_format.clone();
        format.overlay(&style.format);
        name.flow.inherit(&settings.default_flow);
        let own = &mut name.paragraph.alignment;
        *own = own.or(settings.default_paragraph.alignment);
        let parent = None;
        (name, Style { parent, format })
    };
    let mut roots = Vec::new();
    for id in model.style_ids() {
        let style = model.style(id)?;
        if let Some(name) = model.named_style(id)?
            && name.kind == StyleKind::Paragraph
            && style.parent.is_none()
        {
            roots.push((id, complete(name.clone(), style)));
        }
    }
    let mut bare = Vec::new();
    for id in model.walk() {
        if matches!(model.object(id)?, Object::Paragraph(_)) && model.object_style(id)?.is_none() {
            bare.push(id);
        }
    }
    let mut key = "Standard".to_owned();
    while model.style_by_key(&key).is_some() {
        key.push('_');
    }
    let output = base.preview_edit(|tx| {
        for (id, (name, style)) in roots {
            tx.update_named_style(id, name, style)?;
        }
        if !bare.is_empty() {
            let name = NamedStyle::new(key, StyleKind::Paragraph);
            let (name, style) = complete(name, &Style::default());
            let standard = tx.insert_named_style(name, style)?;
            for id in bare {
                tx.set_style(id, Some(standard))?;
            }
        }
        Ok(())
    })?;
    Ok(Some(output))
}
