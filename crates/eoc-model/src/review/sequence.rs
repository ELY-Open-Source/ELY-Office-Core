//! The text of a paragraph with everything that changes removed still in its place.
//! Edits and decisions work on these parts, and the list of changes is read back from them.

use std::collections::HashSet;
use std::ops::Range;

use super::track::copy_formats;
use super::{Kept, RemovedPart, Revision, RevisionId, RevisionKind};
use crate::{Format, ModelError, TextFormat, formatting::update};

/// Who changed a part. Parts that belong to one entry share the id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReviewMark {
    pub id: RevisionId,
    pub author: String,
    pub time: Option<i64>,
    pub moved: bool,
}

impl ReviewMark {
    pub(super) fn new(author: &str, time: Option<i64>) -> Result<Self, ModelError> {
        Ok(Self {
            id: RevisionId::new()?,
            author: author.to_owned(),
            time,
            moved: false,
        })
    }

    /// Whether a change that touches this one belongs to the same entry.
    fn joins(&self, next: &Self) -> bool {
        self.author == next.author && !self.moved && !next.moved
    }

    pub fn of(revision: &Revision) -> Self {
        Self {
            id: revision.id,
            author: revision.author.clone(),
            time: revision.created_unix_ms,
            moved: matches!(
                revision.kind,
                RevisionKind::MoveTo | RevisionKind::MoveFrom { .. }
            ),
        }
    }

    pub(super) fn revision(&self, id: RevisionId, at: usize, kind: RevisionKind) -> Revision {
        Revision {
            id,
            bytes: at..at,
            end: false,
            removed: Vec::new(),
            author: self.author.clone(),
            created_unix_ms: self.time,
            kind,
        }
    }
}

/// Who inserted and who removed the end of a paragraph.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewEnd {
    pub inserted: Option<ReviewMark>,
    pub removed: Option<ReviewMark>,
}

/// Text of a paragraph on which the same changes lie.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewPart {
    pub text: String,
    /// The place in the final text that this was made from. New and removed text has none.
    pub source: Option<Range<usize>>,
    pub inserted: Option<ReviewMark>,
    pub removed: Option<ReviewMark>,
    /// The change of format with the formats from before, relative to this text.
    pub changed: Option<(ReviewMark, Vec<TextFormat>)>,
    pub formats: Vec<TextFormat>,
    /// The final text has to take these formats, because it did not have them before.
    pub(super) patched: bool,
}

impl ReviewPart {
    pub fn new(text: String, formats: Vec<TextFormat>) -> Self {
        Self {
            text,
            formats,
            ..Self::default()
        }
    }

    /// Keeps the text before a byte and returns the rest.
    pub fn split(&mut self, at: usize) -> Self {
        let len = self.text.len();
        let cut = |formats: &[TextFormat], bytes: Range<usize>| {
            let mut out = Vec::new();
            copy_formats(&mut out, formats, bytes, 0);
            out
        };
        let changed = |bytes: Range<usize>| {
            let change = self.changed.as_ref();
            change.map(|(mark, previous)| (mark.clone(), cut(previous, bytes)))
        };
        let (left, right) = (changed(0..at), changed(at..len));
        let tail = Self {
            text: self.text[at..].to_owned(),
            source: self.source.as_ref().map(|s| s.start + at..s.end),
            inserted: self.inserted.clone(),
            removed: self.removed.clone(),
            changed: right,
            formats: cut(&self.formats, at..len),
            patched: self.patched,
        };
        self.changed = left;
        self.formats = cut(&self.formats, 0..at);
        self.text.truncate(at);
        if let Some(source) = &mut self.source {
            source.end = source.start + at;
        }
        tail
    }

    fn moved(&self) -> bool {
        let moved = |mark: &Option<ReviewMark>| mark.as_ref().is_some_and(|m| m.moved);
        moved(&self.inserted) || moved(&self.removed)
    }
}

/// The text with everything that was removed in its place. Without formats, parts have none.
pub fn review_parts(text: &str, formats: &[TextFormat], revisions: &[Revision]) -> Vec<ReviewPart> {
    let mut parts = Sequence::new(text, formats, revisions).parts;
    parts.retain(|part| !part.text.is_empty());
    parts
}

