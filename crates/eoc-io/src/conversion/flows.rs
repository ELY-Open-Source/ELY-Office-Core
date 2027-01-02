//! Takes out of paragraphs and styles what ODT does not hold, and names it.
use std::collections::BTreeMap;
use std::sync::Arc;

use eoc_model::{
    Alignment, CharacterIndents, ListLevel, Marker, Model, Object, ObjectId, ParagraphFlow,
    Snapshot, StyleId, TabStop,
};

use super::{ConversionDifference, ConversionEffect, ConversionSubject};
use crate::{OdfVersion, Result, odf};

/// Tab stops of a style or paragraph replace those of its parent in ODF, in Word they add to them.
fn tabs(model: &Model, own: &[TabStop], parent: Option<StyleId>) -> Result<Vec<TabStop>> {
    if own.is_empty() {
        return Ok(Vec::new());
    }
    let mut flow = ParagraphFlow {
        tabs: own.to_vec(),
        ..ParagraphFlow::default()
    };
    let mut next = parent;
    while let Some(id) = next {
        if let Some(name) = model.named_style(id)? {
            flow.inherit(&name.flow);
        }
        next = model.style(id)?.parent;
    }
    Ok(flow.tabs)
}

type Distances = (Option<i32>, Option<i32>, Option<i32>);

/// Start, end and first line of the paragraphs that count them in characters, as Word shows them.
fn distances(model: &Model) -> Result<BTreeMap<ObjectId, Distances>> {
    let mut found = BTreeMap::new();
    let mut grid = None;
    for id in model.walk() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        if let Some(section) = model.paragraph_properties(id)?.section.as_deref() {
            grid = section.grid;
        }
        let mut flow = model.resolved_paragraph(id)?.1;
        let counts = flow.character_indents;
        let stated = [counts.start, counts.end, counts.first_line];
        if stated.into_iter().flatten().any(|count| count != 0) {
            model.measure_indents(id, grid.as_ref(), &mut flow)?;
            found.insert(id, (flow.start, flow.end, flow.first_line));
        }
    }
    Ok(found)
}

fn hold(
    flow: &mut ParagraphFlow,
    alignment: &mut Option<Alignment>,
    version: OdfVersion,
) -> Vec<&'static str> {
    let mut lost = odf::hold_flow(flow, version);
    if *alignment == Some(Alignment::Distribute) {
        *alignment = Some(Alignment::Justify);
        lost.push("distributed-text");
    }
    lost
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    version: OdfVersion,
    differences: &mut Vec<ConversionDifference>,
) -> Result<Option<Snapshot>> {
    let base = materialized.as_ref().unwrap_or(source);
    let model = base.model();
    let mut note = |object: Option<ObjectId>, lost: Vec<&'static str>| {
        differences.extend(lost.into_iter().map(|name| ConversionDifference {
            subject: ConversionSubject::Layout {
                object,
                setting: name,
            },
            effect: ConversionEffect::Discard,
        }));
    };
    let distances = distances(source.model())?;
    let mut styles = Vec::new();
    for id in model.style_ids() {
        let Some(old) = model.named_style(id)? else {
            continue;
        };
        let style = model.style(id)?;
        let mut name = old.clone();
        name.flow.suppress_numbering = false;
        name.flow.character_indents = CharacterIndents::default();
        if name.flow.numbering.take().is_some() {
            // Its paragraphs get the list themselves.
            note(None, vec!["list-of-a-style"]);
        }
        name.flow.tabs = tabs(model, &old.flow.tabs, style.parent)?;
        note(
            None,
            hold(&mut name.flow, &mut name.paragraph.alignment, version),
        );
        if name != *old {
            styles.push((id, name, style.clone()));
        }
    }
    let listed = model
        .style_ids()
        .filter_map(|id| model.named_style(id).ok().flatten())
        .any(|name| name.flow.numbering.is_some());
    let mut lists = BTreeMap::new();
    let mut paragraphs = Vec::new();
    for id in model.walk() {
        if !matches!(model.object(id)?, Object::Paragraph(_)) {
            continue;
        }
        let old = model.paragraph_properties(id)?;
        let mut properties = old.clone();
        let mut format = model.paragraph_format(id)?;
        properties.flow.tabs = tabs(model, &old.flow.tabs, model.object_style(id)?)?;
        properties.flow.character_indents = CharacterIndents::default();
        if let Some(&(start, end, first_line)) = distances.get(&id) {
            properties.flow.start = start;
            properties.flow.end = end;
            properties.flow.first_line = first_line;
            note(Some(id), vec!["character-indent"]);
        }
        if listed && old.flow.numbering.is_none() && !old.flow.suppress_numbering {
            properties.flow.numbering = model.resolved_paragraph(id)?.1.numbering;
        }
        properties.flow.suppress_numbering = false;
        if let Some(number) = &mut properties.flow.numbering {
            let (levels, lost): &(Arc<[ListLevel]>, Vec<Vec<&'static str>>) = lists
                .entry(Arc::as_ptr(&number.levels).cast::<u8>() as usize)
                .or_insert_with(|| {
                    let (levels, lost) = odf::hold_levels(&number.levels);
                    (levels.into(), lost)
                });
            if **levels != *number.levels {
                number.levels = Arc::clone(levels);
            }
            let level = usize::from(number.level);
            if levels[level].marker == Marker::Bullet {
                number.restart = None;
            }
            note(Some(id), lost[level].clone());
        }
        note(
            Some(id),
            hold(&mut properties.flow, &mut format.alignment, version),
        );
        if properties != *old || format != model.paragraph_format(id)? {
            paragraphs.push((id, properties, format));
        }
    }
    if styles.is_empty() && paragraphs.is_empty() {
        return Ok(materialized);
    }
    let output = base.preview_edit(|tx| {
        for (id, name, style) in styles {
            tx.update_named_style(id, name, style)?;
        }
        for (id, properties, format) in paragraphs {
            tx.set_paragraph_properties(id, properties)?;
            tx.set_paragraph_format(id, format)?;
        }
        Ok(())
    })?;
    Ok(Some(output))
}
