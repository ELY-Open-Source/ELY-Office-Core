use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{ModelError, Snapshot, Version};
use crate::{Boundary, EditTarget, Session, View};

static NEXT_COMPOSITION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompositionId(u64);

pub(super) struct Composition {
    id: CompositionId,
    version: Version,
    preedit: String,
}

impl View {
    pub fn preedit(&self) -> Option<&str> {
        self.composition.as_ref().map(|c| c.preedit.as_str())
    }

    fn composition(&self, id: CompositionId) -> Result<&Composition, ModelError> {
        self.composition
            .as_ref()
            .filter(|c| c.id == id && self.focused)
            .ok_or(ModelError::StaleComposition)
    }
}

impl Session<'_> {
    pub fn begin_composition(
        &self,
        view: &mut View,
        expected: Version,
    ) -> Result<CompositionId, ModelError> {
        let document = self.document(view.document)?;
        let snapshot = document.checked_snapshot(expected)?;
        if document.is_read_only() {
            return Err(ModelError::ReadOnly);
        }
        if !view.focused || view.composition.is_some() {
            return Err(ModelError::StaleComposition);
        }
        let ranges = view.selection.resolve(&snapshot)?;
        let [range] = ranges.as_slice() else {
            return Err(ModelError::InvalidLocation);
        };
        snapshot.model().check_edit_target(range.target)?;
        let id = CompositionId(
            NEXT_COMPOSITION
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
                .map_err(|_| ModelError::IdExhausted)?,
        );
        view.typing = crate::model::Typing::default();
        view.composition = Some(Composition {
            id,
            version: expected,
            preedit: String::new(),
        });
        view.frame = None;
        Ok(id)
    }

    pub fn update_composition(
        &self,
        view: &mut View,
        id: CompositionId,
        preedit: &str,
    ) -> Result<(), ModelError> {
        let active = view.composition(id)?;
        self.document(view.document)?
            .checked_snapshot(active.version)?;
        if active.preedit != preedit {
            let state = view
                .composition
                .as_mut()
                .ok_or(ModelError::StaleComposition)?;
            preedit.clone_into(&mut state.preedit);
            view.frame = None;
        }
        Ok(())
    }

    pub fn ime_anchor(
        &self,
        view: &View,
        id: CompositionId,
    ) -> Result<(EditTarget, Boundary), ModelError> {
        let active = view.composition(id)?;
        let snapshot = self
            .document(view.document)?
            .checked_snapshot(active.version)?;
        let ranges = view.selection.resolve(&snapshot)?;
        let [range] = ranges.as_slice() else {
            return Err(ModelError::InvalidLocation);
        };
        let start = if range.anchor.utf8 <= range.focus.utf8 {
            range.anchor
        } else {
            range.focus
        };
        Ok((range.target, start))
    }

    pub fn cancel_composition(&self, view: &mut View, id: CompositionId) -> Result<(), ModelError> {
        view.composition(id)?;
        view.composition = None;
        view.frame = None;
        Ok(())
    }

    pub fn commit_composition(
        &self,
        view: &mut View,
        id: CompositionId,
        committed: &str,
    ) -> Result<Snapshot, ModelError> {
        let expected = view.composition(id)?.version;
        self.replace_ranges(view, expected, &[committed])
            .inspect_err(|error| {
                eprintln!(
                    "stage=ime_commit revision={} code={error:?}",
                    expected.revision
                );
            })
    }
}
