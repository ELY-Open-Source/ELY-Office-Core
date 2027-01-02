//! Changes that cover paragraph ends. One entry can reach over several paragraphs.

use std::collections::HashSet;
use std::sync::Arc;

use super::remarks::Remark;
use super::sequence::{Sequence, ids, review_end};
use super::track::sequence;
use super::{
    PriorParagraph, ReviewDecision, ReviewEnd, ReviewMark, Revision, RevisionId, RevisionKind,
    install, metadata, paragraph,
};
use crate::{
    Format, Model, ModelError, Object, ObjectId, ParagraphFlow, ParagraphFormat,
    ParagraphProperties, Place, Transaction,
};

/// What a paragraph keeps when the text of the next one comes behind its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// Its end went away. It takes the style, the format and the end of the next paragraph.
    Nothing,
    /// The end of the next paragraph went away.
    All,
}

/// A paragraph whose text went on in another one when a paragraph end was decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JoinedParagraph {
    pub id: ObjectId,
    /// Where its text began at that time.
    pub at: usize,
    pub kept: Kept,
}

fn format_of(model: &Model, id: ObjectId) -> Result<PriorParagraph, ModelError> {
    Ok(PriorParagraph {
        style: model.object_style(id)?,
        format: model.paragraph_format(id)?,
        flow: model.paragraph_properties(id)?.flow.clone(),
    })
}

/// A list starts again at one paragraph only, which says nothing about the format of the next one.
fn same_look(left: &PriorParagraph, right: &PriorParagraph) -> bool {
    let look = |format: &PriorParagraph| {
        let mut format = format.clone();
        if let Some(list) = &mut format.flow.numbering {
            list.restart = None;
        }
        format
    };
    look(left) == look(right)
}

/// The entry for a paragraph that gets another format. A change that was open already keeps its
/// earlier format, and going back to that leaves no mark.
fn reformatted(
    open: Option<Revision>,
    old: PriorParagraph,
    new: &PriorParagraph,
    (author, time): (&str, Option<i64>),
) -> Result<Option<Revision>, ModelError> {
    let previous = match open.map(|revision| revision.kind) {
        Some(RevisionKind::Paragraph { previous }) => previous,
        _ => Box::new(old),
    };
    if *previous == *new {
        return Ok(None);
    }
    let mark = ReviewMark::new(author, time)?;
    let kind = RevisionKind::Paragraph { previous };
    Ok(Some(mark.revision(mark.id, 0, kind)))
}

/// Where a paragraph stands while ends around it are hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShownParagraph {
    pub id: ObjectId,
    /// The paragraph that shows its text, which can be the same one.
    pub shown: ObjectId,
    pub at: usize,
}

fn end_goes(model: &Model, id: ObjectId, decision: ReviewDecision) -> Result<bool, ModelError> {
    let end = review_end(model.revisions(id)?);
    Ok(match decision {
        ReviewDecision::Accept => end.removed.is_some(),
        ReviewDecision::Reject => end.inserted.is_some(),
    })
}

