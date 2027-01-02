use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::{
    Document, EditTarget, ModelError, ObjectId, ReferenceKind, Snapshot, Transaction, Version,
};

use super::sequence::Sequence;
use super::track::{publish, sequence};
use super::{ReviewDecision, ReviewEnd, ReviewMark, RevisionId, RevisionKind};

/// Returns whether the end of the paragraph goes away. None when there is nothing that can be decided.
fn decide_paragraph(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    selected: Option<&HashSet<RevisionId>>,
    (decision, loose): (ReviewDecision, bool),
) -> Result<Option<bool>, ModelError> {
    let target = EditTarget::Object(id);
    let model = tx.model();
    model.check_edit_target(target)?;
    let revisions = model.revisions(id)?.to_vec();
    let text = target.text(model)?;
    let props = model.paragraph_properties(id)?;
    let chosen = |id: RevisionId| selected.is_none_or(|keys| keys.contains(&id));
    let mut decided = model.decided_revisions(id)?.to_vec();
    for revision in revisions.iter().filter(|r| chosen(r.id)) {
        props.check_content(id, &revision.bytes)?;
        decided.push((revision.id, decision));
    }
    let reject = decision == ReviewDecision::Reject;
    let mut sequence = Sequence::new(text, model.text_formats(id)?, &revisions);
    let open = sequence.end.clone();
    let mut end_goes = sequence.decide(!reject, chosen) && !loose;
    if end_goes && model.ends_cell(id)? && model.behind_cell(id)?.is_none() {
        // The text cannot leave its cell, so this change stays open.
        end_goes = false;
        let waits = |mark: &ReviewMark, goes: bool| goes || !chosen(mark.id);
        sequence.end = ReviewEnd {
            inserted: open.inserted.filter(|mark| waits(mark, reject)),
            removed: open.removed.filter(|mark| waits(mark, !reject)),
        };
        if sequence.revisions()? == revisions {
            return Ok(None);
        }
    }
    let paragraph = sequence
        .paragraph
        .take_if(|r| chosen(r.id))
        .filter(|_| reject);
    let mark = sequence
        .mark
        .take_if(|(mark, _)| chosen(mark.id))
        .filter(|_| reject);
    let changes = sequence.edits(text.len());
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
                    let start = revisions.partition_point(|r| r.bytes.start < range.start);
                    let mut hidden = revisions[start..]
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
    }
    let before = model.entry(id)?.properties.clone();
    publish(tx, id, &sequence)?;
    // An insertion can extend an existing style or bookmark. Undo its extent without dropping it.
    if let Some(before) = before.filter(|_| !changes.is_empty()) {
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
    let previous = paragraph.as_ref().and_then(|r| match &r.kind {
        RevisionKind::Paragraph { previous } => Some(previous),
        _ => None,
    });
    if let Some(previous) = previous {
        tx.set_style(id, previous.style)?;
        tx.set_paragraph_format(id, previous.format)?;
    }
    if previous.is_some() || mark.is_some() {
        let mut props = tx.model().paragraph_properties(id)?.clone();
        if let Some(previous) = previous {
            props.flow = previous.flow.clone();
        }
        if let Some((_, format)) = mark {
            props.mark = format;
        }
        tx.set_paragraph_properties(id, props)?;
    }
    tx.0.objects
        .get_mut(&id)
        .ok_or(ModelError::MissingObject(id))?
        .decided = Some(decided.into());
    Ok(Some(end_goes))
}

