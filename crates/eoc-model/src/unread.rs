//! Content a reader found but the model cannot hold. Nothing may leave it out without saying so.

use std::ops::Range;
use std::sync::Arc;

use crate::{Location, Model, ModelError, Object, ObjectId, Transaction};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UnreadKind {
    Table,
    Drawing,
    TextBox,
    Chart,
    /// OLE objects, controls and ink.
    Embedded,
    Equation,
    Note,
    /// Characters, symbols or ruby inside a paragraph.
    Text,
    /// Any other block, such as an imported document or custom XML.
    Block,
}

impl UnreadKind {
    /// A marked box can stand for it on a page. Text, tables and cells cannot be left out like that.
    pub fn is_object(self) -> bool {
        matches!(self, Self::Drawing | Self::Chart | Self::Embedded)
    }
}

/// The pages on which a header or footer variant prints.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum RunningPages {
    Odd,
    Even,
    First,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnreadPlace {
    /// A block of its own after this body object, or before every other one.
    After(Option<ObjectId>),
    /// Inside the text of this paragraph.
    Inside(ObjectId),
    /// In a header or footer of the section that this paragraph opens.
    Running {
        section: ObjectId,
        footer: bool,
        pages: RunningPages,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnreadContent {
    pub kind: UnreadKind,
    pub place: UnreadPlace,
    pub part: Arc<str>,
    /// UTF-8 bytes of its markup in the part.
    pub bytes: Range<usize>,
    /// Stored or estimated width and height in EMUs. Zero is unknown.
    pub size: [i64; 2],
    /// Takes up height in the text, unlike a floating object.
    pub flows: bool,
}

impl UnreadContent {
    pub fn location(&self) -> Location {
        Location::Source {
            part: Arc::clone(&self.part),
            bytes: self.bytes.clone(),
            object: match self.place {
                UnreadPlace::Inside(object) => Some(object),
                UnreadPlace::After(_) | UnreadPlace::Running { .. } => None,
            },
        }
    }

    fn owner(&self) -> Option<ObjectId> {
        match self.place {
            UnreadPlace::After(object) => object,
            UnreadPlace::Inside(object)
            | UnreadPlace::Running {
                section: object, ..
            } => Some(object),
        }
    }
}

impl Model {
    /// Body content that is in the source but not in this model, in the order of its parts.
    pub fn unread(&self) -> &[UnreadContent] {
        self.unread.as_deref().map_or(&[], Vec::as_slice)
    }

    pub fn record_unread(&mut self, item: UnreadContent) -> Result<(), ModelError> {
        if let Some(owner) = item.owner() {
            let paragraph = matches!(self.object(owner)?, Object::Paragraph(_));
            if !paragraph && !matches!(item.place, UnreadPlace::After(_)) {
                return Err(ModelError::InvalidLocation);
            }
        }
        if item.bytes.is_empty() || item.size.iter().any(|&side| side < 0) {
            return Err(ModelError::InvalidLocation);
        }
        Arc::make_mut(self.unread.get_or_insert_default()).push(item);
        Ok(())
    }

    /// The last object before a position that stands in the text by itself.
    pub fn block_before(&self, index: usize) -> Option<ObjectId> {
        self.order
            .iter()
            .take(index)
            .rev()
            .find(|id| self.objects[id].picture_anchor.is_none())
            .copied()
    }

    /// Blocks stay where they are when the object before them leaves its position.
    pub(crate) fn release_unread(&mut self, id: ObjectId, index: usize, removed: bool) {
        if !self.unread().iter().any(|item| item.owner() == Some(id)) {
            return;
        }
        let before = self.block_before(index);
        if let Some(items) = &mut self.unread {
            let items = Arc::make_mut(items);
            for item in items.iter_mut() {
                if item.place == UnreadPlace::After(Some(id)) {
                    item.place = UnreadPlace::After(before);
                }
            }
            items.retain(|item| !removed || item.owner() != Some(id));
        }
    }

    /// Headers and footers go with the settings of their section, unless others take their place.
    pub(crate) fn move_running(
        &mut self,
        from: ObjectId,
        to: ObjectId,
        keep: impl Fn(bool, RunningPages) -> bool,
    ) {
        let running = |item: &UnreadContent| match item.place {
            UnreadPlace::Running {
                section,
                footer,
                pages,
            } if section == from => Some((footer, pages)),
            _ => None,
        };
        if !self.unread().iter().any(|item| running(item).is_some()) {
            return;
        }
        if let Some(items) = &mut self.unread {
            let items = Arc::make_mut(items);
            items.retain(|item| running(item).is_none_or(|(footer, pages)| keep(footer, pages)));
            for item in items.iter_mut() {
                if let Some((footer, pages)) = running(item) {
                    item.place = UnreadPlace::Running {
                        section: to,
                        footer,
                        pages,
                    };
                }
            }
        }
    }

    /// Content inside a paragraph goes with its text to another one.
    pub(crate) fn hand_inside(&mut self, from: ObjectId, to: ObjectId) {
        let here = |item: &UnreadContent| item.place == UnreadPlace::Inside(from);
        if !self.unread().iter().any(here) {
            return;
        }
        for item in Arc::make_mut(self.unread.get_or_insert_default()) {
            if here(item) {
                item.place = UnreadPlace::Inside(to);
            }
        }
    }

    pub(crate) fn append_unread(&mut self, chunk: &Self) {
        if chunk.unread().is_empty() {
            return;
        }
        let last = self.block_before(self.order.len());
        let items = Arc::make_mut(self.unread.get_or_insert_default());
        items.extend(chunk.unread().iter().cloned().map(|mut item| {
            if item.place == UnreadPlace::After(None) {
                item.place = UnreadPlace::After(last);
            }
            item
        }));
    }
}

impl Transaction<'_> {
    pub fn record_unread(&mut self, item: UnreadContent) -> Result<(), ModelError> {
        self.0.record_unread(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Document;

    fn block(place: UnreadPlace) -> UnreadContent {
        UnreadContent {
            kind: UnreadKind::Table,
            place,
            part: "body.xml".into(),
            bytes: 3..9,
            size: [0, 100],
            flows: true,
        }
    }

    #[test]
    fn blocks_keep_their_place_when_the_text_around_them_is_edited() -> Result<(), ModelError> {
        let mut model = Model::default();
        let ids: Vec<_> = ["A", "B", "C"]
            .map(|text| model.insert(Object::Paragraph(text.into())))
            .into_iter()
            .collect::<Result<_, _>>()?;
        model.record_unread(block(UnreadPlace::After(Some(ids[1]))))?;
        model.record_unread(block(UnreadPlace::Inside(ids[1])))?;
        let document = Document::new(model)?;
        let base = document.snapshot()?;
        let places = |model: &Model| model.unread().iter().map(|u| u.place).collect::<Vec<_>>();
        let moved = document.edit(base.version(), |tx| tx.move_to(ids[1], 2))?;
        assert_eq!(
            places(moved.model()),
            [
                UnreadPlace::After(Some(ids[0])),
                UnreadPlace::Inside(ids[1])
            ]
        );
        let removed = document.edit(moved.version(), |tx| {
            tx.remove(ids[1])?;
            tx.remove(ids[0]).map(drop)
        })?;
        assert_eq!(places(removed.model()), [UnreadPlace::After(None)]);
        assert_eq!(places(base.model()).len(), 2);
        Ok(())
    }

    #[test]
    fn places_and_sizes_that_cannot_be_true_are_refused() -> Result<(), ModelError> {
        let mut model = Model::default();
        let id = model.insert(Object::Paragraph("A".into()))?;
        let mut other = Model::default();
        for item in [
            UnreadContent {
                bytes: 3..3,
                ..block(UnreadPlace::After(None))
            },
            UnreadContent {
                size: [-1, 0],
                ..block(UnreadPlace::After(None))
            },
        ] {
            assert_eq!(model.record_unread(item), Err(ModelError::InvalidLocation));
        }
        assert!(other.record_unread(block(UnreadPlace::Inside(id))).is_err());
        assert!(model.unread().is_empty() && other.unread().is_empty());
        Ok(())
    }
}
