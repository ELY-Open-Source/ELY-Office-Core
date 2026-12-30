use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    Document, EditTarget, FieldCode, Model, ModelError, ObjectId, ReferenceKind, Snapshot,
    TextReference,
};

use super::{FieldId, ReferenceError};

pub(super) type Replacements = BTreeMap<FieldId, Vec<(Range<usize>, String)>>;

struct Change {
    field: FieldId,
    old: Range<usize>,
    end: usize,
}

struct ParagraphEdit {
    paragraph: ObjectId,
    text: Vec<(Range<usize>, String)>,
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
    let mut changes = Vec::new();
    let mut binding = false;
    let mut removed = 0;
    let mut inserted = 0usize;
    for (index, reference) in references.iter_mut().enumerate() {
        let ReferenceKind::Field(body) = &mut reference.kind else {
            continue;
        };
        let field = FieldId { paragraph, index };
        let start = reference.bytes.start - removed + inserted;
        if let Some(edits) = pending.remove(&field) {
            if matches!(body.code(), Some(FieldCode::Merge(_))) {
                binding = true;
            }
            body.dirty = false;
            for (old, value) in edits {
                if before[old.clone()] == value {
                    continue;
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
        reference.bytes = start..reference.bytes.end - removed + inserted;
    }
    for (index, reference) in references.iter_mut().enumerate() {
        if matches!(reference.kind, ReferenceKind::Field(_)) {
            continue;
        }
        let old = &reference.bytes;
        let start = boundary(&changes, old.start, index, true)?;
        let end = boundary(&changes, old.end, index, old.is_empty())?;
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
    if binding {
        references.retain(|r| {
            !matches!(&r.kind, ReferenceKind::Field(field)
            if matches!(field.code(), Some(FieldCode::Merge(_))))
        });
    }
    references.sort_by_key(|reference| reference.bytes.start);
    Ok(ParagraphEdit {
        paragraph,
        text,
        references,
    })
}

pub(super) fn apply(
    document: &Document,
    snapshot: &Snapshot,
    mut pending: Replacements,
) -> Result<Snapshot, ReferenceError> {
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
    if prepared.is_empty() {
        return Ok(document.checked_snapshot(snapshot.version())?);
    }
    Ok(document.edit(snapshot.version(), |tx| {
        for edit in prepared {
            let id = edit.paragraph;
            if !edit.text.is_empty() {
                let ranges: Vec<_> = edit
                    .text
                    .iter()
                    .map(|(r, v)| (r.clone(), v.as_str()))
                    .collect();
                tx.replace_utf8(EditTarget::Object(id), &ranges)?;
            }
            let mut properties = tx.model().paragraph_properties(id)?.clone();
            properties.references = edit.references;
            tx.set_paragraph_properties(id, properties)?;
        }
        Ok(())
    })?)
}
