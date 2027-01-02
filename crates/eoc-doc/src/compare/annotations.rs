use std::collections::{BTreeMap, HashMap};
use std::mem::discriminant;

use eoc_model::{
    CellAddress, Comment, CommentId, CommentTarget, CommentThread, EditTarget, Model, ModelError,
    ObjectId, RemovedPart, Revision, RevisionKind, Snapshot,
};

use super::{Difference, DifferenceKind, DifferenceSite, objects::same_style};

fn revision(site: &DifferenceSite, mark: &Revision) -> DifferenceSite {
    let mut site = site.at(mark.bytes.clone());
    site.revision = Some(mark.id);
    site
}

/// The removals have other ids in another document.
fn same_removed(left: &[RemovedPart], right: &[RemovedPart]) -> bool {
    let part = |part: &RemovedPart| (part.bytes.clone(), part.previous.clone());
    left.iter().map(part).eq(right.iter().map(part))
}

/// Styles have other numbers in another document.
fn same_kind(
    left: &Model,
    a: &RevisionKind,
    right: &Model,
    b: &RevisionKind,
) -> Result<bool, ModelError> {
    let (RevisionKind::Paragraph { previous: a }, RevisionKind::Paragraph { previous: b }) = (a, b)
    else {
        return Ok(a == b);
    };
    Ok(a.format == b.format && a.flow == b.flow && same_style(left, right, a.style, b.style)?)
}

pub(super) fn revisions(
    before: &Snapshot,
    after: &Snapshot,
    old: &DifferenceSite,
    new: &DifferenceSite,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let left = before.model().revisions(old.target.object())?;
    let right = after.model().revisions(new.target.object())?;
    if left.is_empty() && right.is_empty() {
        return Ok(());
    }
    let shared = old.version.document == new.version.document;
    let key = |index, mark: &Revision| {
        (
            shared.then_some(mark.id),
            (!shared).then_some(index),
            discriminant(&mark.kind),
        )
    };
    let mut by_key: HashMap<_, _> = right
        .iter()
        .enumerate()
        .map(|(i, r)| (key(i, r), r))
        .collect();
    for (i, a) in left.iter().enumerate() {
        let matched = by_key.remove(&key(i, a));
        if let Some(b) = matched
            && a.bytes == b.bytes
            && a.end == b.end
            && same_removed(&a.removed, &b.removed)
            && a.author == b.author
            && a.created_unix_ms == b.created_unix_ms
            && same_kind(before.model(), &a.kind, after.model(), &b.kind)?
        {
            continue;
        }
        result.push(Difference {
            kind: DifferenceKind::Revision,
            before: Some(revision(old, a)),
            after: matched.map(|b| revision(new, b)),
        });
    }
    for (i, b) in right.iter().enumerate() {
        if by_key.contains_key(&key(i, b)) {
            result.push(Difference {
                kind: DifferenceKind::Revision,
                before: None,
                after: Some(revision(new, b)),
            });
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Anchor {
    Id(CommentId),
    Text(ObjectId, usize, usize),
    Cell(CellAddress),
}

type Note<'a> = (CommentId, &'a Comment, &'a CommentThread);

fn groups<'a>(
    snapshot: &'a Snapshot,
    shared: bool,
    mapped: Option<&HashMap<ObjectId, ObjectId>>,
) -> Result<BTreeMap<Anchor, Vec<Note<'a>>>, ModelError> {
    let translate = |id| mapped.and_then(|m| m.get(&id)).copied().unwrap_or(id);
    let mut notes: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for (id, comment) in snapshot.model().comments() {
        let key = if shared {
            Anchor::Id(id)
        } else {
            match &comment.target {
                CommentTarget::Text { paragraph, bytes } => {
                    Anchor::Text(translate(*paragraph), bytes.start, bytes.end)
                }
                CommentTarget::Cell(cell) => Anchor::Cell(CellAddress {
                    table: translate(cell.table),
                    ..*cell
                }),
                CommentTarget::Slide { .. } => return Err(ModelError::InvalidLocation),
            }
        };
        notes
            .entry(key)
            .or_default()
            .push((id, comment, snapshot.model().comment_thread(id)?));
    }
    for group in notes.values_mut() {
        group.sort_by(|a, b| {
            (&a.1.author, a.1.created_unix_ms, &a.1.text, a.2).cmp(&(
                &b.1.author,
                b.1.created_unix_ms,
                &b.1.text,
                b.2,
            ))
        });
    }
    Ok(notes)
}

fn site(snapshot: &Snapshot, (id, comment, _): Note<'_>) -> Result<DifferenceSite, ModelError> {
    let mut site = match &comment.target {
        CommentTarget::Text { paragraph, bytes } => {
            DifferenceSite::object(snapshot, *paragraph).at(bytes.clone())
        }
        CommentTarget::Cell(cell) => DifferenceSite {
            target: EditTarget::Cell(*cell),
            ..DifferenceSite::object(snapshot, cell.table)
        },
        CommentTarget::Slide { .. } => return Err(ModelError::InvalidLocation),
    };
    site.comment = Some(id);
    Ok(site)
}

pub(super) fn comments(
    before: &Snapshot,
    after: &Snapshot,
    mapped: &HashMap<ObjectId, ObjectId>,
    result: &mut Vec<Difference>,
) -> Result<(), ModelError> {
    let shared = before.version().document == after.version().document;
    let left = groups(before, shared, Some(mapped))?;
    let mut right = groups(after, shared, None)?;
    for (anchor, old) in left {
        let new = right.remove(&anchor).unwrap_or_default();
        for i in 0..old.len().max(new.len()) {
            if let (Some((_, a, x)), Some((_, b, y))) = (old.get(i), new.get(i))
                && (!shared || a.target == b.target)
                && a.author == b.author
                && a.created_unix_ms == b.created_unix_ms
                && a.text == b.text
                && x == y
            {
                continue;
            }
            result.push(Difference {
                kind: DifferenceKind::Comment,
                before: old.get(i).map(|&note| site(before, note)).transpose()?,
                after: new.get(i).map(|&note| site(after, note)).transpose()?,
            });
        }
    }
    for note in right.into_values().flatten() {
        result.push(Difference {
            kind: DifferenceKind::Comment,
            before: None,
            after: Some(site(after, note)?),
        });
    }
    Ok(())
}
