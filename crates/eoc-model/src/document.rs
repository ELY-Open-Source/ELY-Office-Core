mod calculation;
mod loader;
mod text;
pub use text::{Affinity, EditTarget, TextAnchor};
#[cfg(test)]
mod tests;
pub use calculation::{CalculatedValue, Calculation};
pub use loader::Loader;

use std::mem;
use std::sync::{Arc, Mutex, MutexGuard};

use perennial::OrdMap;

use crate::{
    CellAddress, ChangeSet, DiagnosticKind, ExternalKey, Location, Model, ModelError, NEXT_ID,
    Object, ObjectId, SlideId, SlideSettings, Style, StyleId, allocate,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocumentId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ContentId {
    document: DocumentId,
    generation: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Version {
    pub document: DocumentId,
    pub revision: u64,
    pub calculation: u64,
    pub external: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChangeKind {
    Initial,
    Restore,
    Edit,
    Undo,
    Redo,
    Calculation,
    External,
}

#[derive(Clone)]
struct Content {
    paths: text::Paths,
    id: ContentId,
    model: Arc<Model>,
}

#[derive(Clone)]
pub struct Snapshot {
    version: Version,
    previous: Version,
    kind: ChangeKind,
    content: Content,
    results: OrdMap<CellAddress, CalculatedValue>,
    recalculate_on_load: Option<bool>,
    changes: Arc<ChangeSet>,
}

impl Snapshot {
    pub fn version(&self) -> Version {
        self.version
    }

    pub fn previous_version(&self) -> Version {
        self.previous
    }

    pub fn kind(&self) -> ChangeKind {
        self.kind
    }

    pub fn content_id(&self) -> ContentId {
        self.content.id
    }

    pub fn model(&self) -> &Model {
        &self.content.model
    }

    pub fn changes(&self) -> &ChangeSet {
        &self.changes
    }
}

struct State {
    current: Snapshot,
    undo: Vec<Content>,
    redo: Vec<Content>,
    saved: Content,
    saved_revision: u64,
    saved_calculation: u64,
    saved_recalculate_on_load: Option<bool>,
    saved_results: OrdMap<CellAddress, CalculatedValue>,
    issued_calculation: u64,
}

fn publish(mut state: MutexGuard<'_, State>, next: Snapshot) -> Snapshot {
    let previous = mem::replace(&mut state.current, next.clone());
    drop(state);
    drop(previous);
    next
}

pub struct Document {
    read_only: bool,
    state: Mutex<State>,
}

// Keep the fork private so a callback cannot take its IDs into another document.
pub struct Transaction<'a>(&'a mut Model, &'a mut text::Edits);

impl Transaction<'_> {
    pub fn model(&self) -> &Model {
        self.0
    }

    pub fn insert(&mut self, object: Object) -> Result<ObjectId, ModelError> {
        self.0.insert(object)
    }

    pub fn duplicate(&mut self, id: ObjectId) -> Result<ObjectId, ModelError> {
        self.0.duplicate(id)
    }

    pub fn replace(&mut self, id: ObjectId, object: Object) -> Result<(), ModelError> {
        let edits = text::changes(id, self.0.object(id)?, &object);
        self.0.replace(id, object)?;
        for (target, splice) in edits {
            self.1.entry(target).or_default().push(splice);
        }
        Ok(())
    }

    pub fn remove(&mut self, id: ObjectId) -> Result<Object, ModelError> {
        self.0.remove(id)
    }

    pub fn move_to(&mut self, id: ObjectId, index: usize) -> Result<(), ModelError> {
        self.0.move_to(id, index)
    }

    pub fn set_slide_settings(
        &mut self,
        id: SlideId,
        settings: SlideSettings,
    ) -> Result<(), ModelError> {
        self.0.set_slide_settings(id, settings)
    }

    pub fn move_slide(&mut self, id: SlideId, index: usize) -> Result<(), ModelError> {
        self.0.move_slide(id, index)
    }

    pub fn remove_slide(&mut self, id: SlideId) -> Result<(), ModelError> {
        self.0.remove_slide(id)
    }

    pub fn set_style(&mut self, id: ObjectId, style: Option<StyleId>) -> Result<(), ModelError> {
        self.0.set_style(id, style)
    }

    pub fn insert_style(&mut self, style: Style) -> Result<StyleId, ModelError> {
        self.0.insert_style(style)
    }

    pub fn update_style(&mut self, id: StyleId, style: Style) -> Result<(), ModelError> {
        self.0.update_style(id, style)
    }

    pub fn remove_style(&mut self, id: StyleId) -> Result<(), ModelError> {
        self.0.remove_style(id)
    }
}

fn increment(value: u64) -> Result<u64, ModelError> {
    value.checked_add(1).ok_or(ModelError::VersionExhausted)
}

impl Document {
    pub fn new(model: Model) -> Result<Self, ModelError> {
        Self::from_model(model, false)
    }

    pub fn new_read_only(model: Model) -> Result<Self, ModelError> {
        Self::from_model(model, true)
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    fn require_write(&self) -> Result<(), ModelError> {
        if self.read_only {
            return Err(ModelError::ReadOnly);
        }
        Ok(())
    }

    fn from_model(mut model: Model, read_only: bool) -> Result<Self, ModelError> {
        if read_only
            && !model.diagnostics().any(|d| {
                matches!(
                    d.kind,
                    DiagnosticKind::MacroEnabled
                        | DiagnosticKind::SignedDocument
                        | DiagnosticKind::ReadOnlyDocument
                )
            })
        {
            model.report(DiagnosticKind::ReadOnlyDocument, Location::Document)?;
        }
        let document = DocumentId(allocate(&NEXT_ID)?);
        let version = Version {
            document,
            revision: 0,
            calculation: 0,
            external: 0,
        };
        let content = Content {
            paths: text::Paths::new(),
            id: ContentId {
                document,
                generation: 0,
            },
            model: Arc::new(model),
        };
        let current = Snapshot {
            version,
            previous: version,
            kind: ChangeKind::Initial,
            content: content.clone(),
            results: OrdMap::new(),
            recalculate_on_load: None,
            changes: Arc::default(),
        };
        Ok(Self {
            read_only,
            state: Mutex::new(State {
                current,
                undo: Vec::new(),
                redo: Vec::new(),
                saved: content,
                saved_revision: 0,
                saved_calculation: 0,
                saved_recalculate_on_load: None,
                saved_results: OrdMap::new(),
                issued_calculation: 0,
            }),
        })
    }

    fn state(&self) -> Result<MutexGuard<'_, State>, ModelError> {
        self.state.lock().map_err(|_| ModelError::InternalError)
    }

    fn checked(&self, expected: Version) -> Result<MutexGuard<'_, State>, ModelError> {
        let state = self.state()?;
        let actual = state.current.version;
        if expected.document != actual.document {
            return Err(ModelError::WrongDocument);
        }
        if expected.revision != actual.revision {
            return Err(ModelError::StaleRevision {
                expected: expected.revision,
                actual: actual.revision,
            });
        }
        if expected.external != actual.external {
            return Err(ModelError::StaleExternal {
                expected: expected.external,
                actual: actual.external,
            });
        }
        if expected.calculation != actual.calculation {
            return Err(ModelError::StaleCalculation {
                expected: expected.calculation,
                actual: actual.calculation,
            });
        }
        Ok(state)
    }

    pub fn checked_snapshot(&self, expected: Version) -> Result<Snapshot, ModelError> {
        Ok(self.checked(expected)?.current.clone())
    }

    pub fn snapshot(&self) -> Result<Snapshot, ModelError> {
        Ok(self.state()?.current.clone())
    }

    fn empty_for_restore(&self) -> Result<MutexGuard<'_, State>, ModelError> {
        self.require_write()?;
        let state = self.state()?;
        let model = state.current.model();
        if state.current.kind != ChangeKind::Initial
            || state.issued_calculation != 0
            || !model.objects.is_empty()
            || !model.deck.is_empty()
            || !model.styles.is_empty()
            || !model.external.is_empty()
            || !model.issues.is_empty()
        {
            return Err(ModelError::WrongDocument);
        }
        Ok(state)
    }

    pub fn restore_insertions(
        &self,
        revision: u64,
        cursor: usize,
        objects: Vec<Object>,
    ) -> Result<Snapshot, ModelError> {
        let len = objects.len();
        let undone = len
            .checked_sub(cursor)
            .ok_or(ModelError::InvalidPosition { index: cursor, len })?;
        let minimum = (len as u64)
            .checked_add(undone as u64)
            .ok_or(ModelError::VersionExhausted)?;
        if revision < minimum || revision % 2 != minimum % 2 || (len == 0 && revision != 0) {
            return Err(ModelError::StaleRevision {
                expected: minimum,
                actual: revision,
            });
        }

        let base = self.empty_for_restore()?.current.clone();
        let mut undo = Vec::new();
        let mut redo = Vec::new();
        undo.try_reserve_exact(cursor)
            .map_err(|_| ModelError::ResourceLimit)?;
        redo.try_reserve_exact(undone)
            .map_err(|_| ModelError::ResourceLimit)?;
        let mut model = base.model().fork();
        let mut content = base.content.clone();
        for (index, object) in objects.into_iter().enumerate() {
            model.insert(object)?;
            let prefix = Content {
                paths: text::Paths::new(),
                id: ContentId {
                    document: base.version.document,
                    generation: index as u64 + 1,
                },
                model: Arc::new(model.fork()),
            };
            if index < cursor {
                undo.push(mem::replace(&mut content, prefix));
            } else {
                redo.push(prefix);
            }
        }
        redo.reverse();
        let next = Snapshot {
            version: Version {
                revision,
                ..base.version
            },
            previous: base.version,
            kind: ChangeKind::Restore,
            changes: Arc::new(ChangeSet::between(base.model(), &content.model)),
            content,
            results: base.results,
            recalculate_on_load: base.recalculate_on_load,
        };
        let mut state = self.empty_for_restore()?;
        state.undo = undo;
        state.redo = redo;
        Ok(publish(state, next))
    }

    pub fn is_modified(&self) -> Result<bool, ModelError> {
        let (current, saved) = {
            let state = self.state()?;
            if state.current.content_id() == state.saved.id {
                return Ok(false);
            }
            (
                Arc::clone(&state.current.content.model),
                Arc::clone(&state.saved.model),
            )
        };
        // A late save can match an independently edited generation.
        Ok(!current.same_content(&saved))
    }

    pub fn saved_revision(&self) -> Result<u64, ModelError> {
        Ok(self.state()?.saved_revision)
    }

    fn check_save_version(state: &State, saved: &Snapshot) -> Result<(), ModelError> {
        if saved.version.document != state.current.version.document {
            return Err(ModelError::WrongDocument);
        }
        if saved.version.external != state.current.version.external {
            return Err(ModelError::StaleExternal {
                expected: saved.version.external,
                actual: state.current.version.external,
            });
        }
        if saved.version.revision < state.saved_revision {
            return Err(ModelError::StaleRevision {
                expected: saved.version.revision,
                actual: state.saved_revision,
            });
        }
        if saved.version.calculation < state.saved_calculation {
            return Err(ModelError::StaleCalculation {
                expected: saved.version.calculation,
                actual: state.saved_calculation,
            });
        }
        Ok(())
    }

    pub fn needs_write(&self, snapshot: &Snapshot) -> Result<bool, ModelError> {
        let (saved, results) = {
            let state = self.state()?;
            Self::check_save_version(&state, snapshot)?;
            if state.saved_recalculate_on_load != snapshot.recalculate_on_load {
                return Ok(true);
            }
            (state.saved.clone(), state.saved_results.clone())
        };
        if snapshot.content_id() != saved.id && !snapshot.model().same_content(&saved.model) {
            return Ok(true);
        }
        if snapshot.results.ptr_eq(&results) {
            return Ok(false);
        }
        let previous = results.iter().filter_map(|(cell, value)| {
            (saved.model.formula_cache.get(cell) != Some(value)).then_some((*cell, value))
        });
        Ok(!snapshot.calculated_cells().eq(previous))
    }

    pub fn mark_saved(&self, saved: &Snapshot) -> Result<(), ModelError> {
        self.require_write()?;
        let permission = saved.model().check_save();
        let mut state = self.state()?;
        Self::check_save_version(&state, saved)?;
        permission?;
        state.saved_calculation = saved.version.calculation;
        state.saved_recalculate_on_load = saved.recalculate_on_load;
        let old_results = mem::replace(&mut state.saved_results, saved.results.clone());
        state.saved_revision = saved.version.revision;
        let previous = mem::replace(&mut state.saved, saved.content.clone());
        drop(state);
        drop((previous, old_results));
        Ok(())
    }

    fn edit_base(&self, expected: Version) -> Result<(Snapshot, Content), ModelError> {
        self.require_write()?;
        let state = self.checked(expected)?;
        Ok((state.current.clone(), state.saved.clone()))
    }

    pub fn update_external(
        &self,
        expected: Version,
        key: &ExternalKey,
        value: Arc<[u8]>,
    ) -> Result<Snapshot, ModelError> {
        let (base, saved) = self.edit_base(expected)?;
        if base.model().external(key.id())? == Some(value.as_ref()) {
            base.model().check_external_input()?;
            return Ok(self.checked(expected)?.current.clone());
        }
        let revision = increment(expected.revision)?;
        let mut model = base.model().fork();
        model.external.insert(key.id(), Some(value));
        self.finish_edit(base, saved, revision, model, text::Edits::new())
    }

    pub fn edit(
        &self,
        expected: Version,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Snapshot, ModelError> {
        let (base, saved) = self.edit_base(expected)?;
        let revision = increment(expected.revision)?;
        let mut model = base.model().fork();
        let mut edits = text::Edits::new();
        apply(&mut Transaction(&mut model, &mut edits))?;
        self.finish_edit(base, saved, revision, model, edits)
    }

    fn finish_edit(
        &self,
        base: Snapshot,
        saved: Content,
        revision: u64,
        model: Model,
        edits: text::Edits,
    ) -> Result<Snapshot, ModelError> {
        let changes = ChangeSet::between(base.model(), &model);
        let paths = text::paths(&base, &model, edits);
        let content = if changes.is_empty() {
            base.content.clone()
        } else if saved.id != base.content_id() && model.same_content(&saved.model) {
            Content { paths, ..saved }
        } else {
            Content {
                paths,
                id: ContentId {
                    document: base.version.document,
                    generation: revision,
                },
                model: Arc::new(model),
            }
        };
        self.publish_edit(base, revision, content, changes, ChangeKind::Edit)
    }

    pub fn undo(&self, expected: Version) -> Result<Snapshot, ModelError> {
        self.travel(expected, ChangeKind::Undo)
    }

    pub fn redo(&self, expected: Version) -> Result<Snapshot, ModelError> {
        self.travel(expected, ChangeKind::Redo)
    }

    fn travel(&self, expected: Version, kind: ChangeKind) -> Result<Snapshot, ModelError> {
        self.require_write()?;
        let (base, target) = {
            let state = self.checked(expected)?;
            let target = match kind {
                ChangeKind::Undo => state.undo.last().ok_or(ModelError::NothingToUndo)?,
                ChangeKind::Redo => state.redo.last().ok_or(ModelError::NothingToRedo)?,
                _ => unreachable!(),
            };
            (state.current.clone(), target.clone())
        };
        let revision = increment(expected.revision)?;
        let changes = ChangeSet::between(base.model(), &target.model);
        self.publish_edit(base, revision, target, changes, kind)
    }

    fn publish_edit(
        &self,
        base: Snapshot,
        revision: u64,
        content: Content,
        mut changes: ChangeSet,
        kind: ChangeKind,
    ) -> Result<Snapshot, ModelError> {
        base.model()
            .check_changes(&content.model, &changes)
            .inspect_err(|error| {
                eprintln!(
                    "stage=edit_check kind={kind:?} revision={} code={error:?}",
                    base.version.revision
                );
            })?;
        let (external, results) = if changes.external.is_empty() {
            (
                base.version.external,
                base.retained_results(&content.model, &changes),
            )
        } else {
            base.model().check_external_input()?;
            let external = increment(base.version.external)?;
            // Expired calculations invalidate their consumers without editing formula cells.
            changes.cells.extend(base.results.keys().copied());
            changes.propagate(&[base.model()]);
            (external, OrdMap::new())
        };
        let next = Snapshot {
            version: Version {
                revision,
                external,
                ..base.version
            },
            previous: base.version,
            kind,
            content,
            results,
            recalculate_on_load: base.recalculate_on_load,
            changes: Arc::new(changes),
        };
        let mut state = self.checked(base.version)?;
        let mut discarded = Vec::new();
        match kind {
            ChangeKind::Edit if next.changes.is_empty() => {}
            ChangeKind::Edit => {
                state
                    .undo
                    .try_reserve(1)
                    .map_err(|_| ModelError::ResourceLimit)?;
                state.undo.push(base.content);
                discarded = mem::take(&mut state.redo);
            }
            ChangeKind::Undo => {
                state
                    .redo
                    .try_reserve(1)
                    .map_err(|_| ModelError::ResourceLimit)?;
                state.undo.pop().ok_or(ModelError::NothingToUndo)?;
                state.redo.push(base.content);
            }
            ChangeKind::Redo => {
                state
                    .undo
                    .try_reserve(1)
                    .map_err(|_| ModelError::ResourceLimit)?;
                state.redo.pop().ok_or(ModelError::NothingToRedo)?;
                state.undo.push(base.content);
            }
            _ => unreachable!(),
        }
        let next = publish(state, next);
        drop(discarded);
        Ok(next)
    }
}
