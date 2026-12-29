#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use crate::model::{Affinity, ModelError, Snapshot, Version};
use crate::selection::AnchoredRange;
use crate::{EditTarget, Movement, Position, Session, View, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteDirection {
    Backward,
    Forward,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextActions {
    pub copy: bool,
    pub cut: bool,
    /// The host can supply text for pasting, regardless of clipboard contents.
    pub paste: bool,
    pub delete_backward: bool,
    pub delete_forward: bool,
}

struct Deletion {
    target: EditTarget,
    bytes: Range<usize>,
    order: usize,
}

impl Session<'_> {
    /// Report actions on the committed text of this view at the requested version.
    pub fn text_actions(&self, view: &View, expected: Version) -> Result<TextActions, ModelError> {
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let ranges = view.selection.resolve(&snapshot)?;
        let mut writable =
            !ranges.is_empty() && !document.is_read_only() && view.composition.is_none();
        let mut checked = BTreeSet::new();
        let mut actions = TextActions::default();
        for range in ranges {
            if checked.insert(range.target) {
                match snapshot.model().check_edit_target(range.target) {
                    Ok(()) => {}
                    Err(ModelError::Restricted { .. } | ModelError::ReadOnly) => writable = false,
                    Err(error) => return Err(error),
                }
            }
            let bytes = range.bytes();
            actions.copy |= !bytes.is_empty();
            actions.delete_backward |= bytes.end > 0;
            actions.delete_forward |= bytes.start < range.target.text(snapshot.model())?.len();
        }
        actions.paste = writable;
        actions.cut = actions.copy && writable;
        actions.delete_backward &= writable;
        actions.delete_forward &= writable;
        Ok(actions)
    }

    /// Delete each selection or one adjacent grapheme per caret in a single edit.
    pub fn delete_text(
        &self,
        view: &mut View,
        expected: Version,
        direction: DeleteDirection,
    ) -> Result<Snapshot, ModelError> {
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        let ranges = view.selection.resolve(&snapshot)?;
        if ranges.is_empty() || view.composition.is_some() {
            return Err(ModelError::InvalidLocation);
        }
        if document.is_read_only() {
            return Err(ModelError::ReadOnly);
        }
        let movement = match direction {
            DeleteDirection::Backward => Movement::Previous,
            DeleteDirection::Forward => Movement::Next,
        };
        let mut deletions = Vec::with_capacity(ranges.len());
        for (order, range) in ranges.into_iter().enumerate() {
            let target = range.target;
            let mut bytes = range.bytes();
            if bytes.is_empty() {
                let value = target.text(snapshot.model())?;
                let at = bytes.start;
                let adjacent = text::navigate(value, Position::Utf8(at), movement)
                    .ok_or(ModelError::InvalidLocation)?
                    .utf8;
                bytes = at.min(adjacent)..at.max(adjacent);
            }
            deletions.push(Deletion {
                target,
                bytes,
                order,
            });
        }

        // Merge touching spans in the order of their last contributing caret.
        deletions.sort_unstable_by_key(|d| (d.target, d.bytes.start));
        deletions.dedup_by(|next, current| {
            if current.target != next.target || current.bytes.end < next.bytes.start {
                return false;
            }
            current.bytes.end = current.bytes.end.max(next.bytes.end);
            current.order = current.order.max(next.order);
            true
        });
        deletions.sort_unstable_by_key(|d| d.order);

        let mut edits = BTreeMap::<_, Vec<_>>::new();
        let mut carets = Vec::with_capacity(deletions.len());
        for Deletion { target, bytes, .. } in deletions {
            let anchor = snapshot.anchor_utf8(target, bytes.end, Affinity::After)?;
            carets.push(AnchoredRange::caret(anchor));
            if bytes.is_empty() {
                // The edge caret participates in permission checks but has no splice.
                snapshot.model().check_edit_target(target)?;
            } else {
                edits.entry(target).or_default().push((bytes, ""));
            }
        }
        if edits.is_empty() {
            return document.checked_snapshot(expected);
        }
        self.apply_text(view, snapshot, edits, carets)
    }
}
