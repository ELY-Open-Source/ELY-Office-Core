//! Comments keep to their letters while changes of the text are recorded and decided, removed letters
//! included. Word 16.0.20625 gave the rules.

use std::ops::Range;

use super::sequence::Sequence;
use super::{Revision, RevisionKind, install};
use crate::{CommentId, CommentSpot, CommentTarget, Model, ModelError, Object, ObjectId};

/// A comment with the letters it stands on, counted in the text with everything that was removed.
pub(super) struct Remark {
    key: CommentId,
    letters: Range<usize>,
    /// The last letter was removed before, and whether the reference goes with it.
    removed: bool,
    held: bool,
}

impl Remark {
    /// Leaves the letters of a paragraph that was divided behind this text.
    pub(super) fn cut(&mut self, front: &Sequence) {
        let end = front.whole_len();
        if self.letters.start < end && end < self.letters.end {
            self.letters.end = end;
            self.removed = front
                .parts
                .last()
                .is_some_and(|part| part.removed.is_some());
            self.held = false;
        }
    }
}

/// Bytes of removed text that stand at a byte of the final text, or before it.
fn hidden(model: &Model, id: ObjectId, fits: impl Fn(usize) -> bool) -> Result<usize, ModelError> {
    let revisions = model.revisions(id)?.iter();
    let here = revisions.filter(|revision| fits(revision.bytes.start));
    let removed = here.filter_map(|revision| revision.kind.removed_text());
    Ok(removed.map(str::len).sum())
}

impl Model {
    /// Whether removed text at the place of a comment leaves room for these edges.
    pub(crate) fn check_spot(
        &self,
        id: ObjectId,
        bytes: &Range<usize>,
        spot: CommentSpot,
    ) -> Result<(), ModelError> {
        let [start, end] = spot.hidden;
        let filled = bytes.start < bytes.end || start < end;
        if filled
            && start <= hidden(self, id, |at| at == bytes.start)?
            && end <= hidden(self, id, |at| at == bytes.end)?
        {
            Ok(())
        } else {
            Err(ModelError::InvalidLocation)
        }
    }

    /// Removes text that has open changes or comments, which go with it as in Word. None when there are
    /// no such ones.
    pub(crate) fn remove_reviewed(&mut self, id: ObjectId) -> Result<Option<Object>, ModelError> {
        let all: Vec<_> = self.walk_from(&[id]).collect();
        if !all.iter().any(|&id| self.is_reviewed(id)) {
            return Ok(None);
        }
        let mut next = self.fork();
        let before = next.paragraph_beside(id, false)?;
        next.release_reviewed(&all)?;
        let object = next.remove(id)?;
        if let Some(before) = before {
            next.relink_changes(before)?;
        }
        *self = next;
        Ok(Some(object))
    }

    fn is_reviewed(&self, id: ObjectId) -> bool {
        matches!(self.object(id), Ok(Object::Paragraph(_)))
            && (self.revisions(id).is_ok_and(|all| !all.is_empty())
                || self.comments.paragraph_comments(id).next().is_some())
    }

    /// Takes changes and comments off text that is about to go.
    pub(crate) fn release_reviewed(&mut self, ids: &[ObjectId]) -> Result<(), ModelError> {
        for &id in ids {
            if !self.is_reviewed(id) {
                continue;
            }
            let comments: Vec<_> = self.comments.paragraph_comments(id).collect();
            for key in comments {
                self.comments.forget(key);
            }
            let changes = self.revisions(id)?.to_vec();
            let left = |change: &Revision| matches!(change.kind, RevisionKind::MoveFrom { .. });
            if changes.iter().any(left) {
                return Err(ModelError::InvalidLocation);
            }
            install(self, id, Vec::new())?;
            self.leave_moved(&changes, id)?;
        }
        Ok(())
    }

    /// Takes the comments off a paragraph before its text and changes are written anew. `offset` is
    /// the length of the text that comes in front of them.
    pub(super) fn lift_comments(
        &mut self,
        id: ObjectId,
        offset: usize,
    ) -> Result<Vec<Remark>, ModelError> {
        let keys: Vec<_> = self.comments.paragraph_comments(id).collect();
        let mut remarks = Vec::new();
        for key in keys {
            let CommentTarget::Text { bytes, .. } = &self.comment(key)?.target else {
                return Err(ModelError::InternalError);
            };
            let before = |byte: usize| hidden(self, id, |at| at < byte);
            let (spot, start) = match self.comment_spot(key) {
                Some(spot) => (spot, spot.hidden[0]),
                None => (
                    CommentSpot::default(),
                    hidden(self, id, |at| at == bytes.start)?,
                ),
            };
            let end = spot.hidden[1];
            remarks.push(Remark {
                key,
                letters: offset + bytes.start + before(bytes.start)? + start
                    ..offset + bytes.end + before(bytes.end)? + end,
                removed: end > 0,
                held: spot.held,
            });
            self.comments.detach(id, key);
        }
        Ok(remarks)
    }

    /// Puts comments on what is left of their letters. Returns those without any letter here.
    pub(super) fn settle_comments(
        &mut self,
        id: ObjectId,
        remarks: Vec<Remark>,
        sequence: &Sequence,
    ) -> Result<Vec<Remark>, ModelError> {
        let mut rest = Vec::new();
        for remark in remarks {
            let (mut first, mut last, mut end) = (None, None, None);
            let (mut at, mut gone) = (0, 0);
            for part in &sequence.parts {
                let (len, removed) = (part.text.len(), part.removed.is_some());
                if let Some(from) = part.place {
                    let start = from.max(remark.letters.start);
                    let stop = (from + len).min(remark.letters.end);
                    if start < stop {
                        let place = |byte: usize| match (removed, byte - from) {
                            (true, inner) => (at, gone + inner),
                            (false, 0) => (at, gone),
                            (false, inner) => (at + inner, 0),
                        };
                        first.get_or_insert(place(start));
                        last = Some(place(stop));
                        end = (stop == remark.letters.end).then_some(removed).or(end);
                    }
                }
                if removed {
                    gone += len;
                } else if len > 0 {
                    (at, gone) = (at + len, 0);
                }
            }
            let (Some(first), Some(last)) = (first, last) else {
                rest.push(remark);
                continue;
            };
            // Word keeps the reference behind the last letter, and a removal takes both.
            let held = match end {
                Some(removed) => removed && (remark.held || !remark.removed),
                None if remark.held => {
                    self.comments.forget(remark.key);
                    continue;
                }
                None => false,
            };
            let spot = CommentSpot {
                hidden: [first.1, last.1],
                held,
            };
            let all = hidden(self, id, |byte| byte == first.0)?;
            let plain = spot.hidden == [all, 0] && !held;
            self.comments
                .attach(remark.key, id, first.0..last.0, (!plain).then_some(spot))?;
        }
        Ok(rest)
    }

    /// Comments whose letters are all gone go with them.
    pub(super) fn drop_comments(&mut self, remarks: Vec<Remark>) {
        for remark in remarks {
            self.comments.forget(remark.key);
        }
    }
}
