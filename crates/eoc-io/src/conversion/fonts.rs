//! Word names fonts for each script in its theme, defaults, styles and runs. ODT gets the ones of
//! the defaults and styles there, and text with other fonts gets them directly.
use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{EditTarget, Format, Model, Object, ObjectId, Snapshot, StyleId, StyleKind};

use crate::odf::{self, DocumentFonts, ScriptFonts};
use crate::{FileFormat, Result, held};

/// A letter of each script that ODF tells apart.
const LETTERS: [char; 3] = ['a', '\u{4E00}', '\u{5D0}'];

fn depth(model: &Model, mut style: StyleId) -> Result<usize> {
    let mut count = 0;
    while let Some(parent) = model.style(style)?.parent {
        style = parent;
        count += 1;
    }
    Ok(count)
}

/// What text of this style shows in ODT without fonts of its own.
fn inherited(
    model: &Model,
    fonts: &DocumentFonts,
    mut style: Option<StyleId>,
) -> Result<ScriptFonts> {
    while let Some(id) = style {
        let level = model.style(id)?;
        if let Some(family) = &level.format.font_family {
            return Ok([(); 3].map(|()| Some(family.clone())));
        }
        if let Some(name) = model.named_style(id)?
            && let Some(own) = fonts.styles.get(&name.key)
        {
            return Ok(own.clone());
        }
        style = level.parent;
    }
    Ok(fonts.defaults.clone())
}

/// The parts of a paragraph whose font differs from what ODT would show.
fn differing(
    source: &Model,
    model: &Model,
    id: ObjectId,
    text: &str,
    base: &ScriptFonts,
) -> Result<Vec<(Range<usize>, String)>> {
    let target = EditTarget::Object(id);
    let wanted = source.layout_formats(target)?;
    let direct = model.text_formats(id)?;
    let characters = &model.paragraph_properties(id)?.characters;
    let mut styled = BTreeMap::new();
    for span in characters {
        if let std::collections::btree_map::Entry::Vacant(entry) = styled.entry(span.style) {
            entry.insert(own_family(model, span.style)?);
        }
    }
    let mut found: Vec<(Range<usize>, String)> = Vec::new();
    let mut open = false;
    for (at, cluster) in eoc_model::clusters(text) {
        let end = at + cluster.len();
        let Some(slot) = cluster.chars().find_map(odf::script) else {
            open = false;
            continue;
        };
        let run = wanted.partition_point(|run| run.bytes.end <= at);
        let family = wanted
            .get(run)
            .filter(|run| run.bytes.start <= at)
            .and_then(|run| run.format.font_family.as_deref());
        let own = direct.partition_point(|run| run.bytes.end <= at);
        let own = direct
            .get(own)
            .filter(|run| run.bytes.start <= at)
            .and_then(|run| run.format.font_family.as_deref());
        let named = characters.partition_point(|span| span.bytes.end <= at);
        let named = characters
            .get(named)
            .filter(|span| span.bytes.start <= at)
            .and_then(|span| styled.get(&span.style))
            .and_then(Option::as_deref);
        let shown = own.or(named).or(base[slot].as_deref());
        match family {
            Some(family) if shown != Some(family) => {
                match found.last_mut() {
                    Some((bytes, last)) if open && bytes.end == at && last == family => {
                        bytes.end = end;
                    }
                    _ => found.push((at..end, family.to_owned())),
                }
                open = true;
            }
            _ => open = false,
        }
    }
    Ok(found)
}

/// The font that a character style gives by itself.
fn own_family(model: &Model, mut style: StyleId) -> Result<Option<String>> {
    loop {
        let level = model.style(style)?;
        if level.format.font_family.is_some() {
            return Ok(level.format.font_family.clone());
        }
        match level.parent {
            Some(parent) => style = parent,
            None => return Ok(None),
        }
    }
}

pub(super) fn settle(
    source: &Snapshot,
    materialized: Option<Snapshot>,
    target: FileFormat,
) -> Result<(Option<Snapshot>, DocumentFonts)> {
    let base = materialized.as_ref().unwrap_or(source);
    let (origin, model) = (source.model(), base.model());
    let mut fonts = DocumentFonts::default();
    let Some(faces) = origin.default_fonts() else {
        return Ok((materialized, fonts));
    };
    fonts.defaults = LETTERS.map(|c| faces.family(c, origin.theme()).map(str::to_owned));
    fonts.format = origin.word_settings().default_format.clone();
    held::hold(&mut fonts.format, target);
    let mut samples: BTreeMap<StyleId, ObjectId> = BTreeMap::new();
    let mut paragraphs = Vec::new();
    for id in origin.walk() {
        let Object::Paragraph(text) = origin.object(id)? else {
            continue;
        };
        if model.object(id).is_err() {
            continue;
        }
        let style = model.object_style(id)?;
        if let Some(style) = style
            && origin.object_style(id)? == Some(style)
            && origin.paragraph_properties(id)?.mark == Format::default()
        {
            samples.entry(style).or_insert(id);
        }
        paragraphs.push((id, text.as_str(), style));
    }
    let mut styles = Vec::new();
    for (&style, &id) in &samples {
        if let Some(name) = model.named_style(style)?
            && name.kind == StyleKind::Paragraph
            && model.style(style)?.format.font_family.is_none()
        {
            styles.push((depth(model, style)?, style, id, name.key.clone()));
        }
    }
    // Parents first, so that a style repeats nothing that it takes over.
    styles.sort_by_key(|(depth, ..)| *depth);
    for (_, style, id, key) in styles {
        let mut wanted = ScriptFonts::default();
        for (slot, letter) in wanted.iter_mut().zip(LETTERS) {
            *slot = origin.mark_format_of(id, letter)?.font_family;
        }
        if wanted != inherited(model, &fonts, Some(style))? {
            fonts.styles.insert(key, wanted);
        }
    }
    let mut known = BTreeMap::new();
    let mut edits = Vec::new();
    for (id, text, style) in paragraphs {
        if let std::collections::btree_map::Entry::Vacant(entry) = known.entry(style) {
            entry.insert(inherited(model, &fonts, style)?);
        }
        let parts = differing(origin, model, id, text, &known[&style])?;
        if !parts.is_empty() {
            edits.push((id, parts));
        }
    }
    if edits.is_empty() {
        return Ok((materialized, fonts));
    }
    let output = base.preview_edit(|tx| {
        for (id, parts) in edits {
            for (bytes, family) in parts {
                let format = Format {
                    font_family: Some(family),
                    ..Format::default()
                };
                tx.set_text_format(id, bytes, format)?;
            }
        }
        Ok(())
    })?;
    Ok((Some(output), fonts))
}
