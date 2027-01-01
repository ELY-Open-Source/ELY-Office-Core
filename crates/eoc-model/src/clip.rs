//! Copied content that a paste can still read after its document changed or closed.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::document::text::boundaries;
use crate::{CellRange, EditTarget, ModelError, Object, ObjectId, SlideId, Snapshot};

/// One body object, or a part of the text of a paragraph.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ClipPart {
    pub object: ObjectId,
    /// UTF-8 bytes of whole graphemes. `None` takes the object with its paragraph end and format.
    pub bytes: Option<Range<usize>>,
}

/// What a clip selects in its source.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClipContent {
    /// Paragraphs, tables, pictures and equations of a text body, in document order.
    Body(Vec<ClipPart>),
    Cells(CellRange),
    /// Drawings, tables and charts of one slide, in stacking order.
    Objects {
        slide: SlideId,
        objects: Vec<ObjectId>,
    },
    Slides(Vec<SlideId>),
}

/// An immutable source and the part of it that was copied. An import builds a source of its own.
#[derive(Clone)]
pub struct Clip {
    source: Snapshot,
    content: ClipContent,
    address: Option<String>,
}

impl Clip {
    /// Refuses an empty selection, repeated items and places that the source does not have.
    pub fn new(source: Snapshot, content: ClipContent) -> Result<Self, ModelError> {
        let model = source.model();
        match &content {
            ClipContent::Body(parts) => {
                distinct(parts.iter().map(|part| part.object))?;
                for ClipPart { object, bytes } in parts {
                    if model.slide_of(*object)?.is_some() || model.sheet(*object).is_some() {
                        return Err(ModelError::InvalidLocation);
                    }
                    let Some(bytes) = bytes else { continue };
                    let Object::Paragraph(text) = model.object(*object)? else {
                        return Err(ModelError::InvalidLocation);
                    };
                    let whole = |at| boundaries(text).any(|stop| stop == at);
                    if bytes.start > bytes.end || !whole(bytes.start) || !whole(bytes.end) {
                        return Err(ModelError::InvalidLocation);
                    }
                }
            }
            ClipContent::Cells(range) => {
                let Object::Table(table) = model.object(range.table)? else {
                    return Err(ModelError::InvalidLocation);
                };
                if !range.fits(table) {
                    return Err(ModelError::InvalidRange(*range));
                }
            }
            ClipContent::Objects { slide, objects } => {
                distinct(objects.iter().copied())?;
                for &object in objects {
                    if model.slide_of(object)? != Some(*slide) {
                        return Err(ModelError::InvalidLocation);
                    }
                }
            }
            ClipContent::Slides(slides) => {
                distinct(slides.iter().copied())?;
                for &slide in slides {
                    model.slide_settings(slide)?;
                }
            }
        }
        Ok(Self {
            source,
            content,
            address: None,
        })
    }

    /// Where other workbooks can find the source, for formulas that stay linked to it.
    pub fn with_address(self, address: Option<String>) -> Self {
        Self { address, ..self }
    }

    pub fn address(&self) -> Option<&str> {
        self.address.as_deref()
    }

    /// Tracked changes in the copied text. A paste brings only the text as it is after them.
    pub fn tracked_changes(&self) -> Result<usize, ModelError> {
        let ClipContent::Body(parts) = &self.content else {
            return Ok(0);
        };
        let mut count = 0;
        for ClipPart { object, bytes } in parts {
            let changes = self.source.model().revisions(*object)?.iter();
            let inside = changes.filter(|change| {
                bytes.as_ref().is_none_or(|bytes| {
                    // Removed text stands between two letters and counts at both ends.
                    if change.bytes.is_empty() {
                        (bytes.start..=bytes.end).contains(&change.bytes.start)
                    } else {
                        change.bytes.start < bytes.end && bytes.start < change.bytes.end
                    }
                })
            });
            count += inside.count();
        }
        Ok(count)
    }

    pub fn source(&self) -> &Snapshot {
        &self.source
    }

    pub fn content(&self) -> &ClipContent {
        &self.content
    }

    /// The text of a body part. Objects without text of their own have none.
    pub fn text(&self, part: &ClipPart) -> Option<&str> {
        let text = EditTarget::Object(part.object)
            .text(self.source.model())
            .ok()?;
        match &part.bytes {
            Some(bytes) => text.get(bytes.clone()),
            None => Some(text),
        }
    }
}

fn distinct<T: Ord>(mut items: impl Iterator<Item = T>) -> Result<(), ModelError> {
    let mut seen = BTreeSet::new();
    let repeated = items.any(|item| !seen.insert(item));
    if repeated || seen.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Document, Model, Table};

    #[test]
    fn a_clip_keeps_its_content_and_refuses_places_its_source_does_not_have() {
        let mut model = Model::default();
        let text = model
            .insert(Object::Paragraph("ae\u{301}z".to_owned()))
            .unwrap();
        let table = model
            .insert(Object::Table(Table::new(2, 2).unwrap()))
            .unwrap();
        let document = Document::new(model).unwrap();
        let source = document.snapshot().unwrap();
        let part = |object, bytes| ClipPart { object, bytes };
        let body = |parts| Clip::new(source.clone(), ClipContent::Body(parts));

        let clip = body(vec![part(text, Some(1..4)), part(table, None)]).unwrap();
        document
            .edit(source.version(), |tx| tx.remove(text).map(drop))
            .unwrap();
        let ClipContent::Body(parts) = clip.content() else {
            panic!()
        };
        assert_eq!(clip.text(&parts[0]), Some("e\u{301}"));
        assert_eq!(clip.text(&parts[1]), None);

        for parts in [
            vec![],
            vec![part(text, Some(0..2))],
            vec![part(text, Some(0..9))],
            vec![part(table, Some(0..0))],
            vec![part(text, None), part(text, None)],
        ] {
            assert!(body(parts.clone()).is_err(), "{parts:?}");
        }
        let cells = |row_count| {
            ClipContent::Cells(CellRange {
                table,
                first_row: 0,
                first_column: 0,
                row_count,
                column_count: 2,
            })
        };
        assert!(Clip::new(source.clone(), cells(2)).is_ok());
        assert!(Clip::new(source, cells(3)).is_err());
    }
}