/// The changes that the end of the paragraph belongs to.
pub fn review_end(revisions: &[Revision]) -> ReviewEnd {
    let mut end = ReviewEnd::default();
    for revision in revisions.iter().filter(|r| r.end) {
        let mark = Some(ReviewMark::of(revision));
        match revision.kind {
            RevisionKind::Insertion | RevisionKind::MoveTo => end.inserted = mark,
            _ => end.removed = mark,
        }
    }
    end
}

/// The list of changes that these parts and the end of their paragraph show. Touching insertions,
/// and touching removals, of one author become one entry with the time of the first, as in Word.
pub fn review_list(
    mut parts: Vec<ReviewPart>,
    mut end: ReviewEnd,
) -> Result<Vec<Revision>, ModelError> {
    for layer in [Layer::Inserted, Layer::Removed] {
        for index in 1..parts.len() {
            let Some(last) = layer.of(&mut parts[index - 1]).clone() else {
                continue;
            };
            let mark = layer.of(&mut parts[index]);
            if mark.as_ref().is_some_and(|mark| last.joins(mark)) {
                *mark = Some(last);
            }
        }
        if let Some(part) = parts.last_mut()
            && let (Some(last), Some(mark)) = (layer.of(part), layer.end(&mut end))
            && last.joins(mark)
        {
            *mark = last.clone();
        }
    }
    let sequence = Sequence {
        parts,
        end,
        ..Sequence::default()
    };
    sequence.revisions()
}

#[derive(Clone, Copy)]
enum Layer {
    Inserted,
    Removed,
}

impl Layer {
    fn of(self, part: &mut ReviewPart) -> &mut Option<ReviewMark> {
        match self {
            Self::Inserted => &mut part.inserted,
            Self::Removed => &mut part.removed,
        }
    }

