use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    Document, EditTarget, FieldCode, Model, ModelError, ObjectId, ReferenceKind, Snapshot,
    TextReference, Transaction,
};

use super::{FieldId, ReferenceError};

pub(super) use super::listing::ListEdit;

pub(super) type Replacements = BTreeMap<FieldId, Replacement>;

pub(super) struct Pending {
    pub fields: Replacements,
    pub lists: Vec<ListEdit>,
}

impl From<Replacements> for Pending {
    fn from(fields: Replacements) -> Self {
        Self {
            fields,
            lists: Vec::new(),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Plan {
    pub paragraphs: Vec<ParagraphEdit>,
    pub lists: Vec<ListEdit>,
}

#[derive(Default)]
pub(super) struct Replacement {
    pub edits: Vec<(Range<usize>, String)>,
    pub contents: Option<Contents>,
}

#[derive(Default)]
pub(super) struct Contents {
    pub removed: BTreeSet<usize>,
    pub added: Vec<TextReference>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.paragraphs.is_empty() && self.lists.is_empty()
    }
}

struct Change {
    field: FieldId,
    old: Range<usize>,
    end: usize,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ParagraphEdit {
    pub paragraph: ObjectId,
    pub text: Vec<(Range<usize>, String)>,
    pub relocated: BTreeMap<usize, usize>,
    references: Vec<TextReference>,
}

fn boundary(
    changes: &[Change],
    at: usize,
    index: usize,
    follow_insertion: bool,
) -> Result<usize, ReferenceError> {
    let next = changes.partition_point(|c| {
        c.old.end < at
            || (c.old.end == at
                && (!c.old.is_empty() || (follow_insertion && c.field.index < index)))
    });
    if let Some(c) = changes.get(next)
        && c.old.start < at
    {
        return Err(ReferenceError::Overlap {
            field: c.field,
            reference: index,
        });
    }
    if next == 0 {
        return Ok(at);
    }
    let previous = &changes[next - 1];
    Ok(previous.end + (at - previous.old.end))
}

fn prepare(
    model: &Model,
    paragraph: ObjectId,
    pending: &mut Replacements,
) -> Result<ParagraphEdit, ReferenceError> {
    let before = EditTarget::Object(paragraph).text(model)?;
    let mut references = model.paragraph_properties(paragraph)?.references.clone();
    let mut text: Vec<(Range<usize>, String)> = Vec::new();
    let mut changes: Vec<Change> = Vec::new();
    let mut binding = false;
    let mut removed_refs = BTreeSet::new();
    let mut added_refs = Vec::new();
    let mut removed = 0;
    let mut inserted = 0usize;
    for (index, reference) in references.iter_mut().enumerate() {
        let ReferenceKind::Field(body) = &mut reference.kind else {
            continue;
        };
        let field = FieldId { paragraph, index };
        if let Some(replacement) = pending.remove(&field) {
            if let Some(contents) = replacement.contents {
                let at = boundary(&changes, reference.bytes.start, index, true)?;
                removed_refs.extend(contents.removed);
                for mut item in contents.added {
                    item.bytes = at + item.bytes.start..at + item.bytes.end;
                    added_refs.push(item);
                }
            }
            if matches!(body.code(), Some(FieldCode::Merge(_))) {
                binding = true;
            }
            body.dirty = false;
            for (old, value) in replacement.edits {
                if before[old.clone()] == value {
                    continue;
                }
                if let Some(previous) = changes.last()
                    && previous.old.end > old.start
                {
                    if previous.old == old && text.last().is_some_and(|(_, v)| v == &value) {
                        continue;
                    }
                    return Err(ReferenceError::Overlap {
                        field: previous.field,
                        reference: index,
                    });
                }
                removed += old.len();
                inserted = inserted
                    .checked_add(value.len())
                    .ok_or(ModelError::ResourceLimit)?;
                let end = (old.end - removed)
                    .checked_add(inserted)
                    .ok_or(ModelError::ResourceLimit)?;
                changes.push(Change {
                    field,
                    old: old.clone(),
                    end,
                });
                // Empty fields can precede another result at exactly the same byte.
                if let Some((last, combined)) = text.last_mut()
                    && last.start == old.start
                {
                    combined
                        .try_reserve(value.len())
                        .map_err(|_| ModelError::ResourceLimit)?;
                    combined.push_str(&value);
                    last.end = old.end;
                } else {
                    text.push((old, value));
                }
            }
        }
    }
    for (index, reference) in references.iter_mut().enumerate() {
        if removed_refs.contains(&index) {
            continue;
        }
        let old = &reference.bytes;
        let start = boundary(&changes, old.start, index, true)?;
        let own = usize::from(matches!(reference.kind, ReferenceKind::Field(_)));
        let end = boundary(&changes, old.end, index + own, old.is_empty())?;
        if start == end && matches!(reference.kind, ReferenceKind::Hyperlink(_)) {
            let change = changes
                .iter()
                .find(|c| c.old.start >= old.start)
                .ok_or(ModelError::InvalidLocation)?;
            return Err(ReferenceError::Overlap {
                field: change.field,
                reference: index,
            });
        }
        reference.bytes = start..end;
    }
    let mut ordered: Vec<_> = references
        .into_iter()
        .enumerate()
        .filter(|(i, r)| {
            !removed_refs.contains(i)
                && !(binding
                    && matches!(&r.kind,
            ReferenceKind::Field(field) if matches!(field.code(),Some(FieldCode::Merge(_)))))
        })
        .map(|(id, reference)| (Some(id), reference))
        .chain(added_refs.into_iter().map(|entry| (None, entry)))
        .collect();
    ordered.sort_by_key(|(_, reference)| reference.bytes.start);
    let mut relocated = BTreeMap::new();
    let references = ordered
        .into_iter()
        .enumerate()
        .map(|(to, (from, reference))| {
            if let Some(from) = from
                && matches!(reference.kind, ReferenceKind::Field(_))
            {
                relocated.insert(from, to);
            }
            reference
        })
        .collect();
    Ok(ParagraphEdit {
        paragraph,
        text,
        relocated,
        references,
    })
}

pub(super) fn plan(
    snapshot: &Snapshot,
    Pending {
        fields: mut pending,
        lists,
    }: Pending,
) -> Result<Plan, ReferenceError> {
    let paragraphs: BTreeSet<_> = pending.keys().map(|id| id.paragraph).collect();
    let mut prepared = Vec::new();
    for id in paragraphs {
        let edit = prepare(snapshot.model(), id, &mut pending)?;
        if !edit.text.is_empty()
            || edit.references != snapshot.model().paragraph_properties(id)?.references
        {
            prepared.push(edit);
        }
    }
    if let Some((&id, _)) = pending.first_key_value() {
        return Err(ReferenceError::InvalidField(id));
    }
    for list in &lists {
        if list
            .paragraphs()
            .any(|id| prepared.iter().any(|edit| edit.paragraph == id))
        {
            return Err(ReferenceError::Overlap {
                field: list.field,
                reference: list.field.index,
            });
        }
    }
    Ok(Plan {
        paragraphs: prepared,
        lists,
    })
}

pub(super) fn write(
    tx: &mut Transaction<'_>,
    plan: &Plan,
    made: &BTreeMap<ObjectId, ObjectId>,
) -> Result<Vec<ObjectId>, ModelError> {
    for edit in &plan.paragraphs {
        let id = made.get(&edit.paragraph).copied().unwrap_or(edit.paragraph);
        if !edit.text.is_empty() {
            let ranges: Vec<_> = edit
                .text
                .iter()
                .map(|(r, v)| (r.clone(), v.as_str()))
                .collect();
            tx.replace_utf8(EditTarget::Object(id), &ranges)?;
        }
        let mut properties = tx.model().paragraph_properties(id)?.clone();
        properties.references.clone_from(&edit.references);
        tx.set_paragraph_properties(id, properties)?;
    }
    let mut created = Vec::new();
    for list in &plan.lists {
        list.write(tx, made, &mut created)?;
    }
    Ok(created)
}

pub(super) fn apply(
    document: &Document,
    snapshot: &Snapshot,
    pending: Pending,
) -> Result<Snapshot, ReferenceError> {
    let prepared = plan(snapshot, pending)?;
    if prepared.is_empty() {
        return Ok(document.checked_snapshot(snapshot.version())?);
    }
    Ok(document.edit_generated(snapshot.version(), |tx| {
        write(tx, &prepared, &BTreeMap::new()).map(drop)
    })?)
}
