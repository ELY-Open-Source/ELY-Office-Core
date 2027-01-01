use std::collections::HashSet;
use std::ops::Range;

use crate::{
    Document, EditTarget, ModelError, ObjectId, ReferenceKind, Snapshot, TextFormat, Transaction,
    Version,
};

use super::{ReviewDecision, RevisionId, RevisionKind, install, track::restore_formats};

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
    let props = tx.model().paragraph_properties(id)?;
    let mut kept = Vec::new();
    let mut decided = tx.model().decided_revisions(id)?.to_vec();
    let mut changes = Vec::new();
    let mut patches: Vec<(Range<usize>, &[TextFormat])> = Vec::new();
    let mut removed = 0;
    let mut inserted = 0;
    for revision in revisions.iter() {
        let bytes = &revision.bytes;
        let start = (bytes.start - removed)
            .checked_add(inserted)
            .ok_or(ModelError::ResourceLimit)?;
        let end = start
            .checked_add(bytes.len())
            .ok_or(ModelError::ResourceLimit)?;
        if selected.is_some_and(|keys| !keys.contains(&revision.id)) {
            let mut remaining = revision.clone();
            remaining.bytes = start..end;
            kept.push(remaining);
            continue;
        }
        props.check_content(id, bytes)?;
        decided.push((revision.id, decision));
        if decision == ReviewDecision::Accept {
            continue;
        }
        match &revision.kind {
            RevisionKind::Insertion | RevisionKind::MoveTo => {
                splice(&mut changes, bytes, "")?;
                removed += bytes.len();
            }
            RevisionKind::Deletion { text, formats } | RevisionKind::MoveFrom { text, formats } => {
                splice(&mut changes, bytes, text)?;
                let end = start
                    .checked_add(text.len())
                    .ok_or(ModelError::ResourceLimit)?;
                patches.push((start..end, formats));
                inserted = inserted
                    .checked_add(text.len())
                    .ok_or(ModelError::ResourceLimit)?;
            }
            RevisionKind::Formatting { previous } => {
                patches.push((start..end, previous));
            }
        }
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
                    let start = revisions.partition_point(|r| r.bytes.start < range.start);
                    let mut hidden = revisions[start..]
                        .iter()
                        .take_while(|r| r.bytes.is_empty() && r.bytes.start == range.start);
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