/// Rejecting a move brings its text back as it is now, with the open changes that others made in it.
fn return_moves(
    tx: &mut Transaction<'_>,
    changed: &[ObjectId],
    chosen: &impl Fn(RevisionId) -> bool,
) -> Result<(), ModelError> {
    let mut moves = BTreeMap::<RevisionId, [Vec<ObjectId>; 2]>::new();
    for &id in changed {
        if tx.model().entry(id).is_err() {
            continue;
        }
        for revision in tx.model().revisions(id)?.iter().filter(|r| chosen(r.id)) {
            let side = match revision.kind {
                RevisionKind::MoveFrom { .. } => 0,
                RevisionKind::MoveTo => 1,
                _ => continue,
            };
            moves.entry(revision.id).or_default()[side].push(id);
        }
    }
    for (key, [from, to]) in moves {
        for (at, &target) in to.iter().enumerate() {
            let mut rear = sequence(tx.model(), target)?;
            let text = rear.take_arrived(key);
            let source = from.get(at).copied();
            let source = source.filter(|_| from.len() == to.len());
            let same = match source {
                Some(source) => sequence(tx.model(), source)?.same_left(key, &text),
                None => false,
            };
            if same {
                continue;
            }
            let source = source.ok_or(ModelError::InvalidLocation)?;
            if source == target {
                rear.bring_back(key, text)?;
                publish(tx, target, &rear)?;
            } else {
                let mut front = sequence(tx.model(), source)?;
                front.bring_back(key, text)?;
                publish(tx, target, &rear)?;
                publish(tx, source, &front)?;
            }
            for id in BTreeSet::from([source, target]) {
                let entry = tx.0.objects.get_mut(&id);
                let entry = entry.ok_or(ModelError::MissingObject(id))?;
                let mut decided = entry.decided.as_deref().unwrap_or_default().to_vec();
                decided.push((key, ReviewDecision::Reject));
                entry.decided = Some(decided.into());
            }
        }
    }
    Ok(())
}

/// One step of a decision about everything. What cannot be settled stays open, and the rest goes on.
fn attempt<T>(
    tx: &mut Transaction<'_>,
    refused: &mut Option<ModelError>,
    step: impl FnOnce(&mut Transaction<'_>) -> Result<T, ModelError>,
) -> Result<Option<T>, ModelError> {
    match tx.attempt(step) {
        Ok(value) => Ok(Some(value)),
        Err(
            error @ (ModelError::Restricted { .. }
            | ModelError::InvalidLocation
            | ModelError::CommentInUse(_)),
        ) => {
            refused.get_or_insert(error);
            Ok(None)
        }
        Err(error) => Err(error),
    }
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
            for id in model.walk_text() {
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
            let chosen = |id| selected.as_ref().is_none_or(|keys| keys.contains(&id));
            let accept = decision == ReviewDecision::Accept;
            let rows = model.closing_rows(&affected, accept, &chosen)?;
            let loose = match decision {
                ReviewDecision::Accept => Default::default(),
                ReviewDecision::Reject => model.loose_ends(&affected)?,
            };
            let all = selected.is_none();
            let (mut settled, mut refused) = (false, None);
            let mut waiting = BTreeSet::new();
            for (table, row) in rows {
                let close = |tx: &mut Transaction<'_>| {
                    tx.model().check_row(table, row)?;
                    tx.close_row(table, row)
                };
                if !all {
                    close(tx)?;
                } else if attempt(tx, &mut refused, close)?.is_none() {
                    waiting.extend(tx.model().row_blocks(table, row)?);
                    continue;
                }
                settled = true;
            }
            if !accept {
                return_moves(tx, &affected, &chosen)?;
            }
            let mut ends = Vec::new();
            for id in affected {
                if tx.model().entry(id).is_err() || waiting.contains(&id) {
                    continue;
                }
                let how = (decision, loose.contains(&id));
                let decide =
                    |tx: &mut Transaction<'_>| decide_paragraph(tx, id, selected.as_ref(), how);
                let decided = match all {
                    true => attempt(tx, &mut refused, decide)?.flatten(),
                    false => decide(tx)?,
                };
                if let Some(end_goes) = decided {
                    settled = true;
                    if end_goes {
                        ends.push(id);
                    }
                }
            }
            if !settled && (!all || refused.is_some()) {
                return Err(refused.unwrap_or(ModelError::InvalidLocation));
            }
            // From the last to the first, so that the format of the last paragraph reaches them all.
            for id in ends.into_iter().rev() {
                tx.close_end(id)?;
            }
            tx.model().validate_revisions()
        })
    }
}
