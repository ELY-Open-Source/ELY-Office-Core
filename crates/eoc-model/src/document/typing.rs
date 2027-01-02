use super::{Document, ModelError, Snapshot, State, Transaction, Version, text};
use crate::{ChangeSet, EditTarget, Model, NewContent, ObjectId};
use std::ops::Range;

#[derive(Default)]
pub struct Typing {
    last: Option<(Version, EditTarget, usize)>,
}

#[derive(Clone, Copy)]
pub(super) struct Run {
    first: u64,
    last: u64,
    pub(super) closed: bool,
}

pub(super) enum Input {
    Separate,
    Start,
    Continue,
    Generated,
    /// A copy for another format. It is no edit of the user, so plain locks of worksheets do not stop it.
    Projection,
}

impl Input {
    pub(super) fn generated(&self) -> bool {
        matches!(self, Self::Generated)
    }

    pub(super) fn check(
        &self,
        from: &Model,
        to: &Model,
        changes: &ChangeSet,
    ) -> Result<(), ModelError> {
        match self {
            Self::Generated => from.check_generated(to, changes),
            Self::Projection => from.check_projection(to, changes),
            Self::Separate | Self::Start | Self::Continue => {
                from.check_changes(to, changes)?;
                if changes.slides.is_empty() {
                    return Ok(());
                }
                to.admits(NewContent::Clicks)
            }
        }
    }

    pub(super) fn apply(
        &self,
        model: &mut Model,
        edits: &mut text::Edits,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<(), ModelError> {
        let (order, owners) = (model.order.clone(), model.owners.clone());
        if self.generated() {
            let locks = model.open_generated();
            apply(&mut Transaction(model, edits))?;
            model.close_generated(locks)?;
        } else {
            apply(&mut Transaction(model, edits))?;
        }
        if model.order.ptr_eq(&order) && model.owners.ptr_eq(&owners) {
            return Ok(());
        }
        model.part_changes()
    }
}

impl Document {
    pub fn type_utf8(
        &self,
        expected: Version,
        target: EditTarget,
        byte: usize,
        value: &str,
        typing: &mut Typing,
    ) -> Result<Snapshot, ModelError> {
        if value.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        let input = if typing.last == Some((expected, target, byte)) {
            Input::Continue
        } else {
            Input::Start
        };
        let mut end = byte
            .checked_add(value.len())
            .ok_or(ModelError::ResourceLimit)?;
        let next = self.edit_input(expected, input, |tx| {
            tx.replace_utf8(target, &[(byte..byte, value)])?;
            let text = target.text(tx.model())?;
            if end < text.len() {
                end = super::text::boundaries(text)
                    .find(|&stop| stop >= end)
                    .ok_or(ModelError::InvalidLocation)?;
            }
            Ok(())
        })?;
        typing.last = Some((next.version(), target, end));
        Ok(next)
    }
}

impl Document {
    /// Typing with tracking. Letters typed one behind the other share an undo step and an entry.
    pub fn track_type(
        &self,
        expected: Version,
        id: ObjectId,
        bytes: Range<usize>,
        value: &str,
        (author, created_unix_ms): (&str, Option<i64>),
        typing: &mut Typing,
    ) -> Result<Snapshot, ModelError> {
        if value.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        let target = EditTarget::Object(id);
        let goes_on = bytes.is_empty() && typing.last == Some((expected, target, bytes.start));
        let input = if goes_on {
            Input::Continue
        } else {
            Input::Start
        };
        let mut end = 0;
        let next = self.edit_input(expected, input, |tx| {
            end = tx
                .retype_text(id, bytes, value, author, created_unix_ms)?
                .end;
            Ok(())
        })?;
        typing.last = Some((next.version(), target, end));
        Ok(next)
    }
}

impl State {
    pub(super) fn record_input(&self, next: &mut Snapshot, input: Input) -> bool {
        let revision = next.version.revision;
        let previous = &self.current.content;
        let continue_run = matches!(input, Input::Continue)
            && previous.id != self.saved.id
            && self.redo.is_empty();
        let prior = previous
            .typing
            .filter(|r| continue_run && !r.closed && r.last == self.current.version.revision);
        next.content.typing = match input {
            Input::Separate | Input::Generated | Input::Projection => None,
            Input::Start | Input::Continue => Some(Run {
                first: prior.map_or(revision, |r| r.first),
                last: revision,
                closed: false,
            }),
        };
        prior.is_some()
    }

    // A save can finish after later keystrokes have already merged into its undo step.
    pub(super) fn split_saved_input(&mut self, saved: &Snapshot) -> Result<(), ModelError> {
        let revision = saved.version.revision;
        if revision == self.current.version.revision
            || saved.content.typing.is_none_or(|r| r.last != revision)
        {
            return Ok(());
        }
        let contains = |c: &super::Content| {
            c.typing
                .is_some_and(|r| r.first <= revision && revision < r.last)
        };
        let split = |current: &mut super::Content| {
            let mut boundary = saved.content.clone();
            boundary.held.retag(crate::memory::Category::Undo);
            if let Some(run) = current.typing.as_mut() {
                boundary.typing = Some(Run {
                    first: run.first,
                    last: revision,
                    closed: true,
                });
                run.first = revision + 1;
            }
            boundary
        };
        if contains(&self.current.content) {
            self.undo
                .try_reserve(1)
                .map_err(|_| ModelError::ResourceLimit)?;
            self.undo.push(split(&mut self.current.content));
        } else if let Some(i) = self.undo.iter().rposition(contains) {
            self.undo
                .try_reserve(1)
                .map_err(|_| ModelError::ResourceLimit)?;
            let boundary = split(&mut self.undo[i]);
            self.undo.insert(i, boundary);
        } else if let Some(i) = self.redo.iter().rposition(contains) {
            self.redo
                .try_reserve(1)
                .map_err(|_| ModelError::ResourceLimit)?;
            let boundary = split(&mut self.redo[i]);
            self.redo.insert(i + 1, boundary);
        }
        Ok(())
    }
}
