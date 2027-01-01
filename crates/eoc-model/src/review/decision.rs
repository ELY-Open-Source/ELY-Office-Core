use std::collections::HashSet;
use std::ops::Range;

use crate::{
    Document, EditTarget, ModelError, ObjectId, ReferenceKind, Snapshot, TextFormat, Transaction,
    Version,
};

use super::track::{copy_formats, patched, restore_formats};
use super::{ReviewDecision, Revision, RevisionId, RevisionKind, install};

// Several removals followed by an insertion may occupy the same final-text stop.
fn splice(
    changes: &mut Vec<(Range<usize>, String)>,
    bytes: &Range<usize>,
    replacement: &str,
) -> Result<(), ModelError> {
    if changes
        .last()
        .is_none_or(|(range, _)| range.start != bytes.start)
    {
        changes.push((bytes.clone(), String::new()));
    }
    let (range, value) = changes.last_mut().ok_or(ModelError::InternalError)?;
    range.end = bytes.end;
    value
        .try_reserve(replacement.len())
        .map_err(|_| ModelError::ResourceLimit)?;
    value.push_str(replacement);
    Ok(())
}

/// What became of one change of text, in the paragraph before and after the decision.
struct Step {
    id: RevisionId,
    old: Range<usize>,
    new: Range<usize>,
    /// Still waiting for a decision.
    open: bool,
}

/// The new place of a byte. Text that came back at this byte counts when `after` is set.
fn moved(steps: &[Step], at: usize, after: bool) -> usize {
    let (mut removed, mut inserted) = (0, 0);
    for step in steps {
        let (old, new) = (&step.old, &step.new);
        let passed = if old.is_empty() {
            old.start < at || after && old.start == at
        } else {
            old.end <= at
        };
        if passed {
            removed += old.len();
            inserted += new.len();
        } else if old.start < at && new.is_empty() {
            return new.start;
        } else {
            break;
        }
    }
    at - removed + inserted
}

/// A change of format that stays open while changes of text under it were decided.
fn carried(revision: &Revision, steps: &[Step], len: usize) -> Option<Revision> {
    let RevisionKind::Formatting {
        previous,
        removed,
        mark,
    } = &revision.kind
    else {
        return Some(revision.clone());
    };
    let old = &revision.bytes;
    let part = |step: &Step| removed.iter().find(|part| part.revision == step.id);
    let back = |at: usize| {
        steps
            .iter()
            .filter(move |s| !s.open && !s.new.is_empty() && s.old == (at..at))
            .filter_map(|s| part(s).map(|p| s.new.start + p.bytes.start..s.new.start + p.bytes.end))
    };
    let kept: Vec<_> = removed
        .iter()
        .filter(|part| steps.iter().any(|s| s.open && s.id == part.revision))
        .cloned()
        .collect();
    let start = match back(old.start).next() {
        Some(bytes) => bytes.start,
        None if !old.is_empty() => moved(steps, old.start, true),
        None => match steps
            .iter()
            .find(|s| s.open && s.old.is_empty() && part(s).is_some())
        {
            Some(step) => step.new.start,
            None if mark.is_some() => len,
            None => return None,
        },
    };
    let end = match back(old.end).next_back() {
        Some(bytes) => bytes.end,
        None if old.is_empty() => start,
        None => moved(steps, old.end, false).max(start),
    };
    let mut formats = Vec::new();
    let mut cursor = old.start;
    let visible = |from: usize, to: usize, formats: &mut Vec<TextFormat>| {
        if from < to {
            let source = from - old.start..to - old.start;
            copy_formats(formats, previous, source, moved(steps, from, true) - start);
        }
    };
    for step in steps {
        if step.old.end < old.start || step.old.start > old.end {
            continue;
        }
        if step.old.is_empty() {
            let Some(part) = part(step).filter(|_| !step.open && !step.new.is_empty()) else {
                continue;
            };
            visible(cursor, step.old.start, &mut formats);
            cursor = step.old.start;
            let at = step.new.start + part.bytes.start - start;
            copy_formats(&mut formats, &part.previous, 0..part.bytes.len(), at);
        } else if step.new.is_empty() {
            visible(cursor, step.old.start, &mut formats);
            cursor = cursor.max(step.old.end.min(old.end));
        }
    }
    visible(cursor, old.end, &mut formats);
    if start == end && kept.is_empty() && mark.is_none() {
        return None;
    }
    let bytes = if start == end && kept.is_empty() {
        len..len
    } else {
        start..end
    };
    Some(Revision {
        bytes,
        kind: RevisionKind::Formatting {
            previous: formats,
            removed: kept,
            mark: mark.clone(),
        },
        ..revision.clone()
    })
}

