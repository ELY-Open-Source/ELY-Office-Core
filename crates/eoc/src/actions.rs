use crate::model::{BatchEdit, ChangeSet, ModelError, Snapshot, Transaction, Version};
use crate::{DeleteDirection, Mixed, SelectionFormat, Session, View};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    Undo,
    Redo,
    Copy,
    Cut,
    Paste,
    DeleteBackward,
    DeleteForward,
    ApplyStyle,
    Bold,
    Italic,
}

impl Action {
    pub const ALL: [Self; 10] = [
        Self::Undo,
        Self::Redo,
        Self::Copy,
        Self::Cut,
        Self::Paste,
        Self::DeleteBackward,
        Self::DeleteForward,
        Self::ApplyStyle,
        Self::Bold,
        Self::Italic,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DisabledReason {
    NothingToUndo,
    NothingToRedo,
    NoSelection,
    EmptySelection,
    AtBoundary,
    Composing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActionState {
    Available,
    Disabled(DisabledReason),
    /// Available, and the selected items do not share one value.
    Mixed,
    ReadOnly,
    /// The state could not be determined. The action must not be offered.
    Failed(ModelError),
}

/// The committed snapshot with the actions it leaves available.
pub struct EditOutcome {
    pub snapshot: Snapshot,
    pub actions: Vec<(Action, ActionState)>,
}

impl EditOutcome {
    pub fn version(&self) -> Version {
        self.snapshot.version()
    }

    pub fn affected(&self) -> &ChangeSet {
        self.snapshot.changes()
    }

    pub fn action(&self, action: Action) -> Option<ActionState> {
        self.actions
            .iter()
            .find_map(|&(known, state)| (known == action).then_some(state))
    }
}

#[derive(Clone, Copy, Debug)]
pub enum EditCommand<'a> {
    Type(&'a str),
    Paste(&'a [&'a str]),
    Delete(DeleteDirection),
    Batch(&'a [BatchEdit<'a>]),
    Undo,
    Redo,
}

fn refused(error: ModelError) -> ActionState {
    match error {
        ModelError::ReadOnly | ModelError::Restricted { .. } => ActionState::ReadOnly,
        error => ActionState::Failed(error),
    }
}

impl Session<'_> {
    pub fn action_state(&self, view: &View, expected: Version, action: Action) -> ActionState {
        self.resolve_action(view, expected, action)
            .unwrap_or_else(refused)
    }

    pub fn action_states(&self, view: &View, expected: Version) -> Vec<(Action, ActionState)> {
        Action::ALL
            .map(|action| (action, self.action_state(view, expected, action)))
            .to_vec()
    }

    fn resolve_action(
        &self,
        view: &View,
        expected: Version,
        action: Action,
    ) -> Result<ActionState, ModelError> {
        use ActionState::{Available, Disabled, ReadOnly};
        let document = self.document(view.document())?;
        let snapshot = document.checked_snapshot(expected)?;
        if action != Action::Copy && document.is_read_only() {
            return Ok(ReadOnly);
        }
        match action {
            Action::Undo => {
                return Ok(if document.can_undo(expected)? {
                    Available
                } else {
                    Disabled(DisabledReason::NothingToUndo)
                });
            }
            Action::Redo => {
                return Ok(if document.can_redo(expected)? {
                    Available
                } else {
                    Disabled(DisabledReason::NothingToRedo)
                });
            }
            _ => {}
        }
        if action == Action::Paste && self.pastes_object(view) {
            return Ok(Available);
        }
        let targets = view.selected_targets();
        if targets.is_empty() {
            return Ok(Disabled(DisabledReason::NoSelection));
        }
        if action != Action::Copy {
            if view.preedit().is_some() {
                return Ok(Disabled(DisabledReason::Composing));
            }
            for &target in &targets {
                snapshot.model().check_edit_target(target)?;
            }
        }
        if matches!(action, Action::ApplyStyle | Action::Bold | Action::Italic) {
            let SelectionFormat { bold, italic, .. } = self.selection_format(expected, &targets)?;
            let mixed = match action {
                Action::Bold => bold == Mixed::Mixed,
                Action::Italic => italic == Mixed::Mixed,
                _ => false,
            };
            return Ok(if mixed { ActionState::Mixed } else { Available });
        }
        let ranges = self.text_ranges(view)?;
        if ranges.is_empty() {
            return Ok(Disabled(DisabledReason::NoSelection));
        }
        let actions = self.text_actions(view, expected)?;
        let (enabled, reason) = match action {
            Action::Copy => (actions.copy, DisabledReason::EmptySelection),
            Action::Cut => (actions.cut, DisabledReason::EmptySelection),
            Action::Paste => (actions.paste, DisabledReason::NoSelection),
            Action::DeleteBackward => (actions.delete_backward, DisabledReason::AtBoundary),
            _ => (actions.delete_forward, DisabledReason::AtBoundary),
        };
        Ok(if enabled { Available } else { Disabled(reason) })
    }

    pub fn execute(
        &self,
        view: &mut View,
        expected: Version,
        command: EditCommand<'_>,
    ) -> Result<EditOutcome, ModelError> {
        let document = self.document(view.document())?;
        let snapshot = match command {
            EditCommand::Type(text) => self.type_text(view, expected, text)?,
            EditCommand::Paste(values) => self.paste_text(view, expected, values)?,
            EditCommand::Delete(direction) => self.delete_text(view, expected, direction)?,
            EditCommand::Batch(edits) => document.edit_batch(expected, edits)?,
            EditCommand::Undo => document.undo(expected)?,
            EditCommand::Redo => document.redo(expected)?,
        };
        Ok(self.outcome(view, snapshot))
    }

    /// Commit every change made by `apply` as one revision, or none of them.
    pub fn transact(
        &self,
        view: &View,
        expected: Version,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<EditOutcome, ModelError> {
        let snapshot = self.document(view.document())?.edit(expected, apply)?;
        Ok(self.outcome(view, snapshot))
    }

    pub(crate) fn outcome(&self, view: &View, snapshot: Snapshot) -> EditOutcome {
        EditOutcome {
            actions: self.action_states(view, snapshot.version()),
            snapshot,
        }
    }
}