impl Model {
    /// Whether a paragraph end would go away if everything was decided like this.
    pub fn hides_ends(&self, decision: ReviewDecision) -> Result<bool, ModelError> {
        for id in self.walk_text() {
            if end_goes(self, id, decision)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The block beside this one in the same text, without pictures that are anchored in it.
    pub(super) fn beside(
        &self,
        id: ObjectId,
        forward: bool,
    ) -> Result<Option<ObjectId>, ModelError> {
        let (story, mut index) = match self.place(id)? {
            Place::Body(index) => (None, index),
            Place::Story { story, index } => (Some(self.story(story)?), index),
            Place::ChartData(_) => return Ok(None),
        };
        loop {
            let next = if forward {
                index.checked_add(1)
            } else {
                index.checked_sub(1)
            };
            let Some(next) = next else { return Ok(None) };
            index = next;
            let block = match story {
                Some(story) => story.get(index).copied(),
                None => self.order.get(index).copied(),
            };
            match block {
                Some(block) if self.entry(block)?.picture_anchor.is_some() => {}
                block => return Ok(block),
            }
        }
    }

    pub(super) fn paragraph_beside(
        &self,
        id: ObjectId,
        forward: bool,
    ) -> Result<Option<ObjectId>, ModelError> {
        let block = self.beside(id, forward)?;
        Ok(block.filter(|&id| matches!(self.object(id), Ok(Object::Paragraph(_)))))
    }

    /// Joins the changes at the start of a paragraph with those that reach the end of the one before.
    pub(super) fn follow_changes(&mut self, id: ObjectId) -> Result<bool, ModelError> {
        let revisions = self.revisions(id)?;
        if revisions.is_empty() {
            return Ok(false);
        }
        let Some(before) = self.paragraph_near(id, false)? else {
            return Ok(false);
        };
        let before = self.revisions(before)?;
        let (above, used) = (review_end(before), ids(before));
        self.follow(id, &above, &used)
    }

    fn follow(
        &mut self,
        id: ObjectId,
        above: &ReviewEnd,
        used: &HashSet<RevisionId>,
    ) -> Result<bool, ModelError> {
        let revisions = self.revisions(id)?;
        if *above == ReviewEnd::default() && revisions.iter().all(|r| !used.contains(&r.id)) {
            return Ok(false);
        }
        let mut sequence = sequence(self, id)?;
        let changed = sequence.follow(above, used)?;
        if changed {
            install(self, id, sequence.revisions()?)?;
        }
        Ok(changed)
    }

    /// Divides the entries that reached over several paragraphs where blocks came or went between them.
    pub(crate) fn part_changes(&mut self) -> Result<(), ModelError> {
        let changed = |id: &ObjectId| self.revisions(*id).is_ok_and(|all| !all.is_empty());
        let paragraphs: Vec<_> = self.walk_text().filter(changed).collect();
        let mut used = HashSet::new();
        for id in paragraphs {
            let above = match self.paragraph_near(id, false)? {
                Some(before) => review_end(self.revisions(before)?),
                None => ReviewEnd::default(),
            };
            self.follow(id, &above, &used)?;
            used.extend(ids(self.revisions(id)?));
        }
        Ok(())
    }

    /// Keeps the entries of a paragraph and of those behind it in order after a change.
    pub(crate) fn relink_changes(&mut self, id: ObjectId) -> Result<(), ModelError> {
        self.follow_changes(id)?;
        let mut at = id;
        while let Some(next) = self.paragraph_near(at, true)? {
            if !self.follow_changes(next)? {
                break;
            }
            at = next;
        }
        Ok(())
    }

    /// Paragraphs whose text went on in this one since it was read, in the order of the text.
    pub fn joined_paragraphs(&self, id: ObjectId) -> Result<&[JoinedParagraph], ModelError> {
        Ok(self.entry(id)?.joined.as_deref().unwrap_or_default())
    }

    /// This state with the paragraphs joined that the decisions in `after` joined, and nothing else.
    /// None when there are none.
    pub fn with_joins_of(&self, after: &Self) -> Result<Option<Self>, ModelError> {
        let mut result: Option<Self> = None;
        for (&id, entry) in &after.objects {
            for joined in entry.joined.iter().flat_map(|all| all.iter()) {
                let known = result.as_ref().unwrap_or(self);
                if known.entry(id).is_err() || known.entry(joined.id).is_err() {
                    continue;
                }
                let model = result.get_or_insert_with(|| self.fork());
                model.change(|tx| tx.join_end(id, joined.id, joined.kept))?;
            }
        }
        Ok(result)
    }
}

impl Transaction<'_> {
    /// Takes away the paragraph ends that go if everything is decided like this. All other changes
    /// stay open, and an end that cannot go stays. Rows without any cell that stays go as a whole.
    /// Returns where the text of the joined paragraphs is, in the order of the document.
    pub fn hide_ends(
        &mut self,
        decision: ReviewDecision,
    ) -> Result<Vec<ShownParagraph>, ModelError> {
        let model = self.model();
        let mut ends = Vec::new();
        for id in model.walk_text() {
            if end_goes(model, id, decision)? {
                ends.push(id);
            }
        }
        let accept = decision == ReviewDecision::Accept;
        if !accept {
            let loose = model.loose_ends(&ends)?;
            ends.retain(|id| !loose.contains(id));
        }
        for (table, row) in model.closing_rows(&ends, accept, &|_| true)? {
            self.close_row(table, row)?;
        }
        ends.retain(|&id| self.model().entry(id).is_ok());
        let mut places: Vec<ShownParagraph> = Vec::new();
        for id in ends.into_iter().rev() {
            let model = self.model();
            let leaves = model.ends_cell(id)?;
            let next = if leaves {
                model.behind_cell(id)?
            } else {
                model.paragraph_beside(id, true)?
            };
            let before = model.paragraph_beside(id, false)?;
            let empty = paragraph(model, id)?.is_empty()
                && model.paragraph_properties(id)?.section.is_none();
            let (first, second, kept) = match (next, before) {
                (Some(next), _) => (id, next, Kept::Nothing),
                (None, Some(before)) if empty && !leaves && decision == ReviewDecision::Accept => {
                    (before, id, Kept::All)
                }
                _ => continue,
            };
            let at = paragraph(model, first)?.len();
            let mut trial = model.fork();
            let Ok(shown) = trial.change(|tx| {
                if leaves {
                    tx.leave_cell(id)?;
                }
                tx.join_end(first, second, kept)
            }) else {
                continue;
            };
            *self.0 = trial;
            for (id, at) in [(second, at), (first, 0)] {
                let mut known = false;
                for place in places.iter_mut().filter(|place| place.shown == id) {
                    known |= place.id == id;
                    place.shown = shown;
                    place.at += at;
                }
                if !known {
                    places.push(ShownParagraph { id, shown, at });
                }
            }
        }
        places.reverse();
        Ok(places)
    }

    /// Starts a new paragraph at a byte without tracking, and returns the one that holds the text
    /// behind it. Open changes of the text are divided, and those of the old end stay with the rear one.
    pub fn split_paragraph(&mut self, id: ObjectId, at: usize) -> Result<ObjectId, ModelError> {
        if self.model().revisions(id)?.is_empty() {
            return self.divide_paragraph(id, at, false);
        }
        let mut front = sequence(self.model(), id)?;
        let mut rear = front.divide(at)?;
        if at > 0 {
            // Word gives up an open change of format when the paragraph is divided.
            rear.paragraph = None;
        }
        let remarks = self.0.lift_comments(id, 0)?;
        self.set_changes(id, None)?;
        let next = self.divide_paragraph(id, at, true)?;
        self.set_halves(next, (&front, &rear), remarks)?;
        Ok(next)
    }

    fn set_halves(
        &mut self,
        next: ObjectId,
        (front, rear): (&Sequence, &Sequence),
        mut remarks: Vec<Remark>,
    ) -> Result<(), ModelError> {
        let before = self.model().paragraph_beside(next, false)?;
        let before = before.ok_or(ModelError::InternalError)?;
        self.set_changes(before, Some(front))?;
        self.set_changes(next, Some(rear))?;
        // A comment on both parts stays on the first one.
        remarks.iter_mut().for_each(|remark| remark.cut(front));
        let remarks = self.0.settle_comments(before, remarks, front)?;
        let gone = self.0.settle_comments(next, remarks, rear)?;
        self.0.drop_comments(gone);
        let of = |model: &Model| -> Result<Vec<_>, ModelError> {
            Ok(model.revisions(next)?.iter().map(|r| r.id).collect())
        };
        let old = of(self.model())?;
        self.0.relink_changes(before)?;
        let new = of(self.model())?;
        let entry = self.0.objects.get_mut(&next);
        let entry = entry.ok_or(ModelError::MissingObject(next))?;
        if let Some(divided) = entry.divided.as_mut().map(Arc::make_mut) {
            for (old, new) in old.into_iter().zip(new) {
                divided.rename(old, new);
            }
        }
        Ok(())
    }

    /// Starts a new paragraph at a byte with tracking, and returns the one that holds the text behind
    /// it. Only the new end is marked. Everything that belongs to the old end stays with the rear one.
    pub fn track_split(
        &mut self,
        id: ObjectId,
        at: usize,
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<ObjectId, ModelError> {
        metadata(author, created_unix_ms)?;
        let mark = ReviewMark::new(author, created_unix_ms)?;
        let model = self.model();
        let len = paragraph(model, id)?.len();
        let old = format_of(model, id)?;
        let mut front = sequence(model, id)?;
        let open = front.paragraph.clone();
        // Word puts new text behind removed text, and a new end behind a removed one.
        let behind = at == len && front.end.removed.is_some();
        let stays = !behind && !model.revisions(id)?.is_empty();
        let mut rear = if behind {
            let mut rear = Sequence::default();
            rear.mark_end(mark, false);
            rear
        } else {
            let rear = front.divide(at)?;
            front.mark_end(mark, false);
            rear
        };
        let remarks = self.0.lift_comments(id, 0)?;
        self.set_changes(id, None)?;
        let next = self.divide_paragraph(id, at, stays)?;
        // At the end the new paragraph can have the style that follows the old one.
        let new = format_of(self.model(), next)?;
        if at == len && !same_look(&old, &new) {
            rear.paragraph = reformatted(open, old, &new, (author, created_unix_ms))?;
        }
        self.set_halves(next, (&front, &rear), remarks)?;
        Ok(next)
    }

    /// Removes the text between two places with tracking, and the paragraph ends in it. Returns where
    /// text has to go that replaces it. What this author inserted goes away without a mark.
    pub fn track_removal(
        &mut self,
        from: (ObjectId, usize),
        to: (ObjectId, usize),
        author: &str,
        created_unix_ms: Option<i64>,
    ) -> Result<(ObjectId, usize), ModelError> {
        metadata(author, created_unix_ms)?;
        let mut all = vec![from.0];
        while let Some(&last) = all.last()
            && last != to.0
        {
            let next = self.model().paragraph_beside(last, true)?;
            all.push(next.ok_or(ModelError::InvalidLocation)?);
        }
        let model = self.model();
        // The paragraphs behind take the format of the first one, unless that goes as a whole.
        let first = format_of(model, from.0)?;
        let stays = sequence(model, from.0)?.has_text_before(from.1)?;
        let who = (author, created_unix_ms);
        for &id in &all {
            let len = paragraph(self.model(), id)?.len();
            let start = if id == from.0 { from.1 } else { 0 };
            let end = if id == to.0 { to.1 } else { len };
            if start != end {
                self.track_text(id, start..end, "", who.0, who.1)?;
            }
            if stays && id != from.0 {
                self.track_paragraph(id, &first, who)?;
            }
        }
        if all.len() == 1 {
            return Ok(from);
        }
        let mut place = (to.0, 0);
        let mut last = None;
        for pair in all.windows(2).rev() {
            let at = paragraph(self.model(), pair[0])?.len();
            // What is left of the pair can be either of the two.
            let next = last.unwrap_or(pair[1]);
            last = self.track_end(pair[0], next, who)?;
            if let Some(id) = last.filter(|_| place.0 == next) {
                place = (id, at + place.1);
            }
        }
        Ok(place)
    }

    /// Removes one paragraph end. When this author had inserted it, the two paragraphs become one, and
    /// that is returned.
    fn track_end(
        &mut self,
        id: ObjectId,
        next: ObjectId,
        (author, time): (&str, Option<i64>),
    ) -> Result<Option<ObjectId>, ModelError> {
        let mut changes = sequence(self.model(), id)?;
        let end = &changes.end;
        if [&end.inserted, &end.removed]
            .into_iter()
            .flatten()
            .any(|mark| mark.moved)
        {
            return Err(ModelError::InvalidLocation);
        }
        if end.inserted.as_ref().is_some_and(|m| m.author == author) {
            return self.join_end(id, next, Kept::Nothing).map(Some);
        }
        changes.mark_end(ReviewMark::new(author, time)?, true);
        self.set_changes(id, Some(&changes))?;
        self.0.relink_changes(id)?;
        Ok(None)
    }

    /// Gives a paragraph another style and format with tracking. A change that was open already
    /// keeps its earlier format, and going back to that leaves no mark.
    fn track_paragraph(
        &mut self,
        id: ObjectId,
        new: &PriorParagraph,
        who: (&str, Option<i64>),
    ) -> Result<(), ModelError> {
        let model = self.model();
        let old = format_of(model, id)?;
        if old == *new {
            return Ok(());
        }
        let mut changes = sequence(model, id)?;
        changes.paragraph = reformatted(changes.paragraph.take(), old, new, who)?;
        self.set_style(id, new.style)?;
        self.set_paragraph_format(id, new.format)?;
        let props = ParagraphProperties {
            flow: new.flow.clone(),
            ..self.model().paragraph_properties(id)?.clone()
        };
        self.set_paragraph_properties(id, props)?;
        self.set_changes(id, Some(&changes))
    }

    fn set_changes(&mut self, id: ObjectId, changes: Option<&Sequence>) -> Result<(), ModelError> {
        let revisions = changes.map(Sequence::revisions).transpose()?;
        install(self.0, id, revisions.unwrap_or_default())
    }

    /// Carries out the decision that the end of a paragraph goes away.
    pub(super) fn close_end(&mut self, id: ObjectId) -> Result<(), ModelError> {
        if self.model().ends_cell(id)? {
            let next = self.leave_cell(id)?;
            return self.join_end(id, next, Kept::Nothing).map(drop);
        }
        let model = self.model();
        if let Some(next) = model.paragraph_beside(id, true)? {
            return self.join_end(id, next, Kept::Nothing).map(drop);
        }
        // Nothing can come behind this text. Without text the paragraph goes as a whole.
        let before = model.paragraph_beside(id, false)?;
        let last = model.beside(id, true)?.is_none();
        match before {
            Some(before)
                if paragraph(model, id)?.is_empty()
                    && model.paragraph_properties(id)?.section.is_none() =>
            {
                self.join_end(before, id, Kept::All).map(drop)
            }
            // Word ends the document with a plain paragraph then.
            _ if last => {
                let props = model.paragraph_properties(id)?.clone();
                self.set_style(id, None)?;
                self.set_paragraph_format(id, ParagraphFormat::default())?;
                let props = ParagraphProperties {
                    flow: ParagraphFlow::default(),
                    mark: Format::default(),
                    ..props
                };
                self.set_paragraph_properties(id, props)
            }
            _ => Err(ModelError::InvalidLocation),
        }
    }

    /// Puts the text of two paragraphs into one and returns that. A paragraph of a file stays rather
    /// than a new one, so that nothing is lost that only the file has.
    fn join_end(
        &mut self,
        first: ObjectId,
        second: ObjectId,
        kept: Kept,
    ) -> Result<ObjectId, ModelError> {
        let model = self.model();
        let (at, more) = (
            paragraph(model, first)?.len(),
            paragraph(model, second)?.len(),
        );
        let mut joined = sequence(model, first)?;
        let before = joined.whole_len();
        joined.append(sequence(model, second)?, at, kept);
        let (front, rear) = (model.entry(first)?, model.entry(second)?);
        let back = crate::divided::rejoined((front, first, at), rear, more);
        let back = back.filter(|_| front.divided.is_none());
        let runs = back.unwrap_or_else(|| front.runs.join(at, &rear.runs, more));
        let mut decided = front.decided.as_deref().unwrap_or_default().to_vec();
        decided.extend(rear.decided.as_deref().unwrap_or_default());
        let behind = kept == Kept::Nothing && front.runs.is_added() && !rear.runs.is_added();
        let (id, gone) = if behind {
            (second, first)
        } else {
            (first, second)
        };
        let mut pieces = front.joined.as_deref().unwrap_or_default().to_vec();
        pieces.push(JoinedParagraph {
            id: gone,
            at: if behind { 0 } else { at },
            kept,
        });
        let later = rear.joined.as_deref().unwrap_or_default().iter();
        pieces.extend(later.map(|piece| JoinedParagraph {
            id: piece.id,
            at: piece.at + at,
            kept: if kept == Kept::All { kept } else { piece.kept },
        }));
        let (style, format) = (rear.style, rear.paragraph);
        let props = model.paragraph_properties(second)?.clone();
        if kept == Kept::Nothing && props.section.is_some() {
            self.0.join_section_at(second)?;
        }
        let mut remarks = self.0.lift_comments(first, 0)?;
        remarks.extend(self.0.lift_comments(second, before)?);
        self.set_changes(first, None)?;
        self.set_changes(second, None)?;
        if behind {
            self.join_behind(first, second)?;
        } else {
            self.join(first, second)?;
        }
        if !behind && kept == Kept::Nothing {
            self.set_style(id, style)?;
            self.set_paragraph_format(id, format)?;
            let props = ParagraphProperties {
                mark: props.mark,
                flow: props.flow,
                ..self.model().paragraph_properties(id)?.clone()
            };
            self.set_paragraph_properties(id, props)?;
        }
        self.set_changes(id, Some(&joined))?;
        let gone = self.0.settle_comments(id, remarks, &joined)?;
        self.0.drop_comments(gone);
        let entry = self.0.objects.get_mut(&id);
        let entry = entry.ok_or(ModelError::MissingObject(id))?;
        entry.runs = runs;
        entry.decided = (!decided.is_empty()).then(|| decided.into());
        entry.joined = Some(Arc::from(pieces));
        self.0.relink_changes(id)?;
        Ok(id)
    }
}
