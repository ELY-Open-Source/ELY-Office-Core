use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    CharacterStyle, Clip, ClipContent, ClipPart, EditTarget, Format, Model, ModelError, Object,
    ObjectId, ParagraphProperties, ReferenceKind, Shape, TextFormat, TextReference, Transaction,
};

use eoc_text::Position;

use super::Transfer;

/// What a paste added.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BodyPaste {
    /// New body objects in document order.
    pub objects: Vec<ObjectId>,
    /// The caret behind the pasted content.
    pub end: (ObjectId, usize),
}

fn meet(a: &Range<usize>, b: &Range<usize>) -> Option<Range<usize>> {
    let range = a.start.max(b.start)..a.end.min(b.end);
    (range.start < range.end).then_some(range)
}

/// A part of a paragraph's text with what belongs to its letters, measured from its start.
struct Piece {
    text: String,
    formats: Vec<TextFormat>,
    characters: Vec<CharacterStyle>,
    links: Vec<TextReference>,
}

impl Piece {
    fn take(model: &Model, id: ObjectId, bytes: &Range<usize>) -> Result<Self, ModelError> {
        let text = EditTarget::Object(id).text(model)?;
        let text = text.get(bytes.clone()).ok_or(ModelError::InvalidLocation)?;
        let part = |range: &Range<usize>| {
            let part = meet(range, bytes)?;
            Some(part.start - bytes.start..part.end - bytes.start)
        };
        let formats = model.text_formats(id)?.iter().filter_map(|run| {
            Some(TextFormat {
                bytes: part(&run.bytes)?,
                format: run.format.clone(),
            })
        });
        let properties = model.paragraph_properties(id)?;
        let characters = properties.characters.iter().filter_map(|span| {
            Some(CharacterStyle {
                bytes: part(&span.bytes)?,
                style: span.style,
            })
        });
        let links = properties
            .references
            .iter()
            .filter(|r| matches!(r.kind, ReferenceKind::Hyperlink(_)))
            .filter_map(|link| {
                Some(TextReference {
                    bytes: part(&link.bytes)?,
                    kind: link.kind.clone(),
                })
            });
        Ok(Self {
            text: text.to_owned(),
            formats: formats.collect(),
            characters: characters.collect(),
            links: links.collect(),
        })
    }

    /// Writes the piece into a paragraph, which keeps its own paragraph format.
    fn put(self, tx: &mut Transaction<'_>, target: ObjectId, at: usize) -> Result<(), ModelError> {
        if self.text.is_empty() {
            return Ok(());
        }
        let end = at + self.text.len();
        let moved = |range: Range<usize>| range.start + at..range.end + at;
        let before = tx.model().paragraph_properties(target)?.clone();
        tx.replace_utf8(EditTarget::Object(target), &[(at..at, &self.text)])?;
        let whole = EditTarget::Object(target).text(tx.model())?.to_owned();
        // A combining mark can join the pasted text with the letter beside it.
        let stop = |byte| eoc_text::boundary(&whole, Position::Utf8(byte)).is_some();
        if stop(at) && stop(end) {
            // The new text would otherwise take over the format of its neighbours.
            tx.set_text_format(target, at..end, Format::default())?;
        }
        for run in self.formats {
            let bytes = moved(run.bytes);
            if stop(bytes.start) && stop(bytes.end) {
                tx.set_text_format(target, bytes, run.format)?;
            }
        }
        let inside = |range: &Range<usize>| meet(range, &(at..end)).is_some();
        let linked = |r: &TextReference| matches!(r.kind, ReferenceKind::Hyperlink(_));
        let mut next = tx.model().paragraph_properties(target)?.clone();
        let old = next.clone();
        if stop(at) && stop(end) {
            // A link or a style that only touches the caret does not take in the pasted text.
            let beside = |was: &Range<usize>| {
                if was.start == at {
                    Some(end..end + was.len())
                } else {
                    (was.end == at).then(|| was.clone())
                }
            };
            for (now, was) in next.characters.iter_mut().zip(&before.characters) {
                now.bytes = beside(&was.bytes).unwrap_or(now.bytes.clone());
            }
            for (now, was) in next.references.iter_mut().zip(&before.references) {
                if linked(was) {
                    now.bytes = beside(&was.bytes).unwrap_or(now.bytes.clone());
                }
            }
        }
        if !next.characters.iter().any(|span| inside(&span.bytes)) {
            let spans = self.characters.into_iter();
            next.characters.extend(spans.map(|span| CharacterStyle {
                bytes: moved(span.bytes),
                ..span
            }));
            next.characters.sort_by_key(|span| span.bytes.start);
        }
        // A link cannot hold another one, so text pasted into a link joins that link.
        if !next
            .references
            .iter()
            .any(|r| linked(r) && inside(&r.bytes))
        {
            let links = self.links.into_iter();
            next.references.extend(links.map(|link| TextReference {
                bytes: moved(link.bytes),
                ..link
            }));
            next.references.sort_by_key(|r| r.bytes.start);
        }
        if next != old {
            tx.set_paragraph_properties(target, next)?;
        }
        Ok(())
    }
}

