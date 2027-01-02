mod batch;
mod books;
mod calculation;
mod linked;
pub use linked::LinkedSheet;
mod loader;
mod recovery;
mod save;
pub(crate) mod text;
mod typing;
pub use batch::BatchEdit;
pub use text::{Affinity, EditTarget, TextAnchor, clusters};
use typing::Input;
pub use typing::Typing;
#[cfg(test)]
mod tests;
pub use calculation::{CalculatedValue, Calculation, CalculationState, LastResult};
pub use loader::{Loader, SettledTable, Settlement};
pub use save::{SaveState, UnwrittenCalculation};

use std::mem;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use perennial::OrdMap;

use crate::memory::{Category, Charge, Priority};
use crate::{
    CellAddress, CellMap, CellRange, CellSet, ChangeSet, DiagnosticKind, ExternalKey, Location,
    Model, ModelError, NEXT_ID, Object, ObjectId, SlideId, SlideSettings, Style, StyleId, allocate,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
    typing: Option<typing::Run>,
    paths: text::Paths,
    id: ContentId,
    model: Arc<Model>,
    held: books::Held,
}

#[derive(Clone)]
pub struct Snapshot {
    version: Version,
    previous: Version,
    kind: ChangeKind,
    content: Content,
    results: CellMap<CalculatedValue>,
    spills: OrdMap<CellAddress, crate::CellRange>,
    pending: CellSet,
    outcomes: CellMap<CalculationState>,
    unchecked_caches: bool,
    pub(crate) confirmed: CellSet,
    linked: OrdMap<crate::ExternalId, Arc<linked::Book>>,
    recalculate_on_load: Option<bool>,
    changes: Arc<ChangeSet>,
    // Set when a newer calculation replaces results that this snapshot still shows.
    lease: Arc<OnceLock<Charge>>,
}

impl Snapshot {
    pub fn version(&self) -> Version {
        self.version
    }

    pub fn previous_version(&self) -> Version {
        self.previous
    }

