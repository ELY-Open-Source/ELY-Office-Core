use std::collections::HashSet;

use crate::{
    Document, EditTarget, ModelError, ObjectId, ReferenceKind, Snapshot, Transaction, Version,
};

use super::sequence::Sequence;
use super::track::publish;
use super::{ReviewDecision, RevisionId, RevisionKind};

/// Returns whether the end of the paragraph goes away.
fn decide_paragraph(
    tx: &mut Transaction<'_>,
    id: ObjectId,
    selected: Option<&HashSet<RevisionId>>,
    decision: ReviewDecision,
) -> Result<bool, ModelError> {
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
    let end_goes = sequence.decide(!reject, chosen);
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
    Ok(end_goes)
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
            let mut ends = Vec::new();
            for id in affected {
                if decide_paragraph(tx, id, selected.as_ref(), decision)? {
                    ends.push(id);
                }
            }
            // From the last to the first, so that the format of the last paragraph reaches them all.
            for id in ends.into_iter().rev() {
                tx.close_end(id)?;
            }
            tx.model().validate_revisions()
        })
    }
}