struct Paste<'a> {
    transfer: Transfer<'a>,
    source: &'a Model,
    /// Every pasted paragraph with the source bytes it took and where they begin in it.
    placed: BTreeMap<ObjectId, (ObjectId, Range<usize>, usize)>,
    objects: Vec<ObjectId>,
}

impl Paste<'_> {
    /// Puts a part of a source paragraph into another one and returns where it ends.
    fn merge(
        &mut self,
        tx: &mut Transaction<'_>,
        id: ObjectId,
        bytes: Range<usize>,
        (target, at): (ObjectId, usize),
    ) -> Result<usize, ModelError> {
        let mut piece = Piece::take(self.source, id, &bytes)?;
        for span in &mut piece.characters {
            span.style = self.transfer.remap(span.style)?;
        }
        piece.put(tx, target, at)?;
        let end = at + bytes.len();
        self.placed.insert(id, (target, bytes, at));
        Ok(end)
    }

    /// Adds a paragraph with a part of a source paragraph and its paragraph format.
    fn part(
        &mut self,
        tx: &mut Transaction<'_>,
        id: ObjectId,
        bytes: Range<usize>,
    ) -> Result<ObjectId, ModelError> {
        let from = self.source.paragraph_properties(id)?;
        let mut flow = from.flow.clone();
        if let Some(list) = &mut flow.numbering {
            self.transfer.numbering(list)?;
        }
        let new = tx.insert(Object::Paragraph(String::new()))?;
        if let Some(style) = self.source.object_style(id)? {
            tx.set_style(new, Some(self.transfer.remap(style)?))?;
        }
        tx.set_paragraph_format(new, self.source.paragraph_format(id)?)?;
        let properties = ParagraphProperties {
            mark: from.mark.clone(),
            flow,
            ..ParagraphProperties::default()
        };
        tx.set_paragraph_properties(new, properties)?;
        self.merge(tx, id, bytes, (new, 0))?;
        Ok(new)
    }

    fn whole(&mut self, tx: &mut Transaction<'_>, id: ObjectId) -> Result<ObjectId, ModelError> {
        let object = self.source.object(id)?;
        let new = match object {
            Object::Paragraph(text) => {
                let all = 0..text.len();
                let bookmark = |r: &TextReference| matches!(r.kind, ReferenceKind::Bookmark(_));
                let properties = self.source.paragraph_properties(id)?;
                let new = if properties.references.iter().any(bookmark) {
                    // The names stay with the original, so that links to them stay unique.
                    self.part(tx, id, all.clone())?
                } else {
                    self.transfer.insert(tx, id)?
                };
                self.placed.insert(id, (new, all, 0));
                return Ok(new);
            }
            Object::Table(table) => {
                let mut table = table.clone();
                let styled: Vec<_> = table
                    .cells()
                    .filter(|(_, cell)| cell.style.is_some())
                    .map(|(at, cell)| (at, cell.clone()))
                    .collect();
                for ((row, column), mut cell) in styled {
                    cell.style = cell.style.map(|s| self.transfer.remap(s)).transpose()?;
                    let value = table.value(row, column);
                    table
                        .set_typed(row, column, cell, value)
                        .map_err(|_| ModelError::InvalidLocation)?;
                }
                tx.insert(Object::Table(table))?
            }
            Object::Equation(_) => tx.insert(object.clone())?,
            Object::Drawing(drawing)
                if !matches!(drawing.shape, Shape::Group(_) | Shape::Connector { .. }) =>
            {
                let new = tx.insert(object.clone())?;
                if let Some(style) = self.source.drawing_style(id)? {
                    tx.set_drawing_style(new, style.clone())?;
                }
                if let Some(layout) = self.source.picture_layout(id)? {
                    tx.set_picture_layout(new, layout.clone())?;
                }
                new
            }
            Object::Drawing(_) | Object::Chart(_) => return Err(ModelError::InvalidLocation),
        };
        if let Some(style) = self.source.object_style(id)? {
            tx.set_style(new, Some(self.transfer.remap(style)?))?;
        }
        Ok(new)
    }

    /// Ties a pasted picture to the copy of its paragraph, or to the caret without one.
    fn anchor(
        &self,
        tx: &mut Transaction<'_>,
        picture: ObjectId,
        new: ObjectId,
        caret: (ObjectId, usize),
    ) -> Result<(), ModelError> {
        let Some((owner, byte)) = self.source.picture_anchor(picture)? else {
            return Ok(());
        };
        let (paragraph, at) = match self.placed.get(&owner) {
            Some((copy, bytes, at)) if (bytes.start..=bytes.end).contains(&byte) => {
                (*copy, at + byte - bytes.start)
            }
            _ => caret,
        };
        tx.set_picture_anchor(new, paragraph, at)
    }
}

