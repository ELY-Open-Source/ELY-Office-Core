mod decision;
mod ends;
mod remarks;
mod rows;
mod sequence;
mod track;

pub use ends::{JoinedParagraph, Kept, ShownParagraph};
pub use sequence::{ReviewEnd, ReviewMark, ReviewPart, review_end, review_list, review_parts};

use std::collections::{BTreeMap, btree_map};
use std::ops::Range;
use std::sync::Arc;

use crate::formatting::validate_formats;
use crate::{
    Entry, Format, Model, ModelError, NEXT_ID, Numbering, Object, ObjectId, ParagraphFlow,
    ParagraphFormat, StyleId, TextFormat, allocate, document::text::boundaries,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct RevisionId(u64);

crate::numbered!(RevisionId);

impl RevisionId {
    pub fn new() -> Result<Self, ModelError> {
        allocate(&NEXT_ID).map(Self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Revision {
    pub id: RevisionId,
    /// UTF-8 range in the final paragraph. Removed text occupies a zero-width stop.
    pub bytes: Range<usize>,
    /// The change also covers the end of the paragraph, and goes on in the next one when that
    /// starts with an entry that has the same id.
    pub end: bool,
    /// What this change also covers in text that is not in the final paragraph any more.
    pub removed: Vec<RemovedPart>,
    pub author: String,
    pub created_unix_ms: Option<i64>,
    pub kind: RevisionKind,
}

/// What a change of paragraph format replaced.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PriorParagraph {
    pub style: Option<StyleId>,
    pub format: ParagraphFormat,
    pub flow: ParagraphFlow,
}

/// The part of a change that lies in text which a deletion or a move took away.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemovedPart {
    /// The change that holds the text.
    pub revision: RevisionId,
    /// UTF-8 range in the removed text.
    pub bytes: Range<usize>,
    /// Formats from before, relative to this part. Only changes of format have them.
    pub previous: Vec<TextFormat>,
}

/// Saved direct formats use offsets relative to their own text, including for formatting changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RevisionKind {
    Insertion,
    Deletion {
        text: String,
        formats: Vec<TextFormat>,
    },
    MoveFrom {
        text: String,
        formats: Vec<TextFormat>,
    },
    MoveTo,
    Formatting {
        previous: Vec<TextFormat>,
        /// The earlier format of the paragraph mark, when that changed as well.
        mark: Option<Format>,
    },
    /// The style and format of the whole paragraph. Its range is empty at the start.
    Paragraph {
        previous: Box<PriorParagraph>,
    },
}

impl RevisionKind {
    /// A change of format in text that no other change touches.
    pub fn formatting(previous: Vec<TextFormat>) -> Self {
        Self::Formatting {
            previous,
            mark: None,
        }
    }

    /// Text that this change took away from its place.
    pub fn removed_text(&self) -> Option<&str> {
        match self {
            Self::Deletion { text, .. } | Self::MoveFrom { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Insertions, removals, changes of format and moved text lie over each other.
    fn layer(&self) -> usize {
        match self {
            Self::Insertion => 0,
            Self::Deletion { .. } | Self::MoveFrom { .. } => 1,
            Self::Formatting { .. } | Self::Paragraph { .. } => 2,
            Self::MoveTo => 3,
        }
    }

    fn is_formatting(&self) -> bool {
        matches!(self, Self::Formatting { .. })
    }
}

impl Revision {
    /// A change of the paragraph mark alone stays at the end of the paragraph.
    fn only_mark(&self) -> bool {
        self.bytes.is_empty()
            && self.removed.is_empty()
            && matches!(self.kind, RevisionKind::Formatting { mark: Some(_), .. })
    }

    /// Entries are ordered by their start. What holds no text comes first.
    fn order(&self) -> (usize, bool) {
        (self.bytes.start, !self.bytes.is_empty())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewDecision {
    Accept,
    Reject,
}

fn paragraph(model: &Model, id: ObjectId) -> Result<&str, ModelError> {
    match model.object(id)? {
        Object::Paragraph(text) if model.slide_of(id)?.is_none() => Ok(text),
        _ => Err(ModelError::InvalidLocation),
    }
}

fn metadata(author: &str, time: Option<i64>) -> Result<(), ModelError> {
    if !crate::comments::valid_text(author)
        || time.is_some_and(|t| !(-62_135_596_800_000..=253_402_300_799_999).contains(&t))
    {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

/// Insertions do not overlap each other, and neither do removals or changes of format.
fn validate_ranges(text: &str, revisions: &[Revision]) -> Result<(), ModelError> {
    let (mut start, mut ends) = (0, [0; 4]);
    let mut edges = Vec::new();
    for revision in revisions {
        let bytes = &revision.bytes;
        let layer = revision.kind.layer();
        let end = &mut ends[layer];
        if bytes.start < start || bytes.start < *end || bytes.start > bytes.end {
            return Err(ModelError::InvalidLocation);
        }
        start = bytes.start;
        *end = bytes.end;
        if revision.end {
            if layer == 2 || bytes.end != text.len() {
                return Err(ModelError::InvalidLocation);
            }
            // Nothing of the same kind can stand behind the end.
            *end = usize::MAX;
        }
        edges.extend([bytes.start, bytes.end]);
    }
    edges.sort_unstable();
    let mut stops = boundaries(text).peekable();
    for at in edges {
        while stops.next_if(|&i| i < at).is_some() {}
        if stops.peek() != Some(&at) {
            return Err(ModelError::InvalidLocation);
        }
    }
    Ok(())
}

fn validate_removed(revision: &Revision, revisions: &[Revision]) -> Result<(), ModelError> {
    let formatting = revision.kind.is_formatting();
    let holds = formatting
        || matches!(
            revision.kind,
            RevisionKind::Insertion | RevisionKind::MoveTo
        );
    if !holds && !revision.removed.is_empty() {
        return Err(ModelError::InvalidLocation);
    }
    for part in &revision.removed {
        let text = revisions
            .iter()
            .filter(|r| r.id == part.revision)
            .find_map(|r| r.kind.removed_text())
            .and_then(|text| text.get(part.bytes.clone()))
            .filter(|text| !text.is_empty() && (formatting || part.previous.is_empty()))
            .ok_or(ModelError::InvalidLocation)?;
        validate_formats(text, &part.previous)?;
    }
    Ok(())
}

/// An entry that was found, in every paragraph that it reaches.
struct Found<'a> {
    first: &'a Revision,
    /// Whether the two places of a move were found, first the one it went to.
    moved: [bool; 2],
}

/// Checks the entries of paragraphs in the order of the document.
#[derive(Default)]
struct Entries<'a> {
    found: BTreeMap<RevisionId, Found<'a>>,
    /// The entries that reach the end of the paragraph before.
    above: [Option<RevisionId>; 4],
}

impl<'a> Entries<'a> {
    fn paragraph(&mut self, revisions: &'a [Revision]) -> Result<(), ModelError> {
        let mut above = std::mem::take(&mut self.above);
        for revision in revisions {
            let layer = revision.kind.layer();
            let goes_on = above.get_mut(layer).and_then(Option::take) == Some(revision.id);
            let moved = match &revision.kind {
                RevisionKind::MoveTo => Some(0),
                RevisionKind::MoveFrom { .. } => Some(1),
                _ => None,
            };
            let entry = match self.found.entry(revision.id) {
                btree_map::Entry::Vacant(slot) => slot.insert(Found {
                    first: revision,
                    moved: [false; 2],
                }),
                btree_map::Entry::Occupied(slot) => {
                    let entry = slot.into_mut();
                    let other_end =
                        moved.is_some_and(|side| !entry.moved[side] && entry.moved[1 - side]);
                    if !(goes_on || other_end)
                        || entry.first.author != revision.author
                        || entry.first.created_unix_ms != revision.created_unix_ms
                        || goes_on && moved.is_some_and(|side| !entry.moved[side])
                        || goes_on && moved.is_none() && entry.moved != [false; 2]
                    {
                        return Err(ModelError::InvalidLocation);
                    }
                    entry
                }
            };
            if let Some(side) = moved {
                entry.moved[side] = true;
            }
            if revision.end {
                self.above[layer] = Some(revision.id);
            }
        }
        Ok(())
    }

    fn finish(&self) -> Result<(), ModelError> {
        if self.found.values().any(|e| e.moved[0] != e.moved[1]) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }
}

fn validate(text: &str, revisions: &[Revision]) -> Result<(), ModelError> {
    validate_ranges(text, revisions)?;
    for revision in revisions {
        metadata(&revision.author, revision.created_unix_ms)?;
        validate_removed(revision, revisions)?;
        let selected = &text[revision.bytes.clone()];
        let valid = match &revision.kind {
            RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats } => {
                validate_formats(text, formats)?;
                selected.is_empty() && (revision.end || !text.is_empty())
            }
            RevisionKind::Paragraph { previous } => {
                previous.flow.validate()?;
                revision.bytes == (0..0)
            }
            RevisionKind::Formatting { previous, mark } => {
                validate_formats(selected, previous)?;
                !selected.is_empty() || !revision.removed.is_empty() || mark.is_some()
            }
            RevisionKind::Insertion => {
                !selected.is_empty() || !revision.removed.is_empty() || revision.end
            }
            RevisionKind::MoveTo => {
                !selected.is_empty() || !revision.removed.is_empty() || revision.end
            }
        };
        if !valid {
            return Err(ModelError::InvalidLocation);
        }
    }
    Entries::default().paragraph(revisions)
}

/// Moves that a paragraph was the destination of.
fn arrivals(revisions: &[Revision]) -> impl Iterator<Item = RevisionId> + '_ {
    let arrived = revisions.iter().filter(|r| r.kind == RevisionKind::MoveTo);
    arrived.map(|r| r.id)
}

impl Model {
    /// When nothing is left at the destination of a move, its source only holds removed text.
    pub(super) fn leave_moved(
        &mut self,
        before: &[Revision],
        id: ObjectId,
    ) -> Result<(), ModelError> {
        let now = self.revisions(id)?;
        let gone: Vec<_> = arrivals(before)
            .filter(|&key| arrivals(now).all(|other| other != key))
            .collect();
        if gone.is_empty() {
            return Ok(());
        }
        let left =
            |r: &Revision| matches!(r.kind, RevisionKind::MoveFrom { .. }) && gone.contains(&r.id);
        let all: Vec<_> = self.walk().collect();
        for id in all {
            if self.revisions(id)?.iter().any(left) {
                let mut sequence = track::sequence(self, id)?;
                gone.iter().for_each(|&key| sequence.leave(key));
                install(self, id, sequence.revisions()?)?;
            }
        }
        Ok(())
    }

    pub fn revisions(&self, id: ObjectId) -> Result<&[Revision], ModelError> {
        Ok(self.entry(id)?.revisions.as_deref().unwrap_or_default())
    }

    /// Changes of this paragraph that were accepted or rejected since it was read, in that order.
    pub fn decided_revisions(
        &self,
        id: ObjectId,
    ) -> Result<&[(RevisionId, ReviewDecision)], ModelError> {
        Ok(self.entry(id)?.decided.as_deref().unwrap_or_default())
    }

    /// Load one paragraph in document order. A move can end in a later loading batch.
    pub fn record_revisions(
        &mut self,
        id: ObjectId,
        revisions: Vec<Revision>,
    ) -> Result<(), ModelError> {
        if !self.revisions(id)?.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        install(self, id, revisions)?;
        self.follow_changes(id).map(drop)
    }

    /// Replaces the changes of a paragraph, for a new file that holds fewer kinds of them.
    pub fn replace_revisions(
        &mut self,
        id: ObjectId,
        revisions: Vec<Revision>,
    ) -> Result<(), ModelError> {
        install(self, id, revisions)
    }

    /// Adds the list that the paragraph was in before its format changed.
    pub fn record_prior_numbering(
        &mut self,
        id: ObjectId,
        numbering: Numbering,
    ) -> Result<(), ModelError> {
        let entry = self.objects.get_mut(&id);
        let entry = entry.ok_or(ModelError::MissingObject(id))?;
        let revisions = entry.revisions.as_mut().map(Arc::make_mut);
        let change = revisions
            .into_iter()
            .flatten()
            .find_map(|r| match &mut r.kind {
                RevisionKind::Paragraph { previous } => Some(previous),
                _ => None,
            });
        let flow = &mut change.ok_or(ModelError::InvalidLocation)?.flow;
        flow.numbering = Some(numbering);
        flow.validate()
    }

    /// A copy whose paragraphs have the style and format from before their open changes.
    /// None when there is no such change. Text and its formats stay as they are.
    pub fn with_earlier_paragraphs(&self) -> Result<Option<Self>, ModelError> {
        let mut earlier = None;
        for (&id, entry) in &self.objects {
            for revision in entry.revisions.iter().flat_map(|all| all.iter()) {
                let (paragraph, mark) = match &revision.kind {
                    RevisionKind::Paragraph { previous } => (Some(previous), None),
                    RevisionKind::Formatting {
                        mark: Some(mark), ..
                    } => (None, Some(mark)),
                    _ => continue,
                };
                let model = earlier.get_or_insert_with(|| self.fork());
                let mut props = model.paragraph_properties(id)?.clone();
                if let Some(previous) = paragraph {
                    model.set_style(id, previous.style)?;
                    model.set_paragraph_format(id, previous.format)?;
                    props.flow = previous.flow.clone();
                }
                if let Some(mark) = mark {
                    props.mark = mark.clone();
                }
                model.set_paragraph_properties(id, props)?;
            }
        }
        Ok(earlier)
    }

    pub fn validate_revisions(&self) -> Result<(), ModelError> {
        let mut count = 0;
        for entry in self.objects.values() {
            let Some(revisions) = &entry.revisions else {
                continue;
            };
            let Object::Paragraph(text) = entry.object.as_ref() else {
                return Err(ModelError::InvalidLocation);
            };
            if entry.slide.is_some() {
                return Err(ModelError::InvalidLocation);
            }
            validate(text, revisions)?;
            count += 1;
        }
        if count == 0 {
            return Ok(());
        }
        let mut entries = Entries::default();
        let frames = self.boxes();
        let boxes = frames
            .iter()
            .map(|&id| self.walk_blocks(self.box_blocks(id)));
        for story in std::iter::once(self.walk_text()).chain(boxes) {
            entries.above = [None; 4];
            for id in story {
                let entry = self.entry(id)?;
                match (entry.object.as_ref(), entry.revisions.as_deref()) {
                    (Object::Paragraph(_), Some(revisions)) => {
                        entries.paragraph(revisions)?;
                        count -= 1;
                    }
                    // A picture stands in the text that it is anchored in.
                    _ if entry.picture_anchor.is_some() => {}
                    _ => entries.above = [None; 4],
                }
            }
        }
        if count > 0 {
            return Err(ModelError::InvalidLocation);
        }
        entries.finish()
    }
}

impl Model {
    /// Sets the changes of a paragraph without looking at those around it.
    pub(crate) fn record_changes(
        &mut self,
        id: ObjectId,
        revisions: Vec<Revision>,
    ) -> Result<(), ModelError> {
        install(self, id, revisions)
    }

    /// The changes of both parts when a paragraph is divided in whole runs. Everything that belongs
    /// to its end and to its own format goes with the rear part.
    pub(crate) fn cut_changes(
        &self,
        id: ObjectId,
        (end, start): (usize, usize),
        renamed: &[(RevisionId, RevisionId)],
    ) -> Result<(Vec<Revision>, Vec<Revision>), ModelError> {
        if self.revisions(id)?.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let whole = track::sequence(self, id)?;
        let (mut front, mut rear) = (whole.clone(), whole);
        front.keep_front(end, end > start)?;
        rear.keep_rear(start)?;
        let front = front.revisions()?;
        let mut rear = rear.revisions()?;
        for revision in &mut rear {
            let new = renamed.iter().find(|(old, _)| *old == revision.id);
            let old = revision.id;
            let new = match new {
                Some((_, new)) => *new,
                None if front.iter().any(|r| r.id == old) => RevisionId::new()?,
                None => continue,
            };
            revision.id = new;
        }
        Ok((front, rear))
    }
}

fn install(model: &mut Model, id: ObjectId, revisions: Vec<Revision>) -> Result<(), ModelError> {
    validate(paragraph(model, id)?, &revisions)?;
    model
        .objects
        .get_mut(&id)
        .ok_or(ModelError::MissingObject(id))?
        .revisions = (!revisions.is_empty()).then(|| revisions.into());
    Ok(())
}

pub(super) fn check_structure(entry: &Entry) -> Result<(), ModelError> {
    if entry.revisions.is_some() {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

fn overlaps(left: &Range<usize>, right: &Range<usize>) -> bool {
    left.start < right.end && right.start < left.end
}

pub(super) fn rebase(
    old: &Option<Arc<[Revision]>>,
    before: &str,
    after: &str,
    edits: &[(Range<usize>, &str)],
) -> Result<Option<Arc<[Revision]>>, ModelError> {
    let Some(old) = old else { return Ok(None) };
    let mut sequence = sequence::Sequence::new(before, &[], old);
    // From the last edit to the first, so that the places of the others stay right.
    for (range, text) in edits.iter().rev() {
        if &before[range.clone()] != *text {
            sequence.edit(range, text)?;
        }
    }
    let result = sequence.revisions()?;
    validate_ranges(after, &result)?;
    Ok((!result.is_empty()).then(|| {
        if result == **old {
            Arc::clone(old)
        } else {
            result.into()
        }
    }))
}
