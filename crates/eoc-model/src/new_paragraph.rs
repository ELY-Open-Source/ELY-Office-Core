//! A new paragraph goes on with the format of the one it is typed in, as in Word.
use std::ops::Range;

use crate::{
    CharacterStyle, Model, ModelError, Object, ObjectId, ParagraphFormat, ParagraphProperties,
    Place, ReferenceKind, StoryId, StyleId, TextFormat, Transaction,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ParagraphPlace {
    /// As typed at the start of this object. It takes the format of a paragraph and the text that begins it.
    Before(ObjectId),
    /// As typed at the end of this object. A paragraph goes on with its format, or with the style that its own one names.
    After(ObjectId),
    /// Behind everything else in the document.
    End,
}

impl Model {
    pub(crate) fn index(&self, id: ObjectId) -> Result<usize, ModelError> {
        let found = self.order.index_of(&id);
        found.ok_or(ModelError::MissingObject(id))
    }

    /// The position behind an object and the pictures that hang on it.
    fn index_after(&self, id: ObjectId) -> Result<usize, ModelError> {
        let first = self.index(id)? + 1;
        let hangs = |key: &&ObjectId| {
            let anchor = self.objects[*key].picture_anchor;
            anchor.is_some_and(|(owner, _)| owner == id)
        };
        Ok(first + self.order.iter().skip(first).take_while(hangs).count())
    }

    /// The style of a paragraph that follows one of this style, where the style names another one.
    fn next_style(&self, style: Option<StyleId>) -> Option<StyleId> {
        self.style_by_key(self.named_style(style?).ok()??.next.as_deref()?)
    }

    /// Adds a paragraph with the format of its neighbour. A host that wants another one sets it afterwards.
    pub fn insert_paragraph(
        &mut self,
        text: String,
        place: ParagraphPlace,
    ) -> Result<ObjectId, ModelError> {
        if let ParagraphPlace::Before(id) | ParagraphPlace::After(id) = place
            && let Place::Story { story, index } = self.place(id)?
        {
            return self.insert_beside(text, place, id, (story, index));
        }
        let (index, neighbour) = match place {
            ParagraphPlace::End => match self.block_before(self.order.len()) {
                Some(last) => return self.insert_paragraph(text, ParagraphPlace::After(last)),
                None => (self.order.len(), None),
            },
            ParagraphPlace::Before(id) => {
                let index = self.index(id)?;
                match self.body_paragraph(index) {
                    Some(_) => (index, Some(id)),
                    // Nothing can be typed before a table or a picture, but behind the paragraph that stands there.
                    None => match self.block_before(index) {
                        Some(previous) => {
                            return self.insert_paragraph(text, ParagraphPlace::After(previous));
                        }
                        None => (index, None),
                    },
                }
            }
            ParagraphPlace::After(id) => {
                let paragraph = self.body_paragraph(self.index(id)?);
                (self.index_after(id)?, paragraph)
            }
        };
        // Inside the entries of a contents list a new paragraph is one of them.
        let listed = match self.body_paragraph(index) {
            Some(next) => {
                let previous = index
                    .checked_sub(1)
                    .and_then(|at| self.order.get(at))
                    .copied();
                self.inside_contents(previous, next)?
            }
            None => false,
        };
        let all = 0..text.len();
        let new = self.insert_at(Object::Paragraph(text), self.deck.last(), index)?;
        if let Some(neighbour) = neighbour {
            self.go_on(new, all, neighbour, place)?;
        }
        if listed {
            let mut properties = self.paragraph_properties(new)?.clone();
            properties.continues_contents = true;
            self.set_paragraph_properties(new, properties)?;
        }
        Ok(new)
    }

    /// The same in a table cell, which has neither sections nor contents lists.
    fn insert_beside(
        &mut self,
        text: String,
        place: ParagraphPlace,
        id: ObjectId,
        (story, index): (StoryId, usize),
    ) -> Result<ObjectId, ModelError> {
        let after = matches!(place, ParagraphPlace::After(_));
        let hangs = |key: &&ObjectId| {
            let anchor = self.objects[*key].picture_anchor;
            anchor.is_some_and(|(owner, _)| owner == id)
        };
        let pictures = self.story(story)?[index + 1..].iter().take_while(hangs);
        let at = if after {
            index + 1 + pictures.count()
        } else {
            index
        };
        let all = 0..text.len();
        let new = self.insert_in_story(story, at, Object::Paragraph(text))?;
        if matches!(self.object(id)?, Object::Paragraph(_)) {
            self.go_on(new, all, id, place)?;
        }
        Ok(new)
    }

    fn go_on(
        &mut self,
        new: ObjectId,
        all: Range<usize>,
        neighbour: ObjectId,
        place: ParagraphPlace,
    ) -> Result<(), ModelError> {
        let before = matches!(place, ParagraphPlace::Before(_));
        let mut old = self.paragraph_properties(neighbour)?.clone();
        let mut properties = ParagraphProperties {
            mark: old.mark.clone(),
            flow: old.flow.clone(),
            ..ParagraphProperties::default()
        };
        let mut style = self.object_style(neighbour)?;
        let mut format = self.paragraph_format(neighbour)?;
        if before {
            let empty =
                matches!(self.object(neighbour)?, Object::Paragraph(text) if text.is_empty());
            // A link begins behind the place where the text is typed.
            let linked = old.references.iter().any(|link| {
                link.bytes.start == 0 && matches!(link.kind, ReferenceKind::Hyperlink(_))
            });
            if !empty && !linked {
                let first = self.text_formats(neighbour)?.first();
                properties.mark = first
                    .filter(|run| run.bytes.start == 0)
                    .map(|run| run.format.clone())
                    .unwrap_or_default();
                let named = old.characters.first();
                if let Some(span) = named.filter(|span| span.bytes.start == 0)
                    && !all.is_empty()
                {
                    properties.characters.push(CharacterStyle {
                        bytes: all.clone(),
                        style: span.style,
                    });
                }
            }
            // A list starts again at its first paragraph, which is the new one now.
            if let Some(list) = &mut old.flow.numbering
                && list.restart.take().is_some()
            {
                self.set_paragraph_properties(neighbour, old)?;
            }
        } else {
            if let Some(next) = self.next_style(style) {
                style = Some(next);
                format = ParagraphFormat::default();
                properties = ParagraphProperties::default();
            }
            if let Some(list) = &mut properties.flow.numbering {
                list.restart = None;
            }
        }
        let run = TextFormat {
            bytes: all,
            format: properties.mark.clone(),
        };
        self.set_style(new, style)?;
        self.set_paragraph_format(new, format)?;
        self.set_paragraph_properties(new, properties)?;
        if !run.bytes.is_empty() && run.format != crate::Format::default() {
            self.record_text_formats(new, &[run])?;
        }
        if before && self.cell_of(new).is_none() {
            self.enter_section(new)?;
        }
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn insert_paragraph(
        &mut self,
        text: String,
        place: ParagraphPlace,
    ) -> Result<ObjectId, ModelError> {
        let id = self.0.insert_paragraph(text, place)?;
        self.mark_added(id);
        Ok(id)
    }
}
