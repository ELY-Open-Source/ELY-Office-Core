//! Word breaks a page within text, ODT only before a paragraph. Both mean the same where the text
//! of a paragraph begins or ends with the break. Word has no column break before a paragraph.
use std::collections::BTreeMap;

use eoc_model::{Break, Model, Object, ObjectId, ParagraphFlow, Snapshot};

use super::{ConversionDifference, ConversionSubject};
use crate::Result;

/// A break that moves: its paragraph, its place in the text and the paragraph that follows it.
struct Moved {
    from: ObjectId,
    byte: usize,
    to: ObjectId,
    kind: Break,
}

/// Whether a break can stand before this paragraph. One with a section begins a page already.
fn takes_break(model: &Model, id: ObjectId) -> Result<bool> {
    if !matches!(model.object(id)?, Object::Paragraph(_)) {
        return Ok(false);
    }
    let flow = model.resolved_paragraph(id)?.1;
    Ok(model.paragraph_properties(id)?.section.is_none()
        && flow.page_break_before != Some(true)
        && flow.column_break_before != Some(true))
}

fn moved(model: &Model) -> Result<Vec<Moved>> {
    let mut found = Vec::new();
    let mut taken = None;
    let order = model.order();
    for (index, &id) in order.iter().enumerate() {
        let Object::Paragraph(text) = model.object(id)? else {
            continue;
        };
        let properties = model.paragraph_properties(id)?;
        let inside = |byte: usize| {
            let mut references = properties.references.iter();
            references.any(|reference| reference.bytes.contains(&byte))
        };
        if properties.breaks.is_empty() || !model.revisions(id)?.is_empty() {
            continue;
        }
        for &(byte, kind) in &properties.breaks {
            let to = if byte + 1 == text.len() {
                order.get(index + 1).copied()
            } else {
                // The first paragraph has no page before it, and a second break needs its own.
                (byte == 0 && index > 0 && taken != Some(id)).then_some(id)
            };
            if let Some(to) = to
                && !inside(byte)
                && takes_break(model, to)?
            {
                taken = Some(to);
                found.push(Moved {
                    from: id,
                    byte,
                    to,
                    kind,
                });
            }
        }
    }
    Ok(found)
}

fn set(flow: &mut ParagraphFlow, kind: Break) {
    let (page, column) = match kind {
        Break::Page => (Some(true), None),
        Break::Column => (None, Some(true)),
    };
    flow.page_break_before = page;
    flow.column_break_before = column;
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let found = moved(model)?;
    if found.is_empty() {
        return Ok(materialized);
    }
    let mut texts = BTreeMap::new();
    for item in found.iter().rev() {
        if !texts.contains_key(&item.from)
            && let Object::Paragraph(text) = model.object(item.from)?
        {
            texts.insert(item.from, text.clone());
        }
        if let Some(text) = texts.get_mut(&item.from) {
            text.remove(item.byte);
        }
    }
    let output = base.preview_edit(|tx| {
        for (id, text) in texts {
            tx.replace(id, Object::Paragraph(text))?;
        }
        for item in &found {
            let mut properties = tx.model().paragraph_properties(item.to)?.clone();
            set(&mut properties.flow, item.kind);
            tx.set_paragraph_properties(item.to, properties)?;
        }
        Ok(())
    })?;
    differences.retain(|change| {
        !matches!(change.subject, ConversionSubject::ManualBreak { object, byte }
            if found.iter().any(|item| item.from == object && item.byte == byte))
    });
    Ok(Some(output))
}

/// Puts the column breaks before paragraphs at the start of their text, where DOCX has them.
pub(super) fn into_text(
    source: &Snapshot,
    materialized: Option<Snapshot>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut styles = Vec::new();
    for id in model.style_ids() {
        if let Some(name) = model.named_style(id)?
            && name.flow.column_break_before.is_some()
        {
            let mut name = name.clone();
            name.flow.column_break_before = None;
            styles.push((id, name, model.style(id)?.clone()));
        }
    }
    let mut paragraphs = Vec::new();
    for id in model.walk() {
        let Object::Paragraph(text) = model.object(id)? else {
            continue;
        };
        let own = model.paragraph_properties(id)?.flow.column_break_before;
        let broken = model.resolved_paragraph(id)?.1.column_break_before == Some(true);
        if own.is_some() || broken {
            paragraphs.push((id, broken.then(|| format!("\n{text}"))));
        }
    }
    if styles.is_empty() && paragraphs.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, name, style) in styles {
            tx.update_named_style(id, name, style)?;
        }
        for (id, text) in paragraphs {
            let broken = text.is_some();
            if let Some(text) = text {
                tx.replace(id, Object::Paragraph(text))?;
            }
            let mut properties = tx.model().paragraph_properties(id)?.clone();
            properties.flow.column_break_before = None;
            if broken {
                properties.breaks.insert(0, (0, Break::Column));
            }
            tx.set_paragraph_properties(id, properties)?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
