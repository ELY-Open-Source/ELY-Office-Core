use std::fs::File;
use std::io;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc_table::calculation::{Calculator, Report};
use eoc_table::eval::Context;

use super::{
    Bound, CommitError, ConflictReason, Purpose, Receipt, Resolution, SaveError, Settled, Storage,
    Target, Write, sys,
};
use crate::model::tasks::TaskSpec;
use crate::model::{DocumentId, ModelError, Snapshot, Version};
use crate::{
    EncodedOutput, Engine, EngineError, FileError, FileIdentity, Fingerprint, OutputTarget, Queue,
    SaveId, SaveOutcome, SavePlan, SaveReport, SaveStateError, SaveTarget, Session, Source, Task,
    TaskError, WorkbookSaveError,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReloadError {
    File(FileError),
    Unsaved(Version),
}

impl From<FileError> for ReloadError {
    fn from(error: FileError) -> Self {
        Self::File(error)
    }
}

impl From<ModelError> for ReloadError {
    fn from(error: ModelError) -> Self {
        Self::File(FileError::Model(error))
    }
}

fn failed(error: FileError) -> SaveOutcome {
    SaveOutcome::Failed(error.into())
}

fn conflict_outcome(reason: ConflictReason, purpose: Purpose) -> SaveOutcome {
    use ConflictReason::{
        Appeared, Busy, Changed, ConditionUnavailable, DirectoryChanged, HardLinked, Missing,
        Replaced,
    };
    failed(match reason {
        Busy => FileError::Io(io::ErrorKind::ResourceBusy),
        HardLinked | ConditionUnavailable => FileError::NeedsNewFile,
        Changed | Replaced | Missing | DirectoryChanged if purpose == Purpose::Save => {
            FileError::SourceChanged
        }
        // The path being taken over is not the document's own file yet.
        Changed | Replaced | Appeared => FileError::Io(io::ErrorKind::AlreadyExists),
        Missing | DirectoryChanged => FileError::Io(io::ErrorKind::NotFound),
    })
}

impl From<&SaveError> for SaveOutcome {
    fn from(error: &SaveError) -> Self {
        match error {
            SaveError::File(error) => failed(*error),
            SaveError::Workbook(error) => Self::Failed((**error).clone()),
            SaveError::Conflict(reason) => conflict_outcome(*reason, Purpose::Save),
            SaveError::Cancelled => Self::Cancelled,
            SaveError::WrongTarget
            | SaveError::WrongPurpose
            | SaveError::AlreadyOpen(_)
            | SaveError::ExtensionConflict { .. } => failed(FileError::NeedsNewFile),
            SaveError::RandomUnavailable => failed(ModelError::InternalError.into()),
        }
    }
}

impl From<&Result<Receipt, CommitError>> for SaveOutcome {
    fn from(result: &Result<Receipt, CommitError>) -> Self {
        match result {
            Ok(receipt) => Self::Committed(receipt.bound.target),
            Err(CommitError::Conflict(conflict)) => {
                conflict_outcome(conflict.reason, conflict.write.purpose)
            }
            Err(CommitError::Cancelled) => Self::Cancelled,
            Err(CommitError::CommitUnknown { .. }) => Self::Unknown,
            Err(CommitError::Unsettled { .. } | CommitError::Superseded { .. }) => {
                failed(FileError::SourceChanged)
            }
            Err(CommitError::Io { kind, .. }) => failed(FileError::Io(*kind)),
            Err(CommitError::Refused(error)) => failed(FileError::Model(*error)),
            Err(CommitError::InternalError) => failed(ModelError::InternalError.into()),
        }
    }
}

impl From<&Settled> for SaveOutcome {
    fn from(settled: &Settled) -> Self {
        match (settled.resolution, &settled.bound) {
            (Resolution::Committed, Some(bound)) => Self::Committed(bound.target),
            (Resolution::NotCommitted, _) => Self::Cancelled,
            _ => Self::Unknown,
        }
    }
}

fn save_target(purpose: Purpose) -> SaveTarget {
    if purpose == Purpose::Save {
        SaveTarget::Original
    } else {
        SaveTarget::NewFile
    }
}

impl Engine {
    /// Commit in a task that goes on without its handle and after its document is closed.
    /// Cancelling works as for `Storage::commit`.
    pub fn commit_write(
        &self,
        queue: Queue,
        storage: Arc<Storage>,
        write: Write,
    ) -> Result<Task<Receipt, CommitError>, EngineError> {
        let spec = TaskSpec::new(queue)
            .io()
            .document(write.version().document)
            .detached();
        self.start(spec, move |context| {
            storage
                .commit(write, context.cancel_flag())
                .map_err(|error| match error {
                    CommitError::Cancelled => TaskError::Cancelled,
                    error => TaskError::Failed(error),
                })
        })
    }
}

impl<'a> Session<'a> {
    /// The document already open on this file, whatever path was used to reach it.
    pub fn find_open(&self, file: &File) -> io::Result<Option<DocumentId>> {
        Ok(self.find_file(sys::facts(file)?.id))
    }

    pub(crate) fn find_file(&self, identity: FileIdentity) -> Option<DocumentId> {
        self.documents
            .iter()
            .find(|(_, open)| open.file.target.is_some_and(|t| t.identity == identity))
            .map(|(&id, _)| id)
    }

    /// The file this document was last committed to in this session.
    pub fn saved_file(&self, id: DocumentId) -> Result<Option<&Bound>, ModelError> {
        Ok(self.lookup(id)?.bound.as_ref())
    }

    fn authorize_write(
        &self,
        id: DocumentId,
        purpose: Purpose,
        target: &Target,
    ) -> Result<(), SaveError> {
        if purpose != Purpose::Save {
            return match target.pinned.as_ref().and_then(|p| self.find_file(p.id)) {
                Some(owner) => Err(SaveError::AlreadyOpen(owner)),
                None => Ok(()),
            };
        }
        let own = self
            .lookup(id)?
            .file
            .target
            .ok_or(FileError::NeedsNewFile)?;
        let pinned = target.pinned.as_ref().ok_or(SaveError::WrongTarget)?;
        if pinned.id != own.identity {
            return Err(SaveError::Conflict(ConflictReason::Replaced));
        }
        if pinned.fingerprint != own.fingerprint {
            return Err(SaveError::Conflict(ConflictReason::Changed));
        }
        Ok(())
    }

    fn finish_plan(
        &self,
        snapshot: &Snapshot,
        purpose: Purpose,
        target: Target,
        plan: SavePlan,
    ) -> Result<Option<Write>, SaveError> {
        let SavePlan::Write(bytes) = plan else {
            return Ok(None);
        };
        let document = snapshot.version().document;
        let package = self.package(document)?;
        let found = self.commit(document, || package.check_written(&bytes))?;
        let extension = Some(found.input.extension());
        let after = Fingerprint::of(&bytes);
        Write::new(purpose, snapshot, (bytes, after), extension, target, None).map(Some)
    }

    /// Take over an output the engine has encoded. `None` means the file is already current.
    pub fn plan_output(
        &self,
        output: EncodedOutput,
        purpose: Purpose,
        target: Target,
    ) -> Result<Option<Write>, SaveError> {
        let document = output.snapshot.version().document;
        self.on_slot(Some(document), || {
            self.adopt_output(output, purpose, target)
        })?
    }

    fn adopt_output(
        &self,
        output: EncodedOutput,
        purpose: Purpose,
        target: Target,
    ) -> Result<Option<Write>, SaveError> {
        let EncodedOutput {
            plan,
            content,
            fingerprint,
            snapshot,
            memory,
        } = output;
        // A converted file is not in the format this document would write to it next time.
        let suitable = match plan.target {
            OutputTarget::Original => purpose == Purpose::Save,
            OutputTarget::NewFile => purpose != Purpose::Save,
            OutputTarget::Convert { .. } => !purpose.owns_target(),
        };
        if !suitable {
            return Err(SaveError::WrongPurpose);
        }
        let document = snapshot.version().document;
        self.authorize_write(document, purpose, &target)?;
        let (SavePlan::Write(bytes), Some(after)) = (content, fingerprint) else {
            return Ok(None);
        };
        let package = self.package(document)?;
        let found = self.commit(document, || package.check_written(&bytes))?;
        let extension = Some(found.input.extension());
        Write::new(
            purpose,
            &snapshot,
            (bytes, after),
            extension,
            target,
            memory,
        )
        .map(Some)
    }

    /// Check and encode the committed content only. `None` means the file is already current.
    pub fn plan_write(
        &self,
        snapshot: &Snapshot,
        purpose: Purpose,
        target: Target,
    ) -> Result<Option<Write>, SaveError> {
        let document = snapshot.version().document;
        self.authorize_write(document, purpose, &target)?;
        self.on_slot(Some(document), || {
            let plan = self.prepare_save(snapshot, save_target(purpose))?;
            self.finish_plan(snapshot, purpose, target, plan)
        })?
    }

    /// As `plan_write`, after the calculation that saving this workbook requires.
    pub fn plan_workbook_write(
        &self,
        expected: Version,
        purpose: Purpose,
        target: Target,
        calculator: &mut Calculator,
        context: Context,
        cancel: Arc<AtomicBool>,
    ) -> Result<(Report, Option<Write>), SaveError> {
        self.authorize_write(expected.document, purpose, &target)?;
        self.on_slot(Some(expected.document), || {
            let (report, plan) = self
                .prepare_workbook_save(expected, save_target(purpose), calculator, context, cancel)
                .map_err(|error| match error {
                    WorkbookSaveError::File(error) => error.into(),
                    other => SaveError::Workbook(Box::new(other)),
                })?;
            let write = self.finish_plan(&report.snapshot, purpose, target, plan)?;
            Ok((report, write))
        })?
    }

    /// Enter the saving phase. Copies, exports and recovery points have none and return `None`.
    pub fn begin_write(&mut self, write: &Write) -> Result<Option<SaveId>, SaveStateError> {
        if !write.purpose.owns_target() {
            return Ok(None);
        }
        let snapshot = write.snapshot.as_ref().ok_or(ModelError::WrongDocument)?;
        self.begin_save(snapshot, save_target(write.purpose))
            .map(Some)
    }

    /// Settle a save with its commit result and bind the document to the file it now lives in.
    pub fn finish_write(
        &mut self,
        document: DocumentId,
        id: SaveId,
        result: &Result<Receipt, CommitError>,
    ) -> Result<SaveReport, SaveStateError> {
        let mut bound = None;
        if let Ok(receipt) = result {
            if receipt.version() != self.saving_version(document, id)? {
                return Err(SaveStateError::UnknownSave);
            }
            bound = Some(receipt.bound.clone());
        }
        self.settle_save(document, id, result.into(), bound)
    }

    /// Settle a save whose commit was unknown, from a later look at its record.
    pub fn finish_settled(
        &mut self,
        document: DocumentId,
        id: SaveId,
        settled: &Settled,
    ) -> Result<SaveReport, SaveStateError> {
        let version = self.saving_version(document, id)?;
        if (settled.revision, settled.calculation) != (version.revision, version.calculation) {
            return Err(SaveStateError::UnknownSave);
        }
        self.settle_save(document, id, settled.into(), settled.bound.clone())
    }

    /// Replace a document by what is now on disk. Unsaved work must first be in a copy.
    pub fn reload(
        &mut self,
        id: DocumentId,
        source: Source<'a>,
        preserved: Option<&Receipt>,
    ) -> Result<DocumentId, ReloadError> {
        let buffered = !self.file_state(id)?.inputs.is_empty();
        let document = self.document(id)?;
        let current = document.snapshot()?;
        let kept = preserved.is_some_and(|receipt| {
            receipt.purpose != Purpose::Export && receipt.version() == current.version()
        });
        if buffered || (!kept && document.needs_write(&current)?) {
            return Err(ReloadError::Unsaved(current.version()));
        }
        let fresh = self.open_again(source)?;
        self.close(id)?;
        Ok(fresh)
    }
}
