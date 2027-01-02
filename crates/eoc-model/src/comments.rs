mod sheets;

use std::ops::Range;
use std::sync::Arc;

use perennial::{OrdMap, OrdSet};

use crate::{
    Affinity, CellAddress, EditTarget, Model, ModelError, NEXT_ID, Object, ObjectId, SlideId,
    Snapshot, TextAnchor, Transaction, allocate, document::text::boundaries,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommentId(u64);

crate::numbered!(CommentId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommentTarget {
    /// A nonempty range of complete graphemes in one body paragraph, in UTF-8 bytes.
    Text {
        paragraph: ObjectId,
        bytes: Range<usize>,
    },
    /// A note or threaded comment on an unmerged cell or the top-left cell of a merge.
    Cell(CellAddress),
    /// Position relative to the top-left corner of the identified slide.
    Slide {
        slide: SlideId,
        x_emu: i64,
        y_emu: i64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Comment {
    pub target: CommentTarget,
    pub author: String,
    pub created_unix_ms: i64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommentReply {
    pub author: String,
    pub created_unix_ms: i64,
    pub text: String,
    /// Earlier reply in the same thread, or None for a reply to the original comment.
    pub parent: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct CommentThread {
    pub resolved: bool,
    pub replies: Vec<CommentReply>,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Comments {
    pub(super) sources: OrdMap<CommentId, CommentId>,
    pub(super) threads: OrdMap<CommentId, Arc<CommentThread>>,
    pub(super) notes: OrdMap<CommentId, bool>,
    pub(super) by_id: OrdMap<CommentId, Arc<Comment>>,
    paragraphs: OrdSet<(ObjectId, CommentId)>,
    cells: OrdMap<CellAddress, CommentId>,
}

fn valid_range(text: &str, bytes: &Range<usize>) -> bool {
    let mut stops = boundaries(text);
    !bytes.is_empty() && stops.any(|i| i == bytes.start) && stops.any(|i| i == bytes.end)
}

pub(super) fn valid_text(value: &str) -> bool {
    !value.trim().is_empty() && xml_text(value)
}

pub(super) fn xml_text(value: &str) -> bool {
    value.chars().all(|c| {
        matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
    })
}

impl CommentTarget {
    pub(crate) fn validate(&self, model: &Model) -> Result<(), ModelError> {
        match *self {
            Self::Text {
                paragraph,
                ref bytes,
            } => {
                if model.slide_of(paragraph)?.is_some()
                    || !matches!(model.object(paragraph)?, Object::Paragraph(s) if valid_range(s, bytes))
                {
                    return Err(ModelError::InvalidLocation);
                }
            }
            Self::Cell(cell) => {
                if model.slide_of(cell.table)?.is_some() {
                    return Err(ModelError::InvalidCell(cell));
                }
                EditTarget::Cell(cell).check(model)?;
            }
            Self::Slide {
                slide,
                x_emu,
                y_emu,
            } => {
                model.slide_settings(slide)?;
                let position = 0..=27_273_042_316_900;
                if !position.contains(&x_emu) || !position.contains(&y_emu) {
                    return Err(ModelError::InvalidLocation);
                }
            }
        }
        Ok(())
    }

    pub(super) fn check_permission(&self, model: &Model) -> Result<(), ModelError> {
        match *self {
            Self::Text { paragraph, .. } => model.check_edit_target(EditTarget::Object(paragraph)),
            Self::Cell(cell) => model.check_edit_target(EditTarget::Cell(cell)),
            Self::Slide { .. } => model.check_slide_review_input(),
        }
    }
}

impl Snapshot {
    /// Resolve a selection against the snapshot used to start the edit.
    pub fn comment_target(
        &self,
        start: &TextAnchor,
        end: &TextAnchor,
    ) -> Result<CommentTarget, ModelError> {
        let EditTarget::Object(paragraph) = start.target() else {
            return Err(ModelError::InvalidLocation);
        };
        if start.target() != end.target() {
            return Err(ModelError::InvalidLocation);
        }
        let target = CommentTarget::Text {
            paragraph,
            bytes: self.resolve_utf8(start)?..self.resolve_utf8(end)?,
        };
        target.validate(self.model())?;
        Ok(target)
    }
}

impl Model {
    pub fn comments(&self) -> impl Iterator<Item = (CommentId, &Comment)> {
        self.comments
            .by_id
            .iter()
            .map(|(&id, value)| (id, value.as_ref()))
    }

    pub fn comment(&self, id: CommentId) -> Result<&Comment, ModelError> {
        self.comments
            .by_id
            .get(&id)
            .map(Arc::as_ref)
            .ok_or(ModelError::MissingComment(id))
    }

    pub(super) fn rebase_comments(
        &mut self,
        id: ObjectId,
        object: &Object,
        transform: impl Fn(usize, Affinity) -> usize,
    ) -> Result<(), ModelError> {
        let Object::Paragraph(next) = object else {
            return Ok(());
        };
        if self.comments.paragraphs.is_empty() {
            return Ok(());
        }
        let Object::Paragraph(previous) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let mut updated = self.comments.by_id.clone();
        for key in self.comments.paragraph_comments(id) {
            let CommentTarget::Text { bytes, .. } = &self.comment(key)?.target else {
                return Err(ModelError::InternalError);
            };
            // Insertions exactly at either boundary stay outside the selected text.
            let moved =
                transform(bytes.start, Affinity::After)..transform(bytes.end, Affinity::Before);
            if !valid_range(next, &moved) || next.get(moved.clone()) != previous.get(bytes.clone())
            {
                return Err(ModelError::CommentInUse(key));
            }
            if moved != *bytes {
                let value = updated
                    .get_mut(&key)
                    .ok_or(ModelError::MissingComment(key))?;
                Arc::make_mut(value).target = CommentTarget::Text {
                    paragraph: id,
                    bytes: moved,
                };
            }
        }
        self.comments.by_id = updated;
        Ok(())
    }

    /// Moves comments of a paragraph to the place that `to` gives for their text. `None` leaves one alone.
    /// The same text has to be there already.
    pub(super) fn move_comments(
        &mut self,
        from: ObjectId,
        to: impl Fn(&Range<usize>) -> Option<(ObjectId, Range<usize>)>,
    ) -> Result<(), ModelError> {
        let keys: Vec<_> = self.comments.paragraph_comments(from).collect();
        for key in keys {
            let CommentTarget::Text { bytes, .. } = &self.comment(key)?.target else {
                return Err(ModelError::InternalError);
            };
            let Some((paragraph, bytes)) = to(bytes) else {
                continue;
            };
            if !matches!(self.object(paragraph)?, Object::Paragraph(text) if valid_range(text, &bytes))
            {
                return Err(ModelError::CommentInUse(key));
            }
            let value =
                (self.comments.by_id.get_mut(&key)).ok_or(ModelError::MissingComment(key))?;
            Arc::make_mut(value).target = CommentTarget::Text { paragraph, bytes };
            self.comments.paragraphs.remove(&(from, key));
            self.comments.paragraphs.insert((paragraph, key));
        }
        Ok(())
    }
}

fn validate(author: &str, created: i64, text: &str, cell: bool) -> Result<(), ModelError> {
    if !xml_text(author)
        || !xml_text(text)
        || !cell && (author.trim().is_empty() || text.trim().is_empty())
        || !(-62_135_596_800_000..=253_402_300_799_999).contains(&created)
    {
        return Err(ModelError::InvalidComment);
    }
    Ok(())
}

impl CommentReply {
    fn validate(&self, index: usize, cell: bool) -> Result<(), ModelError> {
        validate(&self.author, self.created_unix_ms, &self.text, cell)?;
        if self.parent.is_some_and(|parent| parent >= index) {
            return Err(ModelError::InvalidComment);
        }
        Ok(())
    }
}

impl Model {
    pub fn comment_source(&self, id: CommentId) -> Result<Option<CommentId>, ModelError> {
        self.comment(id)?;
        Ok(self.comments.sources.get(&id).copied())
    }

    pub fn comment_thread(&self, id: CommentId) -> Result<&CommentThread, ModelError> {
        static EMPTY: CommentThread = CommentThread {
            resolved: false,
            replies: Vec::new(),
        };
        self.comment(id)?;
        Ok(self.comments.threads.get(&id).map_or(&EMPTY, Arc::as_ref))
    }

    pub fn cell_comment(&self, address: CellAddress) -> Option<CommentId> {
        self.comments.cells.get(&address).copied()
    }

    /// Only traditional notes have an independently visible box.
    pub fn cell_note_visible(&self, id: CommentId) -> Result<Option<bool>, ModelError> {
        self.comment(id)?;
        Ok(self.comments.notes.get(&id).copied())
    }

    pub fn record_cell_note(
        &mut self,
        comment: Comment,
        visible: bool,
    ) -> Result<CommentId, ModelError> {
        if !matches!(comment.target, CommentTarget::Cell(_)) {
            return Err(ModelError::InvalidLocation);
        }
        self.record(comment, CommentThread::default(), Some(visible))
    }

    pub fn record_cell_thread(
        &mut self,
        comment: Comment,
        thread: CommentThread,
    ) -> Result<CommentId, ModelError> {
        if !matches!(comment.target, CommentTarget::Cell(_)) {
            return Err(ModelError::InvalidLocation);
        }
        self.record(comment, thread, None)
    }

    pub fn record_comment(
        &mut self,
        comment: Comment,
        thread: CommentThread,
    ) -> Result<CommentId, ModelError> {
        if matches!(comment.target, CommentTarget::Cell(_)) {
            if thread != CommentThread::default() {
                return Err(ModelError::InvalidLocation);
            }
            if comment.text.trim().is_empty()
                || !comment.author.is_empty() && comment.author.trim().is_empty()
            {
                return Err(ModelError::InvalidComment);
            }
            return self.record_cell_note(comment, false);
        }
        self.record(comment, thread, None)
    }

    fn record(
        &mut self,
        comment: Comment,
        thread: CommentThread,
        visible: Option<bool>,
    ) -> Result<CommentId, ModelError> {
        let cell = matches!(comment.target, CommentTarget::Cell(_));
        validate(
            &comment.author,
            comment.created_unix_ms,
            &comment.text,
            cell,
        )?;
        comment.target.validate(self)?;
        for (index, reply) in thread.replies.iter().enumerate() {
            reply.validate(index, cell)?;
        }
        let comments = &mut self.comments;
        if let CommentTarget::Cell(cell) = comment.target
            && comments.cells.contains_key(&cell)
        {
            return Err(ModelError::DuplicateCell(cell));
        }
        let id = CommentId(allocate(&NEXT_ID)?);
        match comment.target {
            CommentTarget::Text { paragraph, .. } => {
                comments.paragraphs.insert((paragraph, id));
            }
            CommentTarget::Cell(cell) => {
                comments.cells.insert(cell, id);
            }
            CommentTarget::Slide { .. } => {}
        }
        if let Some(visible) = visible {
            comments.notes.insert(id, visible);
        } else if cell || thread != CommentThread::default() {
            comments.threads.insert(id, Arc::new(thread));
        }
        comments.by_id.insert(id, Arc::new(comment));
        Ok(id)
    }
}
impl Transaction<'_> {
    pub fn insert_comment(&mut self, comment: Comment) -> Result<CommentId, ModelError> {
        comment.target.check_permission(self.model())?;
        self.0.record_comment(comment, CommentThread::default())
    }

    fn check_thread(&self, id: CommentId) -> Result<(), ModelError> {
        let target = &self.model().comment(id)?.target;
        if matches!(target, CommentTarget::Cell(_))
            && self.model().comments.threads.contains_key(&id)
        {
            return Err(ModelError::ReadOnly);
        }
        if !matches!(
            target,
            CommentTarget::Text { .. } | CommentTarget::Slide { .. }
        ) {
            return Err(ModelError::InvalidLocation);
        }
        target.check_permission(self.model())
    }

    pub fn reply_to_comment(
        &mut self,
        id: CommentId,
        reply: CommentReply,
    ) -> Result<usize, ModelError> {
        self.check_thread(id)?;
        let current = self.model().comment_thread(id)?;
        let index = current.replies.len();
        reply.validate(index, false)?;
        let mut next = current.clone();
        next.replies
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        next.replies.push(reply);
        self.0.comments.threads.insert(id, Arc::new(next));
        Ok(index)
    }

    pub fn set_comment_resolved(
        &mut self,
        id: CommentId,
        resolved: bool,
    ) -> Result<(), ModelError> {
        self.check_thread(id)?;
        let current = self.model().comment_thread(id)?;
        if current.resolved == resolved {
            return Ok(());
        }
        if !resolved && current.replies.is_empty() {
            self.0.comments.threads.remove(&id);
        } else {
            let mut next = current.clone();
            next.resolved = resolved;
            self.0.comments.threads.insert(id, Arc::new(next));
        }
        Ok(())
    }

    fn check_note(&self, id: CommentId) -> Result<bool, ModelError> {
        let target = &self.model().comment(id)?.target;
        if !matches!(target, CommentTarget::Cell(_)) {
            return Err(ModelError::InvalidLocation);
        }
        let visible = self
            .model()
            .cell_note_visible(id)?
            .ok_or(ModelError::ReadOnly)?;
        target.check_permission(self.model())?;
        Ok(visible)
    }

    pub fn set_note_visible(&mut self, id: CommentId, visible: bool) -> Result<(), ModelError> {
        if self.check_note(id)? != visible {
            self.0.comments.notes.insert(id, visible);
        }
        Ok(())
    }

    pub fn edit_note(&mut self, id: CommentId, text: String) -> Result<(), ModelError> {
        self.check_note(id)?;
        self.replace_comment_text(id, text)
    }

    pub fn edit_comment(&mut self, id: CommentId, text: String) -> Result<(), ModelError> {
        let target = &self.model().comment(id)?.target;
        if !matches!(target, CommentTarget::Slide { .. }) {
            return Err(ModelError::InvalidLocation);
        }
        target.check_permission(self.model())?;
        self.replace_comment_text(id, text)
    }

    fn replace_comment_text(&mut self, id: CommentId, text: String) -> Result<(), ModelError> {
        if !valid_text(&text) {
            return Err(ModelError::InvalidComment);
        }
        if self.model().comment(id)?.text != text {
            let value = self
                .0
                .comments
                .by_id
                .get_mut(&id)
                .ok_or(ModelError::MissingComment(id))?;
            Arc::make_mut(value).text = text;
        }
        Ok(())
    }

    pub fn remove_comment(&mut self, id: CommentId) -> Result<Comment, ModelError> {
        if matches!(self.model().comment(id)?.target, CommentTarget::Cell(_))
            && self.model().cell_note_visible(id)?.is_none()
        {
            return Err(ModelError::ReadOnly);
        }
        self.model()
            .comment(id)?
            .target
            .check_permission(self.model())?;
        let comments = &mut self.0.comments;
        let value = comments
            .by_id
            .remove(&id)
            .ok_or(ModelError::MissingComment(id))?;
        comments.sources.remove(&id);
        comments.threads.remove(&id);
        comments.notes.remove(&id);
        match value.target {
            CommentTarget::Text { paragraph, .. } => {
                comments.paragraphs.remove(&(paragraph, id));
            }
            CommentTarget::Cell(cell) => {
                comments.cells.remove(&cell);
            }
            CommentTarget::Slide { .. } => {}
        }
        Ok(Arc::unwrap_or_clone(value))
    }
}

impl Comments {
    fn paragraph_comments(&self, id: ObjectId) -> impl Iterator<Item = CommentId> + '_ {
        self.paragraphs
            .range((id, CommentId(0))..=(id, CommentId(u64::MAX)))
            .map(|&(_, key)| key)
    }

    pub(super) fn check_object(
        &self,
        id: ObjectId,
        replacement: Option<(&Object, &Object)>,
    ) -> Result<(), ModelError> {
        // A whole-object replacement cannot distinguish repeated text with different anchors.
        if let Some(key) = self.paragraph_comments(id).next() {
            return Err(ModelError::CommentInUse(key));
        }
        for (cell, key) in self.sheet_entries(id) {
            if !matches!(replacement, Some((Object::Table(old), Object::Table(new)))
                if old.rows() == new.rows() && old.columns() == new.columns()
                    && new.is_anchor(cell.row, cell.column))
            {
                return Err(ModelError::CommentInUse(key));
            }
        }
        Ok(())
    }

    pub(super) fn check_slide_removal(
        &self,
        removed: impl Fn(SlideId) -> bool,
    ) -> Result<(), ModelError> {
        if let Some((&key, _)) = self.by_id.iter().find(|(_, comment)| {
            matches!(comment.target, CommentTarget::Slide { slide, .. } if removed(slide))
        }) {
            return Err(ModelError::CommentInUse(key));
        }
        Ok(())
    }

    pub(super) fn append(&mut self, other: &Self) -> Result<(), ModelError> {
        if other.by_id.is_empty() {
            return Ok(());
        }
        let count = self.by_id.len();
        self.by_id = self.by_id.clone().union(other.by_id.clone());
        if self.by_id.len() - count != other.by_id.len() {
            return Err(ModelError::WrongDocument);
        }
        self.sources = self.sources.clone().union(other.sources.clone());
        self.threads = self.threads.clone().union(other.threads.clone());
        self.notes = self.notes.clone().union(other.notes.clone());
        self.paragraphs = self.paragraphs.clone().union(other.paragraphs.clone());
        self.cells = self.cells.clone().union(other.cells.clone());
        Ok(())
    }
}
