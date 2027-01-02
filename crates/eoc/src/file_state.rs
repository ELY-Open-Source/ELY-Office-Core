use std::fs::File;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use crate::model::{
    ContentId, DiagnosticKind, DocumentId, ModelError, Snapshot, UnwrittenCalculation, Version,
};
use crate::storage::Bound;
use crate::table::pivot::{self, Cramped};
use crate::{
    EditTarget, FileError, FileFormat, Input, SaveTarget, Session, Source, WorkbookSaveError,
};

static NEXT_SAVE: AtomicU64 = AtomicU64::new(1);

/// Volume and file number, so aliases of one file compare equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileIdentity {
    pub volume: u64,
    pub file: u128,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Fingerprint {
    pub length: u64,
    pub digest: [u8; 32],
}

/// The file behind the save point, measured by the storage layer that owns its handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileTarget {
    pub identity: FileIdentity,
    pub fingerprint: Fingerprint,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Original,
    NewFile,
    ReadOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilePhase {
    Loading,
    Ready,
    Saving {
        version: Version,
        content: ContentId,
    },
    CommitUnknown {
        version: Version,
        content: ContentId,
    },
    Conflict,
    Failed(WorkbookSaveError),
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputKind {
    Edit,
    Composition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PendingInput {
    pub version: Version,
    pub target: EditTarget,
    pub kind: InputKind,
}

struct InputRecord {
    input: PendingInput,
    changed: AtomicBool,
}

/// Uncommitted text. Dropping the buffer discards it from the document state.
pub struct InputBuffer {
    record: Arc<InputRecord>,
    initial: String,
    text: String,
}

impl InputBuffer {
    pub fn version(&self) -> Version {
        self.record.input.version
    }

    pub fn target(&self) -> EditTarget {
        self.record.input.target
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: &str) {
        text.clone_into(&mut self.text);
        self.record
            .changed
            .store(self.text != self.initial, Ordering::Release);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileState {
    pub version: Version,
    pub content: ContentId,
    pub saved: Version,
    pub saved_content: ContentId,
    pub edited: bool,
    pub inputs: Vec<PendingInput>,
    pub phase: FilePhase,
    pub access: Access,
    pub target: Option<FileTarget>,
}

impl FileState {
    pub fn is_modified(&self) -> bool {
        self.edited || !self.inputs.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SaveId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Committed(FileTarget),
    Failed(WorkbookSaveError),
    Cancelled,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveReport {
    pub saved: Version,
    pub current: Version,
    pub modified: bool,
    /// Pivot reports of an older file that lacked cells. The saved file has them where there was room.
    /// The open document keeps its cells where they are.
    pub reports: Vec<Cramped>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SaveStateError {
    File(FileError),
    Busy(Version),
    CommitUnknown(Version),
    UnknownSave,
}

impl From<FileError> for SaveStateError {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}

impl From<ModelError> for SaveStateError {
    fn from(error: ModelError) -> Self {
        Self::File(FileError::Model(error))
    }
}

struct ActiveSave {
    id: SaveId,
    snapshot: Snapshot,
    unknown: bool,
    reports: Vec<Cramped>,
}

impl ActiveSave {
    fn phase(&self) -> FilePhase {
        let version = self.snapshot.version();
        let content = self.snapshot.content_id();
        if self.unknown {
            FilePhase::CommitUnknown { version, content }
        } else {
            FilePhase::Saving { version, content }
        }
    }
}

/// The save of a document that was closed before its result was known.
pub(super) struct Settling {
    save: ActiveSave,
    target: Option<FileTarget>,
    current: Snapshot,
    saved: Version,
    modified: bool,
    inputs: bool,
}

impl Settling {
    fn report(&self, committed: bool) -> SaveReport {
        let (saved, modified) = if committed {
            let written = &self.save.snapshot;
            (written.version(), !self.current.same_content(written))
        } else {
            (self.saved, self.modified)
        };
        SaveReport {
            saved,
            current: self.current.version(),
            modified: modified || self.inputs,
            reports: if committed {
                self.save.reports.clone()
            } else {
                Vec::new()
            },
        }
    }
}

#[derive(Default)]
pub(super) struct FileRecord {
    pub(super) target: Option<FileTarget>,
    write_denied: bool,
    conflict: bool,
    failure: Option<WorkbookSaveError>,
    saving: Option<ActiveSave>,
    inputs: Mutex<Vec<Weak<InputRecord>>>,
}

impl FileRecord {
    pub(super) fn record_load(&mut self, result: Result<(), FileError>) {
        match result {
            Ok(()) => self.failure = None,
            // A late or foreign batch says nothing about this document.
            Err(FileError::StaleLoad | FileError::Model(ModelError::WrongDocument)) => {}
            Err(error) => self.failure = Some(error.into()),
        }
    }

    fn phase(&self, loading: bool) -> FilePhase {
        if let Some(save) = &self.saving {
            save.phase()
        } else if self.conflict {
            FilePhase::Conflict
        } else if let Some(error) = &self.failure {
            FilePhase::Failed(error.clone())
        } else if loading {
            FilePhase::Loading
        } else {
            FilePhase::Ready
        }
    }

    fn pending_inputs(&self) -> Result<Vec<PendingInput>, ModelError> {
        let mut inputs = self.inputs.lock().map_err(|_| ModelError::InternalError)?;
        inputs.retain(|input| input.strong_count() > 0);
        Ok(inputs
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|input| input.changed.load(Ordering::Acquire))
            .map(|input| input.input)
            .collect())
    }
}

impl Session<'_> {
    /// The state of a file. A document closed during a save is `Closed` once that save is settled.
    pub fn file_phase(&self, id: DocumentId) -> Result<FilePhase, ModelError> {
        if let Some(settling) = self.settling.get(&id) {
            return Ok(settling.save.phase());
        }
        if self.closed.contains(&id) {
            return Ok(FilePhase::Closed);
        }
        let open = self.lookup(id)?;
        let snapshot = open.document.snapshot()?;
        let loading = snapshot
            .model()
            .diagnostics()
            .any(|d| d.kind == DiagnosticKind::Loading);
        Ok(open.file.phase(loading))
    }

    pub fn file_state(&self, id: DocumentId) -> Result<FileState, ModelError> {
        let open = self.lookup(id)?;
        let state = open.document.save_state()?;
        let access = if open.document.is_read_only() {
            Access::ReadOnly
        } else if (open.source.is_none() && open.bound.is_none()) || open.file.write_denied {
            Access::NewFile
        } else {
            Access::Original
        };
        Ok(FileState {
            version: state.version,
            content: state.content,
            saved: state.saved,
            saved_content: state.saved_content,
            edited: state.modified,
            inputs: open.file.pending_inputs()?,
            phase: self.file_phase(id)?,
            access,
            target: open.file.target,
        })
    }

    pub fn unwritten_calculation(
        &self,
        id: DocumentId,
    ) -> Result<UnwrittenCalculation, ModelError> {
        self.document(id)?.unwritten_calculation()
    }

    pub fn buffer_input(
        &self,
        expected: Version,
        target: EditTarget,
        initial: &str,
    ) -> Result<InputBuffer, ModelError> {
        self.track_input(expected, target, InputKind::Edit, initial)
    }

    pub(super) fn track_input(
        &self,
        expected: Version,
        target: EditTarget,
        kind: InputKind,
        initial: &str,
    ) -> Result<InputBuffer, ModelError> {
        let open = self.lookup(expected.document)?;
        if open.document.is_read_only() {
            return Err(ModelError::ReadOnly);
        }
        open.document
            .checked_snapshot(expected)?
            .model()
            .check_edit_target(target)?;
        let record = Arc::new(InputRecord {
            input: PendingInput {
                version: expected,
                target,
                kind,
            },
            changed: AtomicBool::new(false),
        });
        let mut inputs = open
            .file
            .inputs
            .lock()
            .map_err(|_| ModelError::InternalError)?;
        inputs.retain(|input| input.strong_count() > 0);
        inputs
            .try_reserve(1)
            .map_err(|_| ModelError::ResourceLimit)?;
        inputs.push(Arc::downgrade(&record));
        Ok(InputBuffer {
            record,
            initial: initial.to_owned(),
            text: initial.to_owned(),
        })
    }

    /// What has to outlive a document whose save is still running.
    pub(super) fn unsettled(&self, id: DocumentId) -> Result<Option<Settling>, ModelError> {
        let open = self.lookup(id)?;
        let Some(save) = &open.file.saving else {
            return Ok(None);
        };
        let state = open.document.save_state()?;
        Ok(Some(Settling {
            save: ActiveSave {
                snapshot: save.snapshot.clone(),
                reports: save.reports.clone(),
                ..*save
            },
            target: open.file.target,
            current: open.document.snapshot()?,
            saved: state.saved,
            modified: state.modified,
            inputs: !open.file.pending_inputs()?.is_empty(),
        }))
    }

    /// The document that holds this file for writing. A closed one still does until its save is settled.
    pub(super) fn find_writer(&self, file: &File) -> Result<Option<DocumentId>, FileError> {
        let identity = FileTarget::identify(file)?;
        let held = |target: Option<FileTarget>| target.is_some_and(|t| t.identity == identity);
        if self.settling.values().any(|closed| held(closed.target)) {
            return Err(FileError::Io(std::io::ErrorKind::ResourceBusy));
        }
        Ok(self.find_file(identity))
    }

    /// As `find_writer`, for a caller that has to prove that it may read the file.
    pub(super) fn find_opened(&self, source: &Source<'_>) -> Result<Option<DocumentId>, FileError> {
        let found = self.find_writer(source.file)?;
        if let Some(id) = found {
            self.package(id)?.check_credential(source.credential)?;
        }
        Ok(found)
    }

    fn file_record(&mut self, id: DocumentId) -> Result<&mut FileRecord, ModelError> {
        Ok(&mut self
            .documents
            .get_mut(&id)
            .ok_or(ModelError::WrongDocument)?
            .file)
    }

    pub fn set_file_target(
        &mut self,
        id: DocumentId,
        target: FileTarget,
    ) -> Result<(), ModelError> {
        self.file_record(id)?.target = Some(target);
        Ok(())
    }

    pub fn set_target_writable(
        &mut self,
        id: DocumentId,
        writable: bool,
    ) -> Result<(), ModelError> {
        self.file_record(id)?.write_denied = !writable;
        Ok(())
    }

    pub fn record_load_failure(
        &mut self,
        id: DocumentId,
        error: FileError,
    ) -> Result<(), ModelError> {
        self.file_record(id)?.record_load(Err(error));
        Ok(())
    }

    /// Compare the file with the opened bytes and make a difference visible as a conflict.
    pub fn observe_source(&mut self, id: DocumentId, current: &File) -> Result<(), FileError> {
        let result = self.check_source(id, current);
        let record = self.file_record(id)?;
        match result {
            Ok(()) => record.conflict = false,
            Err(FileError::SourceChanged) => {
                eprintln!("stage=source_conflict document={id:?}");
                record.conflict = true;
            }
            Err(_) => {}
        }
        result
    }

    /// The pivot reports of an XLSX file from an older version that lack cells which Excel needs, with the
    /// first cell in the way of each. To show when the file is opened, and after it was encoded.
    pub fn cramped_reports(&self, snapshot: &Snapshot) -> Result<Vec<Cramped>, FileError> {
        let input = self.input(snapshot.version().document)?;
        let book = matches!(
            input,
            Input::Document(FileFormat::Xlsx(_)) | Input::Template(FileFormat::Xlsx(_))
        );
        Ok(if book {
            pivot::cramped(snapshot)
        } else {
            Vec::new()
        })
    }

    /// Start a save that moves the save point. Copies, exports and recovery points do not use it.
    pub fn begin_save(
        &mut self,
        snapshot: &Snapshot,
        target: SaveTarget,
    ) -> Result<SaveId, SaveStateError> {
        let version = snapshot.version();
        let state = self.file_state(version.document)?;
        match state.phase {
            FilePhase::Saving { version, .. } => return Err(SaveStateError::Busy(version)),
            FilePhase::CommitUnknown { version, .. } => {
                return Err(SaveStateError::CommitUnknown(version));
            }
            FilePhase::Conflict if target == SaveTarget::Original => {
                return Err(FileError::SourceChanged.into());
            }
            _ => {}
        }
        match state.access {
            Access::ReadOnly => return Err(FileError::ReadOnly.into()),
            Access::NewFile if target == SaveTarget::Original => {
                return Err(FileError::NeedsNewFile.into());
            }
            _ => {}
        }
        self.document(version.document)?.check_commit(snapshot)?;
        let id = SaveId(
            NEXT_SAVE
                .try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1))
                .map_err(|_| ModelError::IdExhausted)?,
        );
        let reports = self.cramped_reports(snapshot)?;
        let record = self.file_record(version.document)?;
        record.failure = None;
        record.saving = Some(ActiveSave {
            id,
            snapshot: snapshot.clone(),
            unknown: false,
            reports,
        });
        Ok(id)
    }

    /// Settle a save. After `Unknown` the same ID stays open until a later call gives the result.
    pub fn finish_save(
        &mut self,
        document: DocumentId,
        id: SaveId,
        outcome: SaveOutcome,
    ) -> Result<SaveReport, SaveStateError> {
        self.settle_save(document, id, outcome, None)
    }

    pub(super) fn saving_version(
        &self,
        document: DocumentId,
        id: SaveId,
    ) -> Result<Version, SaveStateError> {
        let saving = match self.settling.get(&document) {
            Some(settling) => Some(&settling.save),
            None => self.lookup(document)?.file.saving.as_ref(),
        };
        saving
            .filter(|save| save.id == id)
            .map(|save| save.snapshot.version())
            .ok_or(SaveStateError::UnknownSave)
    }

    pub(super) fn settle_save(
        &mut self,
        document: DocumentId,
        id: SaveId,
        outcome: SaveOutcome,
        bound: Option<Bound>,
    ) -> Result<SaveReport, SaveStateError> {
        if let Some(settling) = self.settling.get_mut(&document) {
            if settling.save.id != id {
                return Err(SaveStateError::UnknownSave);
            }
            let report = settling.report(matches!(outcome, SaveOutcome::Committed(_)));
            if outcome == SaveOutcome::Unknown {
                settling.save.unknown = true;
            } else {
                self.settling.remove(&document);
            }
            return Ok(report);
        }
        let open = self
            .documents
            .get_mut(&document)
            .ok_or(ModelError::WrongDocument)?;
        let record = &mut open.file;
        let mut save = record
            .saving
            .take_if(|save| save.id == id)
            .ok_or(SaveStateError::UnknownSave)?;
        let revision = save.snapshot.version().revision;
        let mut reports = Vec::new();
        match outcome {
            SaveOutcome::Committed(target) => {
                reports.append(&mut save.reports);
                record.target = Some(target);
                open.bound = bound;
                record.write_denied = false;
                record.conflict = false;
                open.document.record_commit(&save.snapshot)?;
            }
            SaveOutcome::Failed(error) => {
                eprintln!("stage=save_failed revision={revision} code={error:?}");
                if error == WorkbookSaveError::File(FileError::SourceChanged) {
                    record.conflict = true;
                } else {
                    record.failure = Some(error);
                }
            }
            SaveOutcome::Cancelled => {}
            SaveOutcome::Unknown => {
                eprintln!("stage=save_unknown revision={revision}");
                save.unknown = true;
                record.saving = Some(save);
            }
        }
        let state = open.document.save_state()?;
        Ok(SaveReport {
            saved: state.saved,
            current: state.version,
            modified: state.modified || !open.file.pending_inputs()?.is_empty(),
            reports,
        })
    }
}
