use std::ops::Range;
use std::sync::Arc;

use perennial::{OrdMap, OrdSet};

use crate::{
    Affinity, CellAddress, EditTarget, Model, ModelError, NEXT_ID, Object, ObjectId, SlideId,
    Snapshot, TextAnchor, Transaction, allocate, document::text::boundaries,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommentId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommentTarget {
    /// A nonempty range of complete graphemes in one body paragraph, in UTF-8 bytes.
    Text {
        paragraph: ObjectId,
        bytes: Range<usize>,
    },
    /// A traditional note on an unmerged cell or the top-left cell of a merge.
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
    pub(super) threads: OrdMap<CommentId, Arc<CommentThread>>,
    pub(super) by_id: OrdMap<CommentId, Arc<Comment>>,
    paragraphs: OrdSet<(ObjectId, CommentId)>,
    cells: OrdMap<CellAddress, CommentId>,
}

fn valid_range(text: &str, bytes: &Range<usize>) -> bool {
    let mut stops = boundaries(text);
    !bytes.is_empty() && stops.any(|i| i == bytes.start) && stops.any(|i| i == bytes.end)
}

pub(super) fn valid_text(value: &str) -> bool {
    !value.trim().is_empty()
        && value.chars().all(|c| {
            matches!(c, '\t' | '\n' | '\r' | ' '..='\u{d7ff}' | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
        })
}

impl CommentTarget {
    fn validate(&self, model: &Model) -> Result<(), ModelError> {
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
            Self::Slide { .. } => model.check_document_input(),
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
}

fn validate(author: &str, created: i64, text: &str) -> Result<(), ModelError> {
    if !valid_text(author)
        || !valid_text(text)
        || !(-62_135_596_800_000..=253_402_300_799_999).contains(&created)
    {
        return Err(ModelError::InvalidComment);
    }
    Ok(())
}

impl CommentReply {
    fn validate(&self, index: usize) -> Result<(), ModelError> {
        validate(&self.author, self.created_unix_ms, &self.text)?;
        if self.parent.is_some_and(|parent| parent >= index) {
            return Err(ModelError::InvalidComment);
        }
        Ok(())
    }
}

impl Model {
    pub fn comment_thread(&self, id: CommentId) -> Result<&CommentThread, ModelError> {
        static EMPTY: CommentThread = CommentThread {
            resolved: false,
            replies: Vec::new(),
        };
        self.comment(id)?;
        Ok(self.comments.threads.get(&id).map_or(&EMPTY, Arc::as_ref))
    }

    pub fn record_comment(
        &mut self,
        comment: Comment,
        thread: CommentThread,
    ) -> Result<CommentId, ModelError> {
        validate(&comment.author, comment.created_unix_ms, &comment.text)?;
        comment.target.validate(self)?;
        if thread != CommentThread::default()
            && !matches!(comment.target, CommentTarget::Text { .. })
        {
            return Err(ModelError::InvalidLocation);
        }
        for (index, reply) in thread.replies.iter().enumerate() {
            reply.validate(index)?;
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
        if thread != CommentThread::default() {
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
        if !matches!(target, CommentTarget::Text { .. }) {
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
        reply.validate(index)?;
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

    pub fn remove_comment(&mut self, id: CommentId) -> Result<Comment, ModelError> {
        self.model()
            .comment(id)?
            .target
            .check_permission(self.model())?;
        let comments = &mut self.0.comments;
        let value = comments
            .by_id
            .remove(&id)
            .ok_or(ModelError::MissingComment(id))?;
        comments.threads.remove(&id);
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
        let edge = |n| CellAddress {
            table: id,
            row: n,
            column: n,
        };
        for (cell, &key) in self.cells.range(edge(0)..=edge(u32::MAX)) {
            if !matches!(replacement, Some((Object::Table(old), Object::Table(new)))
                if old.rows() == new.rows() && old.columns() == new.columns()
                    && new.is_anchor(cell.row, cell.column))
            {
                return Err(ModelError::CommentInUse(key));
            }
        }
        Ok(())
    }

    pub(super) fn check_slide_removal(&self, id: SlideId) -> Result<(), ModelError> {
        if let Some((&key, _)) = self.by_id.iter().find(|(_, comment)| {
            matches!(comment.target, CommentTarget::Slide { slide, .. } if slide == id)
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
        self.threads = self.threads.clone().union(other.threads.clone());
        self.paragraphs = self.paragraphs.clone().union(other.paragraphs.clone());
        self.cells = self.cells.clone().union(other.cells.clone());
        Ok(())
    }
}