/// Decides changes of format, which do not move any text. The others keep waiting.
fn decide_formats(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    chosen: &[Revision],
    decision: ReviewDecision,
    rest: &mut [Revision],
) -> Result<(), ModelError> {
    if decision == ReviewDecision::Accept {
        return Ok(());
    }
    let mut patches: Vec<(Range<usize>, &[TextFormat])> = Vec::new();
    let (mut paragraph, mut mark) = (None, None);
    for revision in chosen {
        match &revision.kind {
            RevisionKind::Formatting {
                previous,
                removed,
                mark: prior,
            } => {
                if !revision.bytes.is_empty() {
                    patches.push((revision.bytes.clone(), previous));
                }
                mark = prior.as_ref().or(mark);
                for part in removed {
                    let holder = rest
                        .iter_mut()
                        .find(|r| r.id == part.revision && r.kind.removed_text().is_some());
                    if let Some(
                        RevisionKind::Deletion { text, formats }
                        | RevisionKind::MoveFrom { text, formats },
                    ) = holder.map(|r| &mut r.kind)
                    {
                        let patch = [(part.bytes.clone(), part.previous.as_slice())];
                        *formats = patched(formats, text.len(), &patch)?;
                    }
                }
            }
            RevisionKind::Paragraph { previous } => paragraph = Some(previous),
            _ => return Err(ModelError::InternalError),
        }
    }
    restore_formats(tx, id, &patches)?;
    if let Some(previous) = paragraph {
        tx.set_style(id, previous.style)?;
        tx.set_paragraph_format(id, previous.format)?;
    }
    if paragraph.is_some() || mark.is_some() {
        let mut props = tx.model().paragraph_properties(id)?.clone();
        if let Some(previous) = paragraph {
            props.flow = previous.flow.clone();
        }
        if let Some(previous) = mark {
            props.mark = previous.clone();
        }
        tx.set_paragraph_properties(id, props)?;
    }
    Ok(())
}