    /// The document this content comes from, also for a preview, which has a version of its own.
    pub fn origin(&self) -> DocumentId {
        self.previous.document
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

    /// Lay out a private edit without giving it a version that can be saved as the original.
    pub fn preview_edit(
        &self,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Self, ModelError> {
        self.preview(Input::Separate, apply)
    }

    /// The content for a new file. What the original file can only keep does not limit its changes,
    /// and the caller names what the new file leaves out.
    pub fn for_new_file(&self) -> Result<Self, ModelError> {
        self.model().check_complete()?;
        let mut model = self.model().fork();
        model.release();
        let mut output = self.clone();
        output.content.model = Arc::new(model);
        output.content.id = ContentId {
            document: DocumentId(allocate(&NEXT_ID)?),
            generation: 0,
        };
        output.content.typing = None;
        output.content.held = books::Held::default();
        Ok(output)
    }

    /// Preview what `Document::edit_generated` would publish.
    pub fn preview_generated(
        &self,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Self, ModelError> {
        self.preview(Input::Generated, apply)
    }

    /// The same content in the form that another format can hold.
    pub fn project(
        &self,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Self, ModelError> {
        self.preview(Input::Projection, apply)
    }

    fn preview(
        &self,
        input: Input,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Self, ModelError> {
        self.model().check_complete()?;
        let mut model = self.model().fork();
        if matches!(input, Input::Projection) {
            // It is saved in another format.
            model.format_rule = None;
        }
        input.apply(&mut model, &mut text::Edits::new(), apply)?;
        model.store_precision(self.model())?;
        let changes = ChangeSet::between(self.model(), &model);
        if changes.is_empty() {
            return Ok(self.clone());
        }
        let document = DocumentId(allocate(&NEXT_ID)?);
        let content = Content {
            typing: None,
            paths: text::Paths::new(),
            id: ContentId {
                document,
                generation: 0,
            },
            model: Arc::new(model),
            held: books::Held::default(),
        };
        let mut output =
            Document::prepare_edit(self, 0, content, changes, ChangeKind::Edit, &input)?;
        output.version.document = document;
        Ok(output)
    }
}

struct State {
    current: Snapshot,
    undo: Vec<Content>,
    redo: Vec<Content>,
    saved: Content,
    saved_revision: u64,
    saved_calculation: u64,
    saved_external: u64,
    saved_recalculate_on_load: Option<bool>,
    saved_pending: CellSet,
    saved_results: CellMap<CalculatedValue>,
    issued_calculation: u64,
    computing: Weak<calculation::Computing>,
}

fn publish(state: MutexGuard<'_, State>, next: Snapshot) -> Snapshot {
    publish_with(state, next, Charge::default())
}

fn publish_with(mut state: MutexGuard<'_, State>, next: Snapshot, room: Charge) -> Snapshot {
    state.computing = Weak::new();
    let previous = mem::replace(&mut state.current, next.clone());
    next.content.held.publish_results(&previous, &next, room);
    drop(state);
    drop(previous);
    next
}

pub struct Document {
    read_only: bool,
    state: Mutex<State>,
}

// Keep the fork private so a callback cannot take its IDs into another document.
pub struct Transaction<'a>(pub(crate) &'a mut Model, &'a mut text::Edits);

impl Transaction<'_> {
    /// Carries out one step, or takes all of it back when it fails.
    pub(crate) fn attempt<T>(
        &mut self,
        step: impl FnOnce(&mut Transaction<'_>) -> Result<T, ModelError>,
    ) -> Result<T, ModelError> {
        let (model, edits) = (self.0.fork(), self.1.clone());
        let result = step(self);
        if result.is_err() {
            (*self.0, *self.1) = (model, edits);
        }
        result
    }
}

impl Model {
    /// Changes a state that belongs to no document.
    pub(crate) fn change<T>(
        &mut self,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<T, ModelError>,
    ) -> Result<T, ModelError> {
        apply(&mut Transaction(self, &mut text::Edits::new()))
    }
}

impl Transaction<'_> {
    pub fn model(&self) -> &Model {
        self.0
    }

    pub fn set_drawing_style(
        &mut self,
        id: ObjectId,
        style: crate::DrawingStyle,
    ) -> Result<(), ModelError> {
        self.0.set_drawing_style(id, style)
    }

    pub fn insert_on_slide(
        &mut self,
        slide: SlideId,
        drawing: crate::Drawing,
    ) -> Result<ObjectId, ModelError> {
        self.0
            .admits(crate::NewContent::Drawing(&drawing, Some(slide)))?;
        self.0.insert_on_slide(slide, drawing)
    }

    pub fn insert(&mut self, object: Object) -> Result<ObjectId, ModelError> {
        self.admit_object(&object)?;
        let id = self.0.insert(object)?;
        self.mark_added(id);
        Ok(id)
    }

    /// Tells a new paragraph from those that the file has.
    pub(crate) fn mark_added(&mut self, id: ObjectId) {
        if let Some(entry) = self.0.objects.get_mut(&id) {
            entry.runs = crate::runs::Runs::added();
        }
    }

    /// See [`Model::replace_revisions`].
    pub fn replace_revisions(
        &mut self,
        id: ObjectId,
        revisions: Vec<crate::Revision>,
    ) -> Result<(), ModelError> {
        self.0.replace_revisions(id, revisions)
    }

    pub fn duplicate(&mut self, id: ObjectId) -> Result<ObjectId, ModelError> {
        self.0.duplicate(id)
    }

    pub fn replace(&mut self, id: ObjectId, object: Object) -> Result<(), ModelError> {
        self.admit_replacement(id, &object)?;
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

    pub fn set_paragraph_format(
        &mut self,
        id: ObjectId,
        format: crate::ParagraphFormat,
    ) -> Result<(), ModelError> {
        self.0.check_edit_target(EditTarget::Object(id))?;
        if self.0.paragraph_format(id)? != format {
            self.0.admits(crate::NewContent::Paragraph(&format))?;
        }
        self.0.set_paragraph_format(id, format)
    }

    pub fn record_text_formats(
        &mut self,
        id: ObjectId,
        formats: &[crate::TextFormat],
    ) -> Result<(), ModelError> {
        self.0.check_edit_target(EditTarget::Object(id))?;
        if matches!(self.0.object(id)?, Object::Paragraph(_)) {
            let props = self.0.paragraph_properties(id)?;
            for run in formats {
                props.check_content(id, &run.bytes)?;
            }
        }
        self.0.record_text_formats(id, formats)
    }

    pub fn set_text_format(
        &mut self,
        id: ObjectId,
        bytes: std::ops::Range<usize>,
        format: crate::Format,
    ) -> Result<(), ModelError> {
        self.0.check_edit_target(EditTarget::Object(id))?;
        self.0.admits(crate::NewContent::Text(&format))?;
        self.0.set_text_format(id, bytes, format)
    }

    pub fn set_style(&mut self, id: ObjectId, style: Option<StyleId>) -> Result<(), ModelError> {
        self.0.set_style(id, style)
    }

    /// Gives formula cells that moved or were rewritten the results they had before.
    pub fn keep_last_results(&mut self, results: Vec<calculation::LastResult>) {
        self.0.keep_last_results(results);
    }

    /// Keeps the last answer of a formula that this document may be unable to calculate.
    pub fn record_formula_cache(
        &mut self,
        cell: CellAddress,
        value: CalculatedValue,
    ) -> Result<(), ModelError> {
        let range = CellRange {
            table: cell.table,
            first_row: cell.row,
            first_column: cell.column,
            row_count: 1,
            column_count: 1,
        };
        self.0.record_formula_cache(range, Some(value))
    }

    pub fn insert_style(&mut self, style: Style) -> Result<StyleId, ModelError> {
        self.0.admits(crate::NewContent::PlainStyle)?;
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
        for &page in model.slides() {
            model.validate_animations(page)?;
        }
        for &id in model.objects.keys() {
            model.check_cells(id)?;
        }
        if !model.is_loading() {
            model.validate_revisions()?;
        }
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
            typing: None,
            paths: text::Paths::new(),
            id: ContentId {
                document,
                generation: 0,
            },
            model: Arc::new(model),
            held: books::Held::default(),
        };
        let current = Snapshot {
            version,
            previous: version,
            kind: ChangeKind::Initial,
            content: content.clone(),
            results: CellMap::new(),
            spills: OrdMap::new(),
            pending: CellSet::new(),
            outcomes: CellMap::new(),
            unchecked_caches: false,
            confirmed: CellSet::new(),
            linked: OrdMap::new(),
            recalculate_on_load: None,
            changes: Arc::default(),
            lease: Arc::default(),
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
                saved_external: 0,
                saved_recalculate_on_load: None,
                saved_pending: CellSet::new(),
                saved_results: CellMap::new(),
                issued_calculation: 0,
                computing: Weak::new(),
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
            || model.theme.is_some()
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
                typing: None,
                paths: text::Paths::new(),
                id: ContentId {
                    document: base.version.document,
                    generation: index as u64 + 1,
                },
                model: Arc::new(model.fork()),
                held: base.content.held.next(),
            };
            if index < cursor {
                undo.push(mem::replace(&mut content, prefix));
            } else {
                redo.push(prefix);
            }
        }
        let changes = ChangeSet::between(base.model(), &content.model);
        let growth =
            base.content
                .held
                .grow(base.model(), &content.model, &changes, Priority::Essential)?;
        let mut before = &content.model;
        for step in &redo {
            let added = ChangeSet::between(before, &step.model);
            step.held.retain_redo(before, &step.model, &added)?;
            before = &step.model;
        }
        redo.reverse();
        let next = Snapshot {
            version: Version {
                revision,
                ..base.version
            },
            previous: base.version,
            kind: ChangeKind::Restore,
            changes: Arc::new(changes),
            lease: Arc::default(),
            content,
            results: base.results,
            spills: base.spills,
            pending: base.pending,
            outcomes: base.outcomes,
            unchecked_caches: base.unchecked_caches,
            confirmed: CellSet::new(),
            linked: OrdMap::new(),
            recalculate_on_load: base.recalculate_on_load,
        };
        crate::tasks::commit(|| {
            let mut state = self.empty_for_restore()?;
            if let Some(growth) = growth {
                let current = &state.current.content.held;
                current.supersede(&next.content.held, growth, Category::Undo);
            }
            state.undo = undo;
            state.redo = redo;
            Ok(publish(state, next))
        })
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

    fn check_save_version(
        state: &State,
        saved: &Snapshot,
        oldest_external: u64,
    ) -> Result<(), ModelError> {
        if saved.version.document != state.current.version.document {
            return Err(ModelError::WrongDocument);
        }
        let external = saved.version.external;
        let newest = state.current.version.external;
        if external < oldest_external || external > newest {
            return Err(ModelError::StaleExternal {
                expected: external,
                actual: newest,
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
            Self::check_save_version(&state, snapshot, state.current.version.external)?;
            if state.saved_recalculate_on_load != snapshot.recalculate_on_load
                || state.saved_pending != snapshot.pending
            {
                return Ok(true);
            }
            (state.saved.clone(), state.saved_results.clone())
        };
        if snapshot.content_id() != saved.id && !snapshot.model().same_content(&saved.model) {
            return Ok(true);
        }
        Ok(snapshot.results_differ(&saved.model, &results))
    }

    pub fn mark_saved(&self, saved: &Snapshot) -> Result<(), ModelError> {
        self.move_save_point(saved, |state| state.current.version.external)
    }

    fn move_save_point(
        &self,
        saved: &Snapshot,
        oldest_external: fn(&State) -> u64,
    ) -> Result<(), ModelError> {
        self.require_write()?;
        let permission = saved.model().check_save();
        let mut state = self.state()?;
        Self::check_save_version(&state, saved, oldest_external(&state))?;
        permission?;
        let mut matches_current = false;
        while state.current.content.typing.is_some()
            && state.current.content_id() != saved.content_id()
        {
            let current = state.current.clone();
            drop(state);
            let same = current.model().same_content(saved.model());
            state = self.state()?;
            Self::check_save_version(&state, saved, oldest_external(&state))?;
            if state.current.version == current.version {
                matches_current = same;
                break;
            }
        }
        state.split_saved_input(saved)?;
        if matches_current && let Some(run) = &mut state.current.content.typing {
            run.closed = true;
        }
        state.saved_calculation = saved.version.calculation;
        state.saved_external = saved.version.external;
        state.saved_recalculate_on_load = saved.recalculate_on_load;
        state.saved_pending = saved.pending.clone();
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
        self.update_input(expected, key, value, None)
    }

    fn update_input(
        &self,
        expected: Version,
        key: &ExternalKey,
        value: Arc<[u8]>,
        book: Option<linked::Book>,
    ) -> Result<Snapshot, ModelError> {
        let (mut base, saved) = self.edit_base(expected)?;
        let unchanged = base.model().external(key.id())? == Some(value.as_ref());
        if unchanged {
            base.model().check_external_input()?;
            if book.is_none() || base.linked.contains_key(&key.id()) {
                return Ok(self.checked(expected)?.current.clone());
            }
        }
        if let Some(book) = book {
            if base.model().workbook_link(&book.index).is_none() {
                return Err(ModelError::InvalidLocation);
            }
            base.linked.insert(key.id(), Arc::new(book));
        } else {
            base.linked.remove(&key.id());
        }
        if unchanged {
            let mut next =
                base.refreshed(increment(expected.external)?, base.content.clone(), None);
            next.linked = base.linked;
            return crate::tasks::commit(|| Ok(publish(self.checked(expected)?, next)));
        }
        let revision = increment(expected.revision)?;
        let mut model = base.model().fork();
        model.external.insert(key.id(), Some(value));
        self.finish_edit(
            base,
            saved,
            revision,
            model,
            text::Edits::new(),
            Input::Separate,
        )
    }

    pub fn edit(
        &self,
        expected: Version,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Snapshot, ModelError> {
        self.edit_input(expected, Input::Separate, apply)
    }

    /// Publish an update, which may also write the paragraphs marked with `Model::report_generated`.
    pub fn edit_generated(
        &self,
        expected: Version,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Snapshot, ModelError> {
        self.edit_input(expected, Input::Generated, apply)
    }

    fn edit_input(
        &self,
        expected: Version,
        input: Input,
        apply: impl FnOnce(&mut Transaction<'_>) -> Result<(), ModelError>,
    ) -> Result<Snapshot, ModelError> {
        let (base, saved) = self.edit_base(expected)?;
        let revision = increment(expected.revision)?;
        let mut model = base.model().fork();
        let mut edits = text::Edits::new();
        input.apply(&mut model, &mut edits, apply)?;
        self.finish_edit(base, saved, revision, model, edits, input)
    }

    fn finish_edit(
        &self,
        base: Snapshot,
        saved: Content,
        revision: u64,
        mut model: Model,
        edits: text::Edits,
        input: Input,
    ) -> Result<Snapshot, ModelError> {
        model.store_precision(base.model())?;
        model.hold_fixed_paths(base.model())?;
        let changes = ChangeSet::between(base.model(), &model);
        let paths = text::paths(&base, &model, edits);
        let content = if changes.is_empty() {
            base.content.clone()
        } else if saved.id != base.content_id() && model.same_content(&saved.model) {
            Content { paths, ..saved }
        } else {
            Content {
                typing: None,
                paths,
                id: ContentId {
                    document: base.version.document,
                    generation: revision,
                },
                model: Arc::new(model),
                held: base.content.held.next(),
            }
        };
        let mut next =
            Self::prepare_edit(&base, revision, content, changes, ChangeKind::Edit, &input)?;
        let held = &base.content.held;
        let growth = held.grow(
            base.model(),
            next.model(),
            &next.changes,
            Priority::Ordinary,
        )?;
        crate::tasks::commit(|| {
            let mut state = self.checked(base.version)?;
            if next.changes.is_empty() {
                next.content.typing = state.current.content.typing;
                return Ok(publish(state, next));
            }
            let mut category = Category::Snapshot;
            if !state.record_input(&mut next, input) {
                category = Category::Undo;
                state
                    .undo
                    .try_reserve(1)
                    .map_err(|_| ModelError::ResourceLimit)?;
                let previous = state.current.content.clone();
                state.undo.push(previous);
            }
            if let Some(growth) = growth {
                held.supersede(&next.content.held, growth, category);
            }
            let discarded = mem::take(&mut state.redo);
            for step in &discarded {
                step.held.retag(Category::Snapshot);
            }
            let next = publish(state, next);
            drop(discarded);
            Ok(next)
        })
    }

    pub fn can_undo(&self, expected: Version) -> Result<bool, ModelError> {
        Ok(!self.checked(expected)?.undo.is_empty())
    }

    pub fn can_redo(&self, expected: Version) -> Result<bool, ModelError> {
        Ok(!self.checked(expected)?.redo.is_empty())
    }

    pub fn undo(&self, expected: Version) -> Result<Snapshot, ModelError> {
        self.travel(expected, ChangeKind::Undo)
    }

    pub fn redo(&self, expected: Version) -> Result<Snapshot, ModelError> {
        self.travel(expected, ChangeKind::Redo)
    }

    fn travel(&self, expected: Version, kind: ChangeKind) -> Result<Snapshot, ModelError> {
        self.require_write()?;
        loop {
            let (base, target, saved_revision) = {
                let state = self.checked(expected)?;
                let target = match kind {
                    ChangeKind::Undo => state.undo.last().ok_or(ModelError::NothingToUndo)?,
                    ChangeKind::Redo => state.redo.last().ok_or(ModelError::NothingToRedo)?,
                    _ => unreachable!(),
                };
                (state.current.clone(), target.clone(), state.saved_revision)
            };
            let revision = increment(expected.revision)?;
            let changes = ChangeSet::between(base.model(), &target.model);
            let growth = base
                .content
                .held
                .travel(base.model(), &target.model, &changes);
            // Each step passed its own check, so the history may cross updates of generated text.
            let next =
                Self::prepare_edit(&base, revision, target, changes, kind, &Input::Generated)?;
            let published = crate::tasks::commit(|| {
                let mut state = self.checked(expected)?;
                if state.saved_revision != saved_revision {
                    return Ok::<_, ModelError>(None);
                }
                let State { undo, redo, .. } = &mut *state;
                let (from, to, error) = match kind {
                    ChangeKind::Undo => (undo, redo, ModelError::NothingToUndo),
                    ChangeKind::Redo => (redo, undo, ModelError::NothingToRedo),
                    _ => unreachable!(),
                };
                to.try_reserve(1).map_err(|_| ModelError::ResourceLimit)?;
                from.pop().ok_or(error)?;
                if let Some(growth) = growth {
                    let held = &base.content.held;
                    held.supersede(&next.content.held, growth, Category::Undo);
                }
                to.push(base.content);
                Ok(Some(publish(state, next)))
            })?;
            if let Some(snapshot) = published {
                return Ok(snapshot);
            }
        }
    }

    fn prepare_edit(
        base: &Snapshot,
        revision: u64,
        content: Content,
        mut changes: ChangeSet,
        kind: ChangeKind,
        input: &Input,
    ) -> Result<Snapshot, ModelError> {
        let (from, to) = if kind == ChangeKind::Undo {
            (content.model.as_ref(), base.model())
        } else {
            (base.model(), content.model.as_ref())
        };
        let checked = input.check(from, to, &changes);
        checked.inspect_err(|error| {
            eprintln!(
                "stage=edit_check kind={kind:?} revision={} code={error:?}",
                base.version.revision
            );
        })?;
        let config = content.model.calculation_settings();
        let changed_precision = !config.full_precision && changes.cells.iter().any(|cell| {
            matches!((base.model().object(cell.table), content.model.object(cell.table)), (Ok(Object::Table(a)), Ok(Object::Table(b))) if a.number_format(cell.row,cell.column) != b.number_format(cell.row,cell.column))
        });
        let inputs_changed = changes.workbook || changed_precision || changes.cells.iter().any(|cell|{
            !matches!((base.model().object(cell.table),content.model.object(cell.table)),(Ok(Object::Table(old)),Ok(Object::Table(new))) if old.same_value(new,cell.row,cell.column))
        })
            || !changes.external.is_empty()
            || changes
                .removed
                .iter()
                .any(|id| matches!(base.model().object(*id), Ok(Object::Table(_))))
            || changes
                .inserted
                .iter()
                .any(|id| matches!(content.model.object(*id), Ok(Object::Table(_))))
            || changes.updated.iter().any(|&id|{
                match (base.model().object(id),content.model.object(id)){
                    (Ok(Object::Table(a)),Ok(Object::Table(b)))=>a.rows()!=b.rows()||a.columns()!=b.columns(),
                    (Ok(Object::Table(_)),_)|(_,Ok(Object::Table(_)))=>true,
                    _=>false,
                }
            });
        let confirmed = if inputs_changed {
            if changes.external.is_empty() && !base.confirmed.is_empty() {
                let expired = ChangeSet::readers(base.model(), &base.confirmed);
                changes.invalidated.extend(
                    expired
                        .into_iter()
                        .filter(|id| matches!(base.model().object(*id), Ok(Object::Chart(_)))),
                );
            }
            CellSet::new()
        } else {
            base.confirmed.clone()
        };
        let links_changed = base.model().workbook.links != content.model.workbook.links
            || (!base.linked.is_empty()
                && base.model().calculation_settings().date_system != config.date_system);
        let mut linked = base.linked.clone();
        if links_changed {
            linked.clear();
        } else if kind != ChangeKind::Edit {
            for key in &changes.external {
                linked.remove(key);
            }
        }
        let (external, mut results) = if changes.external.is_empty() && !links_changed {
            (
                base.version.external,
                base.retained_results(&content.model, &changes),
            )
        } else {
            base.model().check_external_input()?;
            let external = increment(base.version.external)?;
            // Expired calculations invalidate their consumers without editing formula cells.
            changes.cells.extend(base.results.keys());
            changes.propagate(&[base.model()]);
            (external, CellMap::new())
        };
        let spills = base.retain_spills(&content.model, &mut results, &mut changes);
        let (pending, outcomes) = if inputs_changed {
            base.expire(&content.model, &results, Some(&changes))
        } else {
            (base.pending.clone(), base.outcomes.clone())
        };
        let deferred_removed = base.recalculate_on_load == Some(true)
            && !base.pending.is_empty()
            && pending.is_empty();
        let recalculate_on_load = if deferred_removed
            || config.full_calc_on_load != base.model().calculation_settings().full_calc_on_load
        {
            None
        } else {
            base.recalculate_on_load
        };
        Ok(Snapshot {
            pending,
            outcomes,
            unchecked_caches: inputs_changed || base.unchecked_caches,
            spills,
            version: Version {
                revision,
                external,
                ..base.version
            },
            previous: base.version,
            kind,
            content,
            results,
            confirmed,
            linked,
            recalculate_on_load,
            changes: Arc::new(changes),
            lease: Arc::default(),
        })
    }
}