    fn end(self, end: &mut ReviewEnd) -> &mut Option<ReviewMark> {
        match self {
            Self::Inserted => &mut end.inserted,
            Self::Removed => &mut end.removed,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct Sequence {
    pub parts: Vec<ReviewPart>,
    /// The change of the paragraph's own format.
    pub paragraph: Option<Revision>,
    /// The change that the paragraph mark belongs to, with the earlier format of the mark.
    pub mark: Option<(ReviewMark, Format)>,
    pub end: ReviewEnd,
}

/// The ids of the changes of one paragraph.
pub(super) fn ids(revisions: &[Revision]) -> HashSet<RevisionId> {
    revisions.iter().map(|r| r.id).collect()
}

fn covering(
    revisions: &[Revision],
    formatting: bool,
    at: usize,
) -> impl Iterator<Item = &Revision> {
    revisions.iter().filter(move |r| {
        let fits = match r.kind {
            RevisionKind::Formatting { .. } => formatting,
            RevisionKind::Insertion | RevisionKind::MoveTo => !formatting,
            _ => false,
        };
        fits && r.bytes.start <= at && at < r.bytes.end
    })
}

impl Sequence {
    /// Formats can be left out when only the places of the changes matter.
    pub fn new(text: &str, formats: &[TextFormat], revisions: &[Revision]) -> Self {
        let mut found = Self {
            end: review_end(revisions),
            ..Self::default()
        };
        let mut stops = vec![0, text.len()];
        for revision in revisions {
            stops.extend([revision.bytes.start, revision.bytes.end]);
            match &revision.kind {
                RevisionKind::Paragraph { .. } => found.paragraph = Some(revision.clone()),
                RevisionKind::Formatting {
                    mark: Some(mark), ..
                } => found.mark = Some((ReviewMark::of(revision), mark.clone())),
                _ => {}
            }
        }
        stops.sort_unstable();
        stops.dedup();
        for (index, &at) in stops.iter().enumerate() {
            for revision in revisions.iter().filter(|r| r.bytes == (at..at)) {
                found.push_removed(revision, revisions);
            }
            let Some(&end) = stops.get(index + 1) else {
                break;
            };
            let changed = covering(revisions, true, at).next().map(|r| {
                let mut previous = Vec::new();
                if let RevisionKind::Formatting { previous: old, .. } = &r.kind {
                    let start = r.bytes.start;
                    copy_formats(&mut previous, old, at - start..end - start, 0);
                }
                (ReviewMark::of(r), previous)
            });
            let mut own = Vec::new();
            copy_formats(&mut own, formats, at..end, 0);
            found.parts.push(ReviewPart {
                text: text[at..end].to_owned(),
                source: Some(at..end),
                inserted: covering(revisions, false, at).next().map(ReviewMark::of),
                removed: None,
                changed,
                formats: own,
                patched: false,
            });
        }
        found
    }

    fn push_removed(&mut self, holder: &Revision, revisions: &[Revision]) {
        let (RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats }) =
            &holder.kind
        else {
            return;
        };
        let over: Vec<_> = revisions
            .iter()
            .flat_map(|r| r.removed.iter().map(move |part| (r, part)))
            .filter(|(_, part)| part.revision == holder.id)
            .collect();
        let mut stops = vec![0, text.len()];
        stops.extend(over.iter().flat_map(|(_, p)| [p.bytes.start, p.bytes.end]));
        stops.sort_unstable();
        stops.dedup();
        for pair in stops.windows(2) {
            let (at, end) = (pair[0], pair[1]);
            let mut part = ReviewPart {
                text: text[at..end].to_owned(),
                removed: Some(ReviewMark::of(holder)),
                ..ReviewPart::default()
            };
            copy_formats(&mut part.formats, formats, at..end, 0);
            for (revision, piece) in &over {
                if !(piece.bytes.start <= at && at < piece.bytes.end) {
                    continue;
                }
                if revision.kind.is_formatting() {
                    let start = piece.bytes.start;
                    let mut previous = Vec::new();
                    copy_formats(&mut previous, &piece.previous, at - start..end - start, 0);
                    part.changed = Some((ReviewMark::of(revision), previous));
                } else {
                    part.inserted = Some(ReviewMark::of(revision));
                }
            }
            self.parts.push(part);
        }
    }

    /// Divides the final text at a byte. Returns the part that starts there, behind removed text.
    pub fn cut(&mut self, byte: usize) -> Result<usize, ModelError> {
        let mut at = 0;
        for index in 0..self.parts.len() {
            let part = &mut self.parts[index];
            if part.removed.is_some() {
                continue;
            }
            if at == byte {
                return Ok(index);
            }
            let end = at + part.text.len();
            if byte < end {
                if !part.text.is_char_boundary(byte - at) {
                    return Err(ModelError::InvalidLocation);
                }
                let tail = part.split(byte - at);
                self.parts.insert(index + 1, tail);
                return Ok(index + 1);
            }
            at = end;
        }
        if at == byte {
            Ok(self.parts.len())
        } else {
            Err(ModelError::InvalidLocation)
        }
    }

    /// The parts from the first to the last byte of a range, with removed text between them.
    pub fn select(&mut self, bytes: &Range<usize>) -> Result<Range<usize>, ModelError> {
        let first = self.cut(bytes.start)?;
        if bytes.is_empty() {
            return Ok(first..first);
        }
        let mut end = self.cut(bytes.end)?;
        // Removed text at the end of the range stays outside.
        while end > first && self.parts[end - 1].removed.is_some() {
            end -= 1;
        }
        Ok(first..end)
    }

    /// Text can neither enter moved text nor take it away, because both ends of a move agree.
    fn check_moves(&self, range: &Range<usize>) -> Result<(), ModelError> {
        if self.parts[range.clone()].iter().any(ReviewPart::moved) {
            return Err(ModelError::InvalidLocation);
        }
        let right = match self.parts.get(range.end) {
            Some(part) => &part.inserted,
            None => &self.end.inserted,
        };
        if range.start > 0
            && let Some(left) = self.parts.get(range.start - 1)
            && let (Some(left), Some(right)) = (&left.inserted, right)
            && left.moved
            && left.id == right.id
        {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }

    /// An edit without tracking. New text belongs to no change, and what it replaces is gone.
    pub fn edit(&mut self, bytes: &Range<usize>, text: &str) -> Result<(), ModelError> {
        let range = self.select(bytes)?;
        self.check_moves(&range)?;
        let new = (!text.is_empty()).then(|| ReviewPart {
            text: text.to_owned(),
            ..ReviewPart::default()
        });
        self.parts.splice(range, new);
        Ok(())
    }

    /// A tracked replacement. Text that this author inserted goes away for good.
    pub fn track(
        &mut self,
        bytes: &Range<usize>,
        text: &str,
        author: &str,
        time: Option<i64>,
    ) -> Result<(), ModelError> {
        let range = self.select(bytes)?;
        self.check_moves(&range)?;
        let own = |part: &ReviewPart| {
            let mark = part.inserted.as_ref();
            part.removed.is_none() && mark.is_some_and(|m| m.author == author)
        };
        let removal = ReviewMark::new(author, time)?;
        let mut taken: Vec<_> = self.parts.splice(range.clone(), None).collect();
        taken.retain(|part| !own(part));
        for part in &mut taken {
            part.removed = Some(removal.clone());
            part.source = None;
            part.patched = false;
        }
        let mut at = range.start;
        let count = taken.len();
        self.parts.splice(at..at, taken);
        if count > 0 {
            self.join(Layer::Removed, at..at + count);
            at += count;
        }
        if !text.is_empty() {
            let new = ReviewPart {
                text: text.to_owned(),
                inserted: Some(ReviewMark::new(author, time)?),
                ..ReviewPart::default()
            };
            self.parts.insert(at, new);
            self.join(Layer::Inserted, at..at + 1);
        }
        Ok(())
    }

    /// Typing over part of a word marks the whole word, as if it had been typed again.
    pub fn retype(
        &mut self,
        word: &Range<usize>,
        bytes: &Range<usize>,
        text: &str,
        author: &str,
        time: Option<i64>,
    ) -> Result<(), ModelError> {
        let head = self.select(&(word.start..bytes.start))?;
        let mut kept: Vec<_> = self.parts[head].to_vec();
        kept.retain(|part| part.removed.is_none());
        let before = kept.len();
        let tail = self.select(&(bytes.end..word.end))?;
        kept.extend(
            self.parts[tail]
                .iter()
                .filter(|p| p.removed.is_none())
                .cloned(),
        );
        self.track(word, "", author, time)?;
        // What was removed for good must not come back from the copies, and the rest stays in place.
        let mark = ReviewMark::new(author, time)?;
        for part in &mut kept {
            part.inserted = Some(mark.clone());
        }
        let new = ReviewPart {
            text: text.to_owned(),
            inserted: Some(mark),
            ..ReviewPart::default()
        };
        kept.insert(before, new);
        let at = self.cut(word.start)?;
        let count = kept.len();
        self.parts.splice(at..at, kept);
        self.join(Layer::Inserted, at..at + count);
        Ok(())
    }

    /// A tracked change of format. Text that had one already keeps its first format as the earlier one.
    pub fn reformat(
        &mut self,
        bytes: &Range<usize>,
        format: &Format,
        author: &str,
        time: Option<i64>,
    ) -> Result<(), ModelError> {
        let (mut at, mut edges) = (0, Vec::new());
        for part in self.parts.iter().filter(|p| p.removed.is_none()) {
            let previous = part.changed.iter().flat_map(|(_, previous)| previous);
            for run in part.formats.iter().chain(previous) {
                edges.extend([at + run.bytes.start, at + run.bytes.end]);
            }
            at += part.text.len();
        }
        edges.retain(|edge| bytes.contains(edge));
        for edge in edges {
            self.cut(edge)?;
        }
        let range = self.select(bytes)?;
        let mark = ReviewMark::new(author, time)?;
        for part in &mut self.parts[range] {
            let new = update(&part.formats, &(0..part.text.len()), format);
            if new == part.formats {
                continue;
            }
            let old = std::mem::replace(&mut part.formats, new);
            let previous = part.changed.take().map_or(old, |(_, previous)| previous);
            part.changed = (previous != part.formats).then(|| (mark.clone(), previous));
        }
        Ok(())
    }

    /// Puts the text of the next paragraph behind this one, which is `at` bytes long.
    pub fn append(&mut self, mut next: Self, at: usize, kept: Kept) {
        for source in next.parts.iter_mut().filter_map(|p| p.source.as_mut()) {
            *source = source.start + at..source.end + at;
        }
        self.parts.append(&mut next.parts);
        if kept == Kept::Nothing {
            self.paragraph = next.paragraph;
            self.mark = next.mark;
            self.end = next.end;
        }
    }

    /// Divides the paragraph at a byte of its final text and returns the rear part. The changes of
    /// the paragraph's own format and of its end go with that.
    pub fn divide(&mut self, at: usize) -> Result<Self, ModelError> {
        // At the start nothing stays in front, also not the removed text that stands there.
        let index = if at == 0 { 0 } else { self.cut(at)? };
        self.check_moves(&(index..index))?;
        let moved = |mark: &Option<ReviewMark>| mark.as_ref().is_some_and(|m| m.moved);
        if moved(&self.end.inserted) || moved(&self.end.removed) {
            return Err(ModelError::InvalidLocation);
        }
        let mut rear = Self {
            parts: self.parts.split_off(index),
            paragraph: self.paragraph.take(),
            mark: self.mark.take(),
            end: std::mem::take(&mut self.end),
        };
        for source in rear.parts.iter_mut().filter_map(|p| p.source.as_mut()) {
            *source = source.start - at..source.end - at;
        }
        Ok(rear)
    }

    /// Leaves the text before a byte. Removed text beside a run that was cut belongs to the rear.
    pub fn keep_front(&mut self, end: usize, cut: bool) -> Result<(), ModelError> {
        let index = self.cut(end)?;
        let mut index = index.min(self.parts.len());
        while cut && index > 0 && self.parts[index - 1].removed.is_some() {
            index -= 1;
        }
        self.parts.truncate(index);
        self.paragraph = None;
        self.mark = None;
        self.end = ReviewEnd::default();
        Ok(())
    }

    /// Leaves the text behind a byte with the changes of the end and of the paragraph itself.
    pub fn keep_rear(&mut self, start: usize) -> Result<(), ModelError> {
        let index = self.cut(start)?;
        self.parts.drain(..index);
        Ok(())
    }

    /// Whether text stands before a byte of the final text, removed text included.
    pub fn has_text_before(&mut self, at: usize) -> Result<bool, ModelError> {
        let index = self.cut(at)?;
        Ok(self.parts[..index].iter().any(|p| !p.text.is_empty()))
    }

    /// Marks the end as inserted or removed, together with a change of the same author before it.
    pub fn mark_end(&mut self, mut mark: ReviewMark, removed: bool) {
        let layer = if removed {
            Layer::Removed
        } else {
            Layer::Inserted
        };
        self.parts.retain(|part| !part.text.is_empty());
        if let Some(part) = self.parts.last_mut()
            && let Some(last) = layer.of(part)
            && last.joins(&mark)
        {
            mark = last.clone();
        }
        *layer.end(&mut self.end) = Some(mark);
    }

    /// Goes on with the changes that reach the end of the paragraph before, which holds these ids.
    /// A change that no longer touches it becomes an entry of its own.
    pub fn follow(
        &mut self,
        above: &ReviewEnd,
        used: &HashSet<RevisionId>,
    ) -> Result<bool, ModelError> {
        self.parts.retain(|part| !part.text.is_empty());
        let mut above = above.clone();
        let mut changed = false;
        for layer in [Layer::Inserted, Layer::Removed] {
            let before = layer.end(&mut above).take();
            let first = match self.parts.first_mut() {
                Some(part) => layer.of(part),
                None => layer.end(&mut self.end),
            };
            let first = first.clone();
            let linked = first.filter(|first| {
                let before = before.as_ref();
                before.is_some_and(|b| b.joins(first) || b.moved && b.id == first.id)
            });
            let mut renamed = Vec::new();
            if let (Some(first), Some(before)) = (&linked, before) {
                renamed.push((first.id, before));
            }
            let parts = self.parts.iter_mut().map(|part| layer.of(part));
            for mark in parts.chain([layer.end(&mut self.end)]) {
                let Some(mark) = mark else { continue };
                let known = renamed.iter().find(|(old, _)| *old == mark.id);
                let new = match known {
                    Some((_, new)) => new.clone(),
                    None if used.contains(&mark.id) && !mark.moved => {
                        let new = Self::renumbered(mark)?;
                        renamed.push((mark.id, new.clone()));
                        new
                    }
                    None => continue,
                };
                changed |= *mark != new;
                *mark = new;
            }
        }
        // A change of format stays in its paragraph.
        let mut renamed: Vec<(RevisionId, ReviewMark)> = Vec::new();
        let parts = self.parts.iter_mut().filter_map(|p| p.changed.as_mut());
        let marks = parts.map(|(mark, _)| mark);
        for mark in marks.chain(self.mark.as_mut().map(|(mark, _)| mark)) {
            if !used.contains(&mark.id) {
                continue;
            }
            let known = renamed.iter().find(|(old, _)| *old == mark.id);
            let new = match known {
                Some((_, new)) => new.clone(),
                None => Self::renumbered(mark)?,
            };
            renamed.push((mark.id, new.clone()));
            *mark = new;
            changed = true;
        }
        Ok(changed)
    }

    fn renumbered(mark: &ReviewMark) -> Result<ReviewMark, ModelError> {
        Ok(ReviewMark {
            id: RevisionId::new()?,
            ..mark.clone()
        })
    }

    /// Decides the chosen changes. What is left keeps waiting. Returns whether the end goes.
    pub fn decide(&mut self, accept: bool, chosen: impl Fn(RevisionId) -> bool) -> bool {
        let hit = |mark: &Option<ReviewMark>| mark.as_ref().is_some_and(|m| chosen(m.id));
        self.parts.retain(|part| {
            let gone = if accept {
                &part.removed
            } else {
                &part.inserted
            };
            !hit(gone)
        });
        for part in &mut self.parts {
            if part
                .changed
                .as_ref()
                .is_some_and(|(mark, _)| chosen(mark.id))
                && let Some((_, previous)) = part.changed.take()
                && !accept
            {
                part.formats = previous;
                part.patched = true;
            }
            if hit(&part.inserted) {
                part.inserted = None;
            }
            if hit(&part.removed) {
                part.removed = None;
                part.patched = true;
            }
        }
        let gone = if accept {
            hit(&self.end.removed)
        } else {
            hit(&self.end.inserted)
        };
        self.end.inserted.take_if(|mark| gone || chosen(mark.id));
        self.end.removed.take_if(|mark| gone || chosen(mark.id));
        gone
    }

    /// Gives touching changes of one author one entry. An entry that was there before keeps its id.
    fn join(&mut self, layer: Layer, range: Range<usize>) {
        let Some(new) = layer.of(&mut self.parts[range.start]).clone() else {
            return;
        };
        let fits = |mark: &Option<ReviewMark>| {
            let mark = mark.as_ref();
            mark.filter(|m| m.author == new.author && !m.moved).cloned()
        };
        let left = range.start.checked_sub(1);
        let left = left.and_then(|at| fits(layer.of(&mut self.parts[at])));
        let right = match self.parts.get_mut(range.end) {
            Some(part) => fits(layer.of(part)),
            None => fits(layer.end(&mut self.end)),
        };
        let Some(mark) = left.or_else(|| right.clone()) else {
            return;
        };
        for part in &mut self.parts[range.clone()] {
            *layer.of(part) = Some(mark.clone());
        }
        if let Some(right) = right.filter(|right| right.id != mark.id) {
            let parts = self.parts[range.end..].iter_mut();
            let marks = parts.map(|part| layer.of(part));
            for found in marks.chain([layer.end(&mut self.end)]) {
                if found.as_ref().is_none_or(|m| m.id != right.id) {
                    break;
                }
                *found = Some(mark.clone());
            }
        }
    }

    /// Replacements that turn the final text into the one of this sequence.
    pub fn edits(&self, len: usize) -> Vec<(Range<usize>, String)> {
        let mut edits = Vec::new();
        let (mut at, mut text) = (0, String::new());
        let mut close = |at: usize, end: usize, text: &mut String| {
            if at < end || !text.is_empty() {
                edits.push((at..end, std::mem::take(text)));
            }
        };
        for part in self.parts.iter().filter(|p| p.removed.is_none()) {
            if let Some(source) = &part.source {
                close(at, source.start, &mut text);
                at = source.end;
            } else {
                text.push_str(&part.text);
            }
        }
        close(at, len, &mut text);
        edits
    }

    /// Ranges of the final text that have to take formats which they did not have before.
    pub fn patches(&self) -> Vec<(Range<usize>, &[TextFormat])> {
        let mut at = 0;
        let mut patches = Vec::new();
        for part in self.parts.iter().filter(|p| p.removed.is_none()) {
            let bytes = at..at + part.text.len();
            at = bytes.end;
            if part.patched {
                patches.push((bytes, part.formats.as_slice()));
            }
        }
        patches
    }

    /// The list of changes. A change that was divided goes on under new ids behind its first part.
    pub fn revisions(&self) -> Result<Vec<Revision>, ModelError> {
        let mut found: Vec<Revision> = self.paragraph.iter().cloned().collect();
        let mut builder = Builder::default();
        let mut at = 0;
        for part in &self.parts {
            let removed = builder.removed(part, at, &mut found)?;
            let bytes = if removed.is_some() {
                at..at
            } else {
                at..at + part.text.len()
            };
            builder.inserted(part, &bytes, removed.as_ref(), &mut found)?;
            builder.changed(part, &bytes, removed.as_ref(), &mut found)?;
            at = bytes.end;
        }
        builder.end(&self.end, at, &mut found)?;
        if let Some((mark, format)) = &self.mark {
            let last = builder
                .changed
                .as_ref()
                .filter(|open| open.source == mark.id);
            let index = match last {
                Some(open) => open.index,
                None => {
                    let id = builder.formats.claim(mark)?;
                    let kind = RevisionKind::formatting(Vec::new());
                    found.push(mark.revision(id, at, kind));
                    found.len() - 1
                }
            };
            if let RevisionKind::Formatting { mark, .. } = &mut found[index].kind {
                *mark = Some(format.clone());
            }
        }
        found.sort_by_key(Revision::order);
        Ok(found)
    }
}

/// Ids that an entry of one layer has already.
#[derive(Default)]
struct Ids(HashSet<RevisionId>);

impl Ids {
    fn claim(&mut self, mark: &ReviewMark) -> Result<RevisionId, ModelError> {
        if self.0.insert(mark.id) {
            return Ok(mark.id);
        }
        if mark.moved {
            return Err(ModelError::InvalidLocation);
        }
        RevisionId::new()
    }
}

/// The entry that the previous part belongs to.
struct Open {
    source: RevisionId,
    index: usize,
}

#[derive(Default)]
struct Builder {
    removals: Ids,
    insertions: Ids,
    formats: Ids,
    removed: Option<Open>,
    inserted: Option<Open>,
    changed: Option<Open>,
}

fn removal(moved: bool) -> RevisionKind {
    let (text, formats) = (String::new(), Vec::new());
    if moved {
        RevisionKind::MoveFrom { text, formats }
    } else {
        RevisionKind::Deletion { text, formats }
    }
}

fn insertion(moved: bool) -> RevisionKind {
    if moved {
        RevisionKind::MoveTo
    } else {
        RevisionKind::Insertion
    }
}

/// Continues an entry or starts a new one.
fn entry(
    open: &mut Option<Open>,
    ids: &mut Ids,
    mark: Option<&ReviewMark>,
    found: &mut Vec<Revision>,
    at: usize,
    kind: impl FnOnce(bool) -> RevisionKind,
) -> Result<Option<usize>, ModelError> {
    let Some(mark) = mark else {
        *open = None;
        return Ok(None);
    };
    if let Some(open) = open.as_ref().filter(|open| open.source == mark.id) {
        return Ok(Some(open.index));
    }
    let id = ids.claim(mark)?;
    found.push(mark.revision(id, at, kind(mark.moved)));
    let index = found.len() - 1;
    *open = Some(Open {
        source: mark.id,
        index,
    });
    Ok(Some(index))
}

/// The removal that holds a part, with the place of the part in the removed text.
struct Held {
    id: RevisionId,
    bytes: Range<usize>,
}

fn cover(revision: &mut Revision, held: Option<&Held>, bytes: &Range<usize>) -> usize {
    let Some(held) = held else {
        if revision.bytes.is_empty() {
            revision.bytes.start = bytes.start;
        }
        revision.bytes.end = bytes.end;
        return bytes.start - revision.bytes.start;
    };
    match revision.removed.last_mut() {
        Some(last) if last.revision == held.id && last.bytes.end == held.bytes.start => {
            last.bytes.end = held.bytes.end;
        }
        _ => revision.removed.push(RemovedPart {
            revision: held.id,
            bytes: held.bytes.clone(),
            previous: Vec::new(),
        }),
    }
    let start = revision.removed.last().map_or(0, |last| last.bytes.start);
    held.bytes.start - start
}

impl Builder {
    fn end(
        &mut self,
        end: &ReviewEnd,
        at: usize,
        found: &mut Vec<Revision>,
    ) -> Result<(), ModelError> {
        let (open, ids) = (&mut self.removed, &mut self.removals);
        let removed = entry(open, ids, end.removed.as_ref(), found, at, removal)?;
        let (open, ids) = (&mut self.inserted, &mut self.insertions);
        let inserted = entry(open, ids, end.inserted.as_ref(), found, at, insertion)?;
        for index in [removed, inserted].into_iter().flatten() {
            found[index].end = true;
        }
        Ok(())
    }

    fn removed(
        &mut self,
        part: &ReviewPart,
        at: usize,
        found: &mut Vec<Revision>,
    ) -> Result<Option<Held>, ModelError> {
        let index = entry(
            &mut self.removed,
            &mut self.removals,
            part.removed.as_ref(),
            found,
            at,
            removal,
        )?;
        let Some(index) = index else { return Ok(None) };
        let id = found[index].id;
        let (RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats }) =
            &mut found[index].kind
        else {
            return Err(ModelError::InternalError);
        };
        let start = text.len();
        text.push_str(&part.text);
        copy_formats(formats, &part.formats, 0..part.text.len(), start);
        Ok(Some(Held {
            id,
            bytes: start..text.len(),
        }))
    }

    fn inserted(
        &mut self,
        part: &ReviewPart,
        bytes: &Range<usize>,
        held: Option<&Held>,
        found: &mut Vec<Revision>,
    ) -> Result<(), ModelError> {
        let index = entry(
            &mut self.inserted,
            &mut self.insertions,
            part.inserted.as_ref(),
            found,
            bytes.start,
            insertion,
        )?;
        if let Some(index) = index {
            cover(&mut found[index], held, bytes);
        }
        Ok(())
    }

    fn changed(
        &mut self,
        part: &ReviewPart,
        bytes: &Range<usize>,
        held: Option<&Held>,
        found: &mut Vec<Revision>,
    ) -> Result<(), ModelError> {
        let change = part.changed.as_ref();
        let index = entry(
            &mut self.changed,
            &mut self.formats,
            change.map(|(mark, _)| mark),
            found,
            bytes.start,
            |_| RevisionKind::formatting(Vec::new()),
        )?;
        let (Some(index), Some((_, old))) = (index, change) else {
            return Ok(());
        };
        let revision = &mut found[index];
        let at = cover(revision, held, bytes);
        let previous = match (held, &mut revision.kind) {
            (Some(_), _) => revision.removed.last_mut().map(|last| &mut last.previous),
            (None, RevisionKind::Formatting { previous, .. }) => Some(previous),
            _ => None,
        };
        let previous = previous.ok_or(ModelError::InternalError)?;
        copy_formats(previous, old, 0..part.text.len(), at);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
