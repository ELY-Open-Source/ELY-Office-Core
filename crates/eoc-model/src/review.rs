mod decision;
mod track;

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

/// The part of a format change that lies in text which another change removed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RemovedFormat {
    /// The deletion or move that holds the text.
    pub revision: RevisionId,
    /// UTF-8 range in the removed text.
    pub bytes: Range<usize>,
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
    /// Can overlap the other kinds. Its range is empty when it covers no text of the final paragraph.
    Formatting {
        previous: Vec<TextFormat>,
        removed: Vec<RemovedFormat>,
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
            removed: Vec::new(),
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

    fn is_formatting(&self) -> bool {
        matches!(self, Self::Formatting { .. })
    }
}

impl Revision {
    /// A change of the paragraph mark alone stays at the end of the paragraph.
    fn only_mark(&self) -> bool {
        self.bytes.is_empty()
            && matches!(&self.kind, RevisionKind::Formatting { removed, mark: Some(_), .. } if removed.is_empty())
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

/// Changes of text do not overlap each other, and neither do changes of format.
fn validate_ranges(text: &str, revisions: &[Revision]) -> Result<(), ModelError> {
    let (mut start, mut text_end, mut format_end) = (0, 0, 0);
    let mut edges = Vec::new();
    for revision in revisions {
        let bytes = &revision.bytes;
        let end = if revision.kind.is_formatting() {
            &mut format_end
        } else {
            &mut text_end
        };
        if bytes.start < start || bytes.start < *end || bytes.start > bytes.end {
            return Err(ModelError::InvalidLocation);
        }
        start = bytes.start;
        *end = bytes.end;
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

fn validate_removed(part: &RemovedFormat, revisions: &[Revision]) -> Result<(), ModelError> {
    let text = revisions
        .iter()
        .filter(|r| r.id == part.revision)
        .find_map(|r| r.kind.removed_text())
        .and_then(|text| text.get(part.bytes.clone()))
        .filter(|text| !text.is_empty())
        .ok_or(ModelError::InvalidLocation)?;
    validate_formats(text, &part.previous)
}

// A present value is one unmatched move endpoint. None means the ID is already complete.
type Moves<'a> = BTreeMap<RevisionId, Option<(&'a Revision, &'a str)>>;

fn validate<'a>(
    text: &'a str,
    revisions: &'a [Revision],
    ids: &mut Moves<'a>,
) -> Result<(), ModelError> {
    validate_ranges(text, revisions)?;
    for revision in revisions {
        metadata(&revision.author, revision.created_unix_ms)?;
        let selected = &text[revision.bytes.clone()];
        let endpoint = match &revision.kind {
            RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats } => {
                if !selected.is_empty() || text.is_empty() {
                    return Err(ModelError::InvalidLocation);
                }
                validate_formats(text, formats)?;
                matches!(revision.kind, RevisionKind::MoveFrom { .. }).then_some(text.as_str())
            }
            RevisionKind::Paragraph { previous } => {
                previous.flow.validate()?;
                if revision.bytes != (0..0) {
                    return Err(ModelError::InvalidLocation);
                }
                None
            }
            RevisionKind::Formatting {
                previous,
                removed,
                mark,
            } => {
                if selected.is_empty() && removed.is_empty() && mark.is_none() {
                    return Err(ModelError::InvalidLocation);
                }
                validate_formats(selected, previous)?;
                for part in removed {
                    validate_removed(part, revisions)?;
                }
                None
            }
            _ if selected.is_empty() => return Err(ModelError::InvalidLocation),
            RevisionKind::Insertion => None,
            RevisionKind::MoveTo => Some(selected),
        };
        match ids.entry(revision.id) {
            btree_map::Entry::Vacant(slot) => {
                slot.insert(endpoint.map(|value| (revision, value)));
            }
            btree_map::Entry::Occupied(mut slot) => {
                let Some((other, value)) = slot.get_mut().take() else {
                    return Err(ModelError::InvalidLocation);
                };
                if endpoint != Some(value)
                    || matches!(other.kind, RevisionKind::MoveTo)
                        == matches!(revision.kind, RevisionKind::MoveTo)
                    || other.author != revision.author
                    || other.created_unix_ms != revision.created_unix_ms
                {
                    return Err(ModelError::InvalidLocation);
                }
            }
        }
    }
    Ok(())
}

impl Model {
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
        let mut ids = Moves::new();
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
            validate(text, revisions, &mut ids)?;
        }
        if ids.values().any(Option::is_some) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }
}

fn install(model: &mut Model, id: ObjectId, revisions: Vec<Revision>) -> Result<(), ModelError> {
    validate(paragraph(model, id)?, &revisions, &mut Moves::new())?;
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

pub(super) fn check_format(
    old: &Option<Arc<[Revision]>>,
    bytes: &Range<usize>,
) -> Result<(), ModelError> {
    if let Some(revisions) = old
        && revisions.iter().any(|r| overlaps(bytes, &r.bytes))
    {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

pub(super) fn rebase(
    old: &Option<Arc<[Revision]>>,
    before: &str,
    after: &str,
    edits: &[(Range<usize>, &str)],
) -> Result<Option<Arc<[Revision]>>, ModelError> {
    let Some(old) = old else { return Ok(None) };
    let mut result = Arc::clone(old);
    for formatting in [false, true] {
        let mut changes = edits
            .iter()
            .filter(|(r, s)| &before[r.clone()] != *s)
            .peekable();
        let mut removed = 0;
        let mut inserted = 0;
        for (index, revision) in old.iter().enumerate() {
            if revision.kind.is_formatting() != formatting {
                continue;
            }
            if revision.only_mark() {
                if before.len() != after.len() {
                    Arc::make_mut(&mut result)[index].bytes = after.len()..after.len();
                }
                continue;
            }
            let bytes = &revision.bytes;
            // Text inserted at a deletion stop follows it and precedes the next visible revision.
            while let Some((range, text)) = changes.next_if(|(r, _)| {
                r.end < bytes.start || r.end == bytes.start && (!r.is_empty() || !bytes.is_empty())
            }) {
                removed += range.len();
                inserted += text.len();
            }
            if changes.peek().is_some_and(|(r, _)| overlaps(r, bytes)) {
                return Err(ModelError::InvalidLocation);
            }
            if removed != inserted {
                Arc::make_mut(&mut result)[index].bytes =
                    bytes.start - removed + inserted..bytes.end - removed + inserted;
            }
        }
    }
    validate_ranges(after, &result)?;
    Ok(Some(result))
}
