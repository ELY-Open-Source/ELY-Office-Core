mod boxes;
mod sheets;

pub use boxes::NoteBox;

use std::ops::Range;
use std::sync::Arc;

use perennial::{OrdMap, OrdSet};

use crate::{
    CellAddress, EditTarget, Model, ModelError, NEXT_ID, NewContent, Object, ObjectId, SlideId,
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

/// Where the edges of a comment stand among removed text, which has no place in the final text. A
/// comment without one starts behind and ends before the removed text at its edges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommentSpot {
    /// Bytes of removed text that stand before the start, and before the end, at the same place.
    pub hidden: [usize; 2],
    /// The reference of the comment lies in the removal of its last letter and goes with that.
    pub held: bool,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Comments {
    pub(super) sources: OrdMap<CommentId, CommentId>,
    pub(super) threads: OrdMap<CommentId, Arc<CommentThread>>,
    pub(super) notes: OrdMap<CommentId, boxes::CellNote>,
    pub(super) by_id: OrdMap<CommentId, Arc<Comment>>,
    paragraphs: OrdSet<(ObjectId, CommentId)>,
    pub(super) spots: OrdMap<CommentId, CommentSpot>,
    cells: OrdMap<CellAddress, CommentId>,
    /// The file format stores threads on cells. Without this they only move with their cells.
    pub(super) cell_threads: bool,
}

fn valid_range(text: &str, bytes: &Range<usize>) -> bool {
    !bytes.is_empty() && valid_edges(text, bytes)
}

fn valid_edges(text: &str, bytes: &Range<usize>) -> bool {
    bytes.start <= bytes.end
        && [bytes.start, bytes.end]
            .into_iter()
            .all(|byte| boundaries(text).any(|stop| stop == byte))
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

    /// The place of a comment among removed text, if that is not plain from its range.
    pub fn comment_spot(&self, id: CommentId) -> Option<CommentSpot> {
        self.comments.spots.get(&id).copied()
    }

    pub fn comment(&self, id: CommentId) -> Result<&Comment, ModelError> {
        self.comments
            .by_id
            .get(&id)
            .map(Arc::as_ref)
            .ok_or(ModelError::MissingComment(id))
    }

    /// Word leaves a comment on what an edit leaves of its letters, and without any it goes. New text at
    /// its edges stays outside. The edits are in order and refer to the text before.
    pub(super) fn rebase_comments(
        &mut self,
        id: ObjectId,
        next: &str,
        edits: &[(Range<usize>, &str)],
    ) -> Result<(), ModelError> {
        if self.comments.paragraphs.is_empty() {
            return Ok(());
        }
        let Object::Paragraph(previous) = self.object(id)? else {
            return Err(ModelError::InvalidLocation);
        };
        let new = |(range, text): &&(Range<usize>, &str)| previous.get(range.clone()) != Some(text);
        let edits: Vec<_> = edits.iter().filter(new).collect();
        let mut updated = self.comments.by_id.clone();
        let mut gone = Vec::new();
        for key in self.comments.paragraph_comments(id) {
            let CommentTarget::Text { bytes, .. } = &self.comment(key)?.target else {
                return Err(ModelError::InternalError);
            };
            // Removed text has no letters that could tell where an edit beside it belongs.
            let beside = |range: &Range<usize>| {
                range.start <= bytes.end
                    && range.end >= bytes.start
                    && !(bytes.start < range.start && range.end < bytes.end)
            };
            if self.comments.spots.contains_key(&key)
                && edits.iter().any(|(range, _)| beside(range))
            {
                return Err(ModelError::CommentInUse(key));
            }
            let (mut first, mut end) = (bytes.start, bytes.end);
            let (mut before, mut within) = ([0, 0], [0, 0]);
            for (range, text) in &edits {
                let grow = |sum: &mut [usize; 2]| {
                    sum[0] += text.len();
                    sum[1] += range.len();
                };
                if range.start <= first {
                    first = first.max(range.end);
                    grow(&mut before);
                }
                if range.end < end {
                    grow(&mut within);
                } else if range.start < end {
                    end = range.start;
                }
            }
            if first >= end && !self.comments.spots.contains_key(&key) {
                gone.push(key);
                continue;
            }
            let moved = first + before[0] - before[1]..end + within[0] - within[1];
            if !valid_edges(next, &moved) {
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
        for key in gone {
            self.comments.forget(key);
        }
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
            if self.comments.spots.contains_key(&key) {
                return Err(ModelError::CommentInUse(key));
            }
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

/// Word keeps a remark without words or without an author, but nobody means one of blanks only.
fn blank(value: &str) -> bool {
    !value.is_empty() && value.trim().is_empty()
}

fn validate(author: &str, created: i64, text: &str, cell: bool) -> Result<(), ModelError> {
    if !xml_text(author)
        || !xml_text(text)
        || !cell && (blank(author) || blank(text))
        || !(-62_135_596_800_000..=253_402_300_799_999).contains(&created)
    {
        return Err(ModelError::InvalidComment);
    }
    Ok(())
}

/// Files may hold a remark without words or author. Nobody writes one.
fn check_written(author: &str, text: &str) -> Result<(), ModelError> {
    if author.trim().is_empty() || text.trim().is_empty() {
        return Err(ModelError::InvalidComment);
    }
    Ok(())
}

/// What Excel can hold in one message of a thread.
fn check_cell_message(author: &str, text: &str) -> Result<(), ModelError> {
    if author.trim().is_empty() || !valid_text(text) || text.encode_utf16().nth(32_767).is_some() {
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

    /// For formats that store threaded comments on cells.
    pub fn allow_cell_threads(&mut self) {
        self.comments.cell_threads = true;
    }

    /// Whether threaded comments on cells can be added, answered, settled, copied and removed.
    pub fn allows_cell_threads(&self) -> bool {
        self.comments.cell_threads
    }

    pub fn cell_comment(&self, address: CellAddress) -> Option<CommentId> {
        self.comments.cells.get(&address).copied()
    }

    /// Only traditional notes have an independently visible box.
    pub fn cell_note_visible(&self, id: CommentId) -> Result<Option<bool>, ModelError> {
        self.comment(id)?;
        Ok(self.comments.notes.get(&id).map(|note| note.visible))
    }

    /// Where the box of a note stands. None leaves the place to the application.
    pub fn cell_note_box(&self, id: CommentId) -> Result<Option<NoteBox>, ModelError> {
        self.comment(id)?;
        Ok(self.comments.notes.get(&id).and_then(|note| note.place))
    }

    pub fn record_cell_note_box(
        &mut self,
        id: CommentId,
        place: Option<NoteBox>,
    ) -> Result<(), ModelError> {
        let note = self.comments.notes.get_mut(&id);
        note.ok_or(ModelError::MissingComment(id))?.place = place;
        Ok(())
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

    /// Records a comment whose edges stand among removed text. It can cover that alone.
    pub fn record_comment_at(
        &mut self,
        comment: Comment,
        thread: CommentThread,
        spot: CommentSpot,
    ) -> Result<CommentId, ModelError> {
        let CommentTarget::Text { paragraph, bytes } = &comment.target else {
            return Err(ModelError::InvalidLocation);
        };
        let text =
            matches!(self.object(*paragraph)?, Object::Paragraph(s) if valid_edges(s, bytes));
        if !text || self.slide_of(*paragraph)?.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        self.check_spot(*paragraph, bytes, spot)?;
        let id = self.insert_record(comment, thread, None)?;
        self.comments.spots.insert(id, spot);
        Ok(id)
    }

    fn record(
        &mut self,
        comment: Comment,
        thread: CommentThread,
        visible: Option<bool>,
    ) -> Result<CommentId, ModelError> {
        comment.target.validate(self)?;
        self.insert_record(comment, thread, visible)
    }

    fn insert_record(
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
            comments.notes.insert(
                id,
                boxes::CellNote {
                    visible,
                    place: None,
                },
            );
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
        self.model().admits(NewContent::Comment(&comment.target))?;
        if !matches!(comment.target, CommentTarget::Cell(_)) {
            check_written(&comment.author, &comment.text)?;
        }
        self.0.record_comment(comment, CommentThread::default())
    }

    /// Takes a remark of another document along as it is, with its answers.
    pub fn copy_comment(
        &mut self,
        comment: Comment,
        thread: CommentThread,
    ) -> Result<CommentId, ModelError> {
        comment.target.check_permission(self.model())?;
        self.0.record_comment(comment, thread)
    }

    /// Start a threaded comment on a cell. `insert_comment` adds a traditional note.
    /// Its times keep hundredths of a second.
    pub fn insert_cell_thread(&mut self, mut comment: Comment) -> Result<CommentId, ModelError> {
        if !matches!(comment.target, CommentTarget::Cell(_)) || !self.model().allows_cell_threads()
        {
            return Err(ModelError::InvalidLocation);
        }
        comment.target.check_permission(self.model())?;
        check_cell_message(&comment.author, &comment.text)?;
        comment.created_unix_ms -= comment.created_unix_ms.rem_euclid(10);
        self.0.record_cell_thread(comment, CommentThread::default())
    }

    /// Returns whether the thread is on a cell.
    fn check_thread(&self, id: CommentId) -> Result<bool, ModelError> {
        let model = self.model();
        let target = &model.comment(id)?.target;
        let cell = matches!(target, CommentTarget::Cell(_));
        if cell {
            if !model.comments.threads.contains_key(&id) {
                return Err(ModelError::InvalidLocation);
            }
            if !model.allows_cell_threads() {
                return Err(ModelError::ReadOnly);
            }
        }
        target.check_permission(model)?;
        Ok(cell)
    }

    pub fn reply_to_comment(
        &mut self,
        id: CommentId,
        mut reply: CommentReply,
    ) -> Result<usize, ModelError> {
        self.model().admits(NewContent::Reply)?;
        let cell = self.check_thread(id)?;
        let current = self.model().comment_thread(id)?;
        let index = current.replies.len();
        reply.validate(index, false)?;
        check_written(&reply.author, &reply.text)?;
        if cell {
            // Excel answers the first message only.
            if reply.parent.is_some() {
                return Err(ModelError::InvalidComment);
            }
            check_cell_message(&reply.author, &reply.text)?;
            reply.created_unix_ms -= reply.created_unix_ms.rem_euclid(10);
        }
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
        let cell = self.check_thread(id)?;
        let current = self.model().comment_thread(id)?;
        if current.resolved == resolved {
            return Ok(());
        }
        if resolved {
            self.model().admits(NewContent::Resolved)?;
        }
        if !cell && !resolved && current.replies.is_empty() {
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
            let note = self.0.comments.notes.get_mut(&id);
            note.ok_or(ModelError::MissingComment(id))?.visible = visible;
        }
        Ok(())
    }

    pub fn edit_note(&mut self, id: CommentId, text: String) -> Result<(), ModelError> {
        self.check_note(id)?;
        self.replace_comment_text(id, text)
    }

    pub fn edit_comment(&mut self, id: CommentId, text: String) -> Result<(), ModelError> {
        let value = self.model().comment(id)?;
        match value.target {
            CommentTarget::Slide { .. } => value.target.check_permission(self.model())?,
            CommentTarget::Cell(_) => {
                check_cell_message(&value.author, &text)?;
                self.check_thread(id)?;
            }
            CommentTarget::Text { .. } => return Err(ModelError::InvalidLocation),
        }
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
            && !self.model().allows_cell_threads()
        {
            return Err(ModelError::ReadOnly);
        }
        self.model()
            .comment(id)?
            .target
            .check_permission(self.model())?;
        let value = self.0.comments.forget(id);
        value
            .map(Arc::unwrap_or_clone)
            .ok_or(ModelError::MissingComment(id))
    }
}

impl Comments {
    /// Takes a comment away with all that belongs to it.
    pub(super) fn forget(&mut self, id: CommentId) -> Option<Arc<Comment>> {
        let value = self.by_id.remove(&id)?;
        self.sources.remove(&id);
        self.threads.remove(&id);
        self.notes.remove(&id);
        self.spots.remove(&id);
        match value.target {
            CommentTarget::Text { paragraph, .. } => {
                self.paragraphs.remove(&(paragraph, id));
            }
            CommentTarget::Cell(cell) => {
                self.cells.remove(&cell);
            }
            CommentTarget::Slide { .. } => {}
        }
        Some(value)
    }

    /// Lets go of a paragraph whose text is written anew. `attach` has to follow.
    pub(super) fn detach(&mut self, paragraph: ObjectId, id: CommentId) {
        self.paragraphs.remove(&(paragraph, id));
    }

    pub(super) fn attach(
        &mut self,
        id: CommentId,
        paragraph: ObjectId,
        bytes: Range<usize>,
        spot: Option<CommentSpot>,
    ) -> Result<(), ModelError> {
        let target = CommentTarget::Text { paragraph, bytes };
        let value = self.by_id.get_mut(&id);
        let value = value.ok_or(ModelError::MissingComment(id))?;
        if value.target != target {
            Arc::make_mut(value).target = target;
        }
        self.paragraphs.insert((paragraph, id));
        match spot {
            Some(spot) => self.spots.insert(id, spot),
            None => self.spots.remove(&id),
        };
        Ok(())
    }

    pub(super) fn paragraph_comments(&self, id: ObjectId) -> impl Iterator<Item = CommentId> + '_ {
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
        self.spots = self.spots.clone().union(other.spots.clone());
        self.cells = self.cells.clone().union(other.cells.clone());
        self.cell_threads |= other.cell_threads;
        Ok(())
    }
}
