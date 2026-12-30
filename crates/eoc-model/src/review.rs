mod decision;
mod track;

use std::collections::{BTreeMap, btree_map};
use std::ops::Range;
use std::sync::Arc;

use crate::{
    Entry, Model, ModelError, NEXT_ID, Object, ObjectId, TextFormat, allocate,
    document::text::boundaries,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub struct RevisionId(u64);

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
    },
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

fn validate_formats(text: &str, formats: &[TextFormat]) -> Result<(), ModelError> {
    let mut end = 0;
    for run in formats {
        if run.bytes.start < end
            || run.bytes.is_empty()
            || text.get(run.bytes.clone()).is_none()
            || run
                .format
                .font_family
                .as_ref()
                .is_some_and(|name| name.trim().is_empty())
        {
            return Err(ModelError::InvalidLocation);
        }
        end = run.bytes.end;
    }
    Ok(())
}

fn metadata(author: &str, time: Option<i64>) -> Result<(), ModelError> {
    if !crate::comments::valid_text(author)
        || time.is_some_and(|t| !(-62_135_596_800_000..=253_402_300_799_999).contains(&t))
    {
        return Err(ModelError::InvalidLocation);
    }
    Ok(())
}

fn validate_ranges(text: &str, revisions: &[Revision]) -> Result<(), ModelError> {
    let mut stops = boundaries(text).peekable();
    let mut end = 0;
    for revision in revisions {
        let bytes = &revision.bytes;
        if bytes.start < end || bytes.start > bytes.end {
            return Err(ModelError::InvalidLocation);
        }
        for at in [bytes.start, bytes.end] {
            while stops.next_if(|&i| i < at).is_some() {}
            if stops.peek() != Some(&at) {
                return Err(ModelError::InvalidLocation);
            }
        }
        end = bytes.end;
    }
    Ok(())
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
            _ if selected.is_empty() => return Err(ModelError::InvalidLocation),
            RevisionKind::Formatting { previous } => {
                validate_formats(selected, previous)?;
                None
            }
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
    if let Some(revisions) = old {
        let first = revisions.partition_point(|r| r.bytes.end <= bytes.start);
        if revisions
            .get(first)
            .is_some_and(|r| overlaps(bytes, &r.bytes))
        {
            return Err(ModelError::InvalidLocation);
        }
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
    let mut changes = edits
        .iter()
        .filter(|(r, s)| &before[r.clone()] != *s)
        .peekable();
    let mut removed = 0;
    let mut inserted = 0;
    for (index, revision) in old.iter().enumerate() {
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
    validate_ranges(after, &result)?;
    Ok(Some(result))
}
