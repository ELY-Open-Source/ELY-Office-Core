//! Slide objects as paragraphs, tables and pictures, for formats without slides.

use std::collections::HashMap;

use eoc_model::{
    Alignment, CellLayout, Clip, ClipContent, ClipPart, Document, Drawing, Location, Model, Object,
    ObjectId, ParagraphFlow, ParagraphFormat, ParagraphProperties, Shape, SlideId, Table,
    TextFormat,
};

use crate::{ConversionDifference, ConversionEffect, ConversionSubject, Error, Result};

/// The text, tables and pictures of slide objects, from the lowest to the highest.
struct Flat {
    /// Nothing when no object has any of these.
    clip: Option<Clip>,
    /// The slide object behind each object of the clip.
    origins: HashMap<ObjectId, ObjectId>,
    /// What each slide object loses. Its place on the slide is always lost.
    losses: Vec<(ObjectId, ConversionEffect)>,
}

/// Write a clip without cells as running text. Losses name the objects of the source.
pub(super) fn write_body<T>(
    clip: &Clip,
    write: impl FnOnce(&Model, &[ClipPart]) -> Result<(T, Vec<ConversionDifference>)>,
) -> Result<(T, Vec<ConversionDifference>)> {
    let model = clip.source().model();
    let flat = match clip.content() {
        ClipContent::Body(parts) => return write(model, parts),
        ClipContent::Cells(_) => return Err(Error::Unrepresentable),
        ClipContent::Objects { objects, .. } => of_objects(model, objects)?,
        ClipContent::Slides(slides) => of_slides(model, slides)?,
    };
    let (written, mut inner) = match flat.clip.as_ref().map(|clip| (clip, clip.content())) {
        Some((clip, ClipContent::Body(parts))) => write(clip.source().model(), parts)?,
        _ => write(model, &[])?,
    };
    for loss in &mut inner {
        if let ConversionSubject::Diagnostic(Location::Object(id)) = &mut loss.subject
            && let Some(origin) = flat.origins.get(id)
        {
            *id = *origin;
        }
    }
    let objects = flat.losses.into_iter();
    let objects = objects.map(|(id, effect)| ConversionDifference {
        subject: ConversionSubject::Diagnostic(Location::Object(id)),
        effect,
    });
    Ok((written, objects.chain(inner).collect()))
}

fn of_objects(source: &Model, objects: &[ObjectId]) -> Result<Flat> {
    let mut ids = Vec::new();
    let mut waiting: Vec<_> = objects.iter().rev().copied().collect();
    while let Some(id) = waiting.pop() {
        match source.object(id)? {
            Object::Drawing(Drawing {
                shape: Shape::Group(members),
                ..
            }) => waiting.extend(members.iter().rev()),
            _ => ids.push(id),
        }
    }
    flatten(source, ids)
}

fn of_slides(source: &Model, slides: &[SlideId]) -> Result<Flat> {
    let mut ids = Vec::new();
    for &slide in slides {
        // The members of a group follow it in the layers.
        for layer in source.slide_layers(slide)? {
            let group = matches!(
                source.object(layer.id)?,
                Object::Drawing(Drawing {
                    shape: Shape::Group(_),
                    ..
                })
            );
            if !group {
                ids.push(layer.id);
            }
        }
    }
    flatten(source, ids)
}

fn flatten(source: &Model, ids: Vec<ObjectId>) -> Result<Flat> {
    let mut model = Model::default();
    let mut origins = HashMap::new();
    let mut losses = Vec::new();
    for id in ids {
        let mut effect = ConversionEffect::Rewrite;
        match source.object(id)? {
            Object::Table(table) => {
                let table = plain(source, table)?;
                origins.insert(model.insert(Object::Table(table))?, id);
            }
            Object::Drawing(drawing) => match &drawing.shape {
                Shape::TextBox(_) => {
                    for new in paragraphs(source, id, &mut model)? {
                        origins.insert(new, id);
                    }
                }
                Shape::Picture(_) => {
                    let inline = Drawing {
                        left_emu: 0,
                        top_emu: 0,
                        ..drawing.clone()
                    };
                    origins.insert(model.insert(Object::Drawing(inline))?, id);
                }
                _ => effect = ConversionEffect::Discard,
            },
            _ => effect = ConversionEffect::Discard,
        }
        losses.push((id, effect));
    }
    let parts: Vec<_> = model
        .order()
        .iter()
        .map(|&object| ClipPart {
            object,
            bytes: None,
        })
        .collect();
    let clip = if parts.is_empty() {
        None
    } else {
        let source = Document::new(model)?.snapshot()?;
        Some(Clip::new(source, ClipContent::Body(parts))?)
    };
    Ok(Flat {
        clip,
        origins,
        losses,
    })
}

/// The table with its styles written into the cells, because the styles belong to the other document.
fn plain(source: &Model, table: &Table) -> Result<Table> {
    let mut out = table.clone();
    let mut layout = table.document_layout().cloned().unwrap_or_default();
    for (at, cell) in table.cells() {
        let Some(style) = cell.style else { continue };
        let mut format = source.resolve_style(style)?;
        let look: &mut CellLayout = layout.cells.entry(at).or_default();
        format.overlay(&look.format);
        look.format = format;
        let mut cell = cell.clone();
        cell.style = None;
        out.set_typed(at.0, at.1, cell, table.value(at.0, at.1))?;
    }
    out.set_document_layout(layout)?;
    Ok(out)
}

/// The paragraphs of a text box as they look on the slide.
fn paragraphs(source: &Model, id: ObjectId, model: &mut Model) -> Result<Vec<ObjectId>> {
    let shown = source.effective_box(id)?;
    let breaks = source.box_design(id)?.map(|design| &design.soft_breaks);
    if shown.text().is_empty() {
        return Ok(Vec::new());
    }
    let mut lines = (0u32..).zip(&shown.paragraphs).peekable();
    let mut added = Vec::new();
    while let Some((_, first)) = lines.next() {
        let mut text = shown.text()[first.bytes.clone()].to_owned();
        let mut runs = first.formats.clone();
        while let Some((_, next)) =
            lines.next_if(|(index, _)| breaks.is_some_and(|breaks| breaks.contains(index)))
        {
            text.push('\n');
            let start = text.len();
            text.push_str(&shown.text()[next.bytes.clone()]);
            runs.extend(next.formats.iter().map(|run| TextFormat {
                bytes: run.bytes.start + start..run.bytes.end + start,
                format: run.format.clone(),
            }));
        }
        let new = model.insert(Object::Paragraph(text))?;
        if !runs.is_empty() {
            model.record_text_formats(new, &runs)?;
        }
        if first.alignment != Alignment::Start {
            model.set_paragraph_format(
                new,
                ParagraphFormat {
                    alignment: Some(first.alignment),
                    ..ParagraphFormat::default()
                },
            )?;
        }
        let flow = ParagraphFlow {
            numbering: first
                .flow
                .numbering
                .clone()
                .filter(|_| !first.bytes.is_empty() && !first.flow.suppress_numbering),
            start: first.flow.start,
            first_line: first.flow.first_line,
            bidi: first.flow.bidi,
            ..ParagraphFlow::default()
        };
        if flow != ParagraphFlow::default() {
            model.set_paragraph_properties(
                new,
                ParagraphProperties {
                    flow,
                    ..ParagraphProperties::default()
                },
            )?;
        }
        added.push(new);
    }
    Ok(added)
}