/// Moves the text behind a byte, with its links and pictures, into a new paragraph after it.
fn split(tx: &mut Transaction<'_>, id: ObjectId, at: usize) -> Result<ObjectId, ModelError> {
    let model = tx.model();
    let rest = at..EditTarget::Object(id).text(model)?.len();
    let piece = Piece::take(model, id, &rest)?;
    let from = model.paragraph_properties(id)?;
    let properties = ParagraphProperties {
        mark: from.mark.clone(),
        flow: from.flow.clone(),
        ..ParagraphProperties::default()
    };
    let (style, format) = (model.object_style(id)?, model.paragraph_format(id)?);
    let index = place(model, id)?;
    let mut pictures = Vec::new();
    for &picture in model.order() {
        if let Some((owner, byte)) = model.picture_anchor(picture)?
            && owner == id
            && byte > at
        {
            pictures.push((picture, byte - at));
        }
    }
    let new = tx.insert(Object::Paragraph(String::new()))?;
    tx.set_style(new, style)?;
    tx.set_paragraph_format(new, format)?;
    tx.set_paragraph_properties(new, properties)?;
    piece.put(tx, new, 0)?;
    tx.move_to(new, index + 1)?;
    for (picture, byte) in pictures {
        tx.set_picture_anchor(picture, new, byte)?;
    }
    tx.replace_utf8(EditTarget::Object(id), &[(rest, "")])?;
    Ok(new)
}

fn place(model: &Model, id: ObjectId) -> Result<usize, ModelError> {
    let mut order = model.order().iter();
    order
        .position(|&other| other == id)
        .ok_or(ModelError::MissingObject(id))
}

/// Replaces a range of one paragraph with a text body. Whole objects go between the paragraphs,
/// and a paragraph in which they are pasted is split around them.
pub fn paste_body(
    tx: &mut Transaction<'_>,
    clip: &Clip,
    local: bool,
    (paragraph, bytes): (ObjectId, Range<usize>),
) -> Result<BodyPaste, ModelError> {
    let ClipContent::Body(parts) = clip.content() else {
        return Err(ModelError::InvalidLocation);
    };
    let source = clip.source().model();
    let styled = |id: &ObjectId| {
        let object = source.object(*id);
        matches!(object, Ok(Object::Paragraph(_) | Object::Table(_)))
    };
    let ids: Vec<_> = parts.iter().map(|p| p.object).filter(styled).collect();
    let mut transfer = Transfer::new(source, tx.model(), &ids, local)?;
    transfer.import_styles(tx)?;
    let mut paste = Paste {
        transfer,
        source,
        placed: BTreeMap::new(),
        objects: Vec::new(),
    };
    let mut caret = (paragraph, bytes.start);
    tx.replace_utf8(EditTarget::Object(paragraph), &[(bytes, "")])?;

    let floating = |part: &&ClipPart| {
        source
            .picture_anchor(part.object)
            .is_ok_and(|a| a.is_some())
    };
    let pictures: Vec<_> = parts.iter().filter(floating).collect();
    let mut flow: Vec<_> = parts.iter().filter(|part| !floating(part)).collect();
    if let Some(ClipPart {
        object,
        bytes: Some(bytes),
    }) = flow.first()
    {
        caret.1 = paste.merge(tx, *object, bytes.clone(), caret)?;
        flow.remove(0);
    }
    if !flow.is_empty() {
        let last = flow.pop_if(|part| part.bytes.is_some());
        let length = EditTarget::Object(paragraph).text(tx.model())?.len();
        let behind = (caret.1 > 0 && (caret.1 < length || last.is_some()))
            .then(|| split(tx, paragraph, caret.1))
            .transpose()?;
        let at = place(tx.model(), paragraph)?;
        let first = if caret.1 > 0 { at + 1 } else { at };
        for (index, part) in (first..).zip(flow) {
            let new = match &part.bytes {
                Some(bytes) => paste.part(tx, part.object, bytes.clone())?,
                None => paste.whole(tx, part.object)?,
            };
            tx.move_to(new, index)?;
            paste.objects.push(new);
        }
        let next = behind.or((caret.1 == 0).then_some(paragraph));
        caret = match (next, paste.objects.last()) {
            (Some(next), _) => (next, 0),
            (None, Some(&last)) if matches!(tx.model().object(last)?, Object::Paragraph(_)) => {
                (last, EditTarget::Object(last).text(tx.model())?.len())
            }
            (None, _) => caret,
        };
        if let Some(part) = last
            && let Some(bytes) = &part.bytes
        {
            caret.1 = paste.merge(tx, part.object, bytes.clone(), caret)?;
        }
    }
    for part in pictures {
        let new = paste.whole(tx, part.object)?;
        paste.anchor(tx, part.object, new, caret)?;
        paste.objects.push(new);
    }
    Ok(BodyPaste {
        objects: paste.objects,
        end: caret,
    })
}