fn decide_paragraph(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    selected: Option<&HashSet<RevisionId>>,
    decision: ReviewDecision,
) -> Result<(), ModelError> {
    let target = EditTarget::Object(id);
    tx.model().check_edit_target(target)?;
    let revisions =
        tx.0.objects
            .get_mut(&id)
            .ok_or(ModelError::MissingObject(id))?
            .revisions
            .take()
            .ok_or(ModelError::InternalError)?;
    let chosen = |r: &Revision| selected.is_none_or(|keys| keys.contains(&r.id));
    let mut decided = tx.model().decided_revisions(id)?.to_vec();
    for revision in revisions.iter().filter(|r| chosen(r)) {
        let props = tx.model().paragraph_properties(id)?;
        props.check_content(id, &revision.bytes)?;
        decided.push((revision.id, decision));
    }
    let holds_text = |r: &Revision| {
        !matches!(
            r.kind,
            RevisionKind::Formatting { .. } | RevisionKind::Paragraph { .. }
        )
    };
    let (formats, mut rest): (Vec<_>, Vec<_>) = revisions
        .iter()
        .cloned()
        .partition(|r| chosen(r) && !holds_text(r));
    decide_formats(tx, id, &formats, decision, &mut rest)?;
    let texts: Vec<_> = rest.iter().filter(|r| holds_text(r)).collect();
    let props = tx.model().paragraph_properties(id)?;
    let mut steps = Vec::new();
    let mut changes = Vec::new();
    let mut patches: Vec<(Range<usize>, &[TextFormat])> = Vec::new();
    let mut removed = 0;
    let mut inserted = 0;
    for revision in &texts {
        let bytes = &revision.bytes;
        let start = (bytes.start - removed)
            .checked_add(inserted)
            .ok_or(ModelError::ResourceLimit)?;
        let mut len = bytes.len();
        if chosen(revision) && decision == ReviewDecision::Reject {
            match &revision.kind {
                RevisionKind::Insertion | RevisionKind::MoveTo => {
                    splice(&mut changes, bytes, "")?;
                    removed += bytes.len();
                    len = 0;
                }
                RevisionKind::Deletion { text, formats }
                | RevisionKind::MoveFrom { text, formats } => {
                    splice(&mut changes, bytes, text)?;
                    len = text.len();
                    let end = start.checked_add(len).ok_or(ModelError::ResourceLimit)?;
                    patches.push((start..end, formats));
                    inserted = inserted.checked_add(len).ok_or(ModelError::ResourceLimit)?;
                }
                _ => return Err(ModelError::InternalError),
            }
        }
        let end = start.checked_add(len).ok_or(ModelError::ResourceLimit)?;
        steps.push(Step {
            id: revision.id,
            old: bytes.clone(),
            new: start..end,
            open: !chosen(revision),
        });
    }
    if !changes.is_empty() {
        for reference in &props.references {
            if !matches!(reference.kind, ReferenceKind::Bookmark(_)) {
                continue;
            }
            for edge in [reference.bytes.start, reference.bytes.end] {
                let first = changes.partition_point(|(r, _)| r.end < edge);
                for (range, value) in changes[first..].iter().take_while(|(r, _)| r.start <= edge) {
                    // A hidden deletion alone cannot tell which side of a bookmark edge it came from.
                    if range.is_empty() || range.start < edge && edge < range.end {
                        return Err(ModelError::InvalidLocation);
                    }
                    let start = texts.partition_point(|r| r.bytes.start < range.start);
                    let mut hidden = texts[start..]
                        .iter()
                        .take_while(|r| r.bytes.is_empty() && r.bytes.start == range.start)
                        .filter(|r| r.kind.removed_text().is_some());
                    if hidden.next().is_some()
                        && (value.is_empty() || edge == range.start && hidden.next().is_some())
                    {
                        return Err(ModelError::InvalidLocation);
                    }
                }
            }
        }
        let before = tx.model().entry(id)?.properties.clone();
        let edits = changes
            .iter()
            .map(|(bytes, value)| (bytes.clone(), value.as_str()))
            .collect::<Vec<_>>();
        tx.replace_utf8(target, &edits)?;
        // An insertion can extend an existing style or bookmark. Undo its extent without dropping it.
        if let Some(before) = before {
            let after = tx.model().paragraph_properties(id)?;
            if before.characters.len() != after.characters.len()
                || before.breaks.len() != after.breaks.len()
                || before.references.len() != after.references.len()
                || before
                    .references
                    .iter()
                    .zip(&after.references)
                    .any(|(a, b)| !a.bytes.is_empty() && b.bytes.is_empty())
            {
                return Err(ModelError::InvalidLocation);
            }
        }
    }
    restore_formats(tx, id, &patches)?;
    let len = target.text(tx.model())?.len();
    let mut places = steps.iter();
    let mut kept = Vec::new();
    for revision in &rest {
        if holds_text(revision) {
            let step = places.next().ok_or(ModelError::InternalError)?;
            if step.open {
                kept.push(Revision {
                    bytes: step.new.clone(),
                    ..revision.clone()
                });
            }
        } else {
            kept.extend(carried(revision, &steps, len));
        }
    }
    kept.sort_by_key(Revision::order);
    install(tx.0, id, kept)?;
    tx.0.objects
        .get_mut(&id)
        .ok_or(ModelError::MissingObject(id))?
        .decided = Some(decided.into());
    Ok(())
}

impl Document {
    /// None decides the entire document. Both ends of a move always share one decision.
    pub fn review(
        &self,
        expected: Version,
        revision: Option<RevisionId>,
        decision: ReviewDecision,
    ) -> Result<Snapshot, ModelError> {
        self.decide(expected, revision.map(|key| HashSet::from([key])), decision)
    }

    /// Decides these revisions as one step and leaves every other one open.
    pub fn review_selected(
        &self,
        expected: Version,
        revisions: &[RevisionId],
        decision: ReviewDecision,
    ) -> Result<Snapshot, ModelError> {
        self.decide(
            expected,
            Some(revisions.iter().copied().collect()),
            decision,
        )
    }

    fn decide(
        &self,
        expected: Version,
        selected: Option<HashSet<RevisionId>>,
        decision: ReviewDecision,
    ) -> Result<Snapshot, ModelError> {
        self.edit(expected, |tx| {
            let model = tx.model();
            model.check_complete()?;
            model.validate_revisions()?;
            let mut affected = Vec::new();
            let mut found = HashSet::new();
            for id in model.walk() {
                let before = affected.len();
                for revision in model.revisions(id)? {
                    if selected
                        .as_ref()
                        .is_none_or(|keys| keys.contains(&revision.id))
                    {
                        found.insert(revision.id);
                        if affected.len() == before {
                            affected.push(id);
                        }
                    }
                }
            }
            if selected
                .as_ref()
                .is_some_and(|keys| keys.is_empty() || found.len() != keys.len())
            {
                return Err(ModelError::InvalidLocation);
            }
            for id in affected {
                decide_paragraph(tx, id, selected.as_ref(), decision)?;
            }
            tx.model().validate_revisions()
        })
    }
}
