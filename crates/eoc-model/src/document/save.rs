use std::sync::Arc;

use super::{ContentId, Document, Snapshot, State, Version};
use crate::ModelError;

/// One consistent reading of the current content and the save point.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaveState {
    pub version: Version,
    pub content: ContentId,
    pub saved: Version,
    pub saved_content: ContentId,
    pub modified: bool,
}

/// Calculation data the saved file does not hold yet, kept apart from user edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnwrittenCalculation {
    pub version: Version,
    pub results: bool,
    pub pending_formulas: bool,
    pub recalculate_on_load: bool,
}

impl UnwrittenCalculation {
    pub fn any(&self) -> bool {
        self.results || self.pending_formulas || self.recalculate_on_load
    }
}

impl State {
    fn saved_version(&self) -> Version {
        Version {
            document: self.current.version.document,
            revision: self.saved_revision,
            calculation: self.saved_calculation,
            external: self.saved_external,
        }
    }
}

impl Document {
    pub fn save_state(&self) -> Result<SaveState, ModelError> {
        let (mut found, current, saved) = {
            let state = self.state()?;
            let content = state.current.content_id();
            let found = SaveState {
                version: state.current.version,
                content,
                saved: state.saved_version(),
                saved_content: state.saved.id,
                modified: content != state.saved.id,
            };
            if !found.modified {
                return Ok(found);
            }
            (
                found,
                Arc::clone(&state.current.content.model),
                Arc::clone(&state.saved.model),
            )
        };
        found.modified = !current.same_content(&saved);
        Ok(found)
    }

    pub fn unwritten_calculation(&self) -> Result<UnwrittenCalculation, ModelError> {
        let (current, saved, results, mut found) = {
            let state = self.state()?;
            let current = state.current.clone();
            let found = UnwrittenCalculation {
                version: current.version,
                results: false,
                pending_formulas: state.saved_pending != current.pending,
                recalculate_on_load: state.saved_recalculate_on_load != current.recalculate_on_load,
            };
            (
                current,
                state.saved.clone(),
                state.saved_results.clone(),
                found,
            )
        };
        found.results = current.results_differ(&saved.model, &results);
        Ok(found)
    }

    /// Refuse a write that could never become the save point.
    pub fn check_commit(&self, snapshot: &Snapshot) -> Result<(), ModelError> {
        self.require_write()?;
        let state = self.state()?;
        Self::check_save_version(&state, snapshot, state.saved_external)?;
        drop(state);
        snapshot.model().check_save()
    }

    /// Move the save point to a written snapshot even if external input was refreshed meanwhile.
    pub fn record_commit(&self, written: &Snapshot) -> Result<(), ModelError> {
        self.move_save_point(written, |state| state.saved_external)
    }
}
