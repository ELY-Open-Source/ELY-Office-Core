//! Files and recovery points of documents whose content lives in the worker process.
//!
//! The host keeps everything that has to outlive the worker: the file each document belongs to,
//! the operation of a running save, the recovery log and the schedule for both.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use eoc::desk::{Answer, Question, Request, Update};
use eoc::model::memory::{Ledger, Priority};
use eoc::model::{ContentId, DocumentId, ModelError, Version};
use eoc::recovery::{
    self, BranchId, BranchState, Evidence, Fault, Finding, Hooks, Limits, Origin, PointRef,
    Recovery, RecoveryLog, Schedule, Store, Verdict,
};
use eoc::storage::{
    CommitError, ConflictReason, Lookup, OperationId, Purpose, Receipt, Resolution, SaveError,
    Storage, Target, TargetError, Write,
};
use eoc::{
    Access, Autosave, AutosaveAction, AutosaveError, AutosaveTask, FileError, FilePhase, FileState,
    FileTarget, Fingerprint, RecoveryOutcome, SaveOutcome,
};

use super::{Binding, Instance, Interruption, Record, SessionKey};
use crate::client::background;
use crate::persist::Stored;
use crate::{
    DocumentApp, DocumentHandle, DocumentState, Error, ErrorCode, Failure, FileStatus, IdlePool,
    SessionHandle, Worker,
};

/// How long recovery waits for a commit that is still running before it asks the host to retry.
const SETTLE_TIME: Duration = Duration::from_secs(10);
const SETTLE_STEP: Duration = Duration::from_millis(20);

static NEVER: AtomicBool = AtomicBool::new(false);

#[derive(Debug)]
pub enum KeepError {
    Worker(Error),
    Refused(Failure),
    Target(TargetError),
    Save(SaveError),
    Recovery(recovery::Error),
    Schedule(AutosaveError),
    Io(io::ErrorKind),
    /// This instance keeps no files, or the document was opened without one.
    NotKept,
    /// An earlier save of this document has no known result yet.
    Unsettled(OperationId),
    /// The result belongs to another save.
    UnknownSave,
}

macro_rules! keep_errors {
    ($($error:ty => $variant:ident),+) => {$(
        impl From<$error> for KeepError {
            fn from(error: $error) -> Self {
                Self::$variant(error)
            }
        }
    )+};
}

keep_errors!(
    Error => Worker,
    Failure => Refused,
    TargetError => Target,
    SaveError => Save,
    recovery::Error => Recovery,
    AutosaveError => Schedule
);

impl From<io::Error> for KeepError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}

impl From<ModelError> for KeepError {
    fn from(error: ModelError) -> Self {
        Self::Worker(crate::model_error(error))
    }
}

impl From<KeepError> for Error {
    fn from(error: KeepError) -> Self {
        match error {
            KeepError::Worker(error) => error,
            KeepError::Refused(failure) => match failure.code {
                ErrorCode::Unsupported => Self::Unsupported,
                ErrorCode::ResourceLimit => Self::ResourceLimit,
                ErrorCode::PasswordRequired => Self::PasswordRequired,
                ErrorCode::ProtectionUnavailable => Self::ProtectionUnavailable,
                ErrorCode::CommitUnknown => Self::CommitUnknown,
                ErrorCode::IoError => Self::Io(io::ErrorKind::Other.into()),
                ErrorCode::InvalidHandle => Self::InvalidHandle,
                ErrorCode::Corrupt => Self::Corrupt,
                _ => Self::InternalError,
            },
            KeepError::Recovery(recovery::Error::Unavailable(_)) => Self::ProtectionUnavailable,
            KeepError::Recovery(recovery::Error::InUse | recovery::Error::Unsaved { .. })
            | KeepError::Unsettled(_) => Self::Conflict,
            KeepError::Recovery(recovery::Error::Fault(_) | recovery::Error::NothingToRecover) => {
                Self::Corrupt
            }
            KeepError::Io(kind) | KeepError::Target(TargetError::Io(kind)) => Self::Io(kind.into()),
            KeepError::NotKept => Self::Unsupported,
            other => {
                eprintln!("stage=custody error={other:?}");
                Self::InternalError
            }
        }
    }
}

/// The storage and recovery directories of one host, shared by its instances.
#[derive(Clone)]
pub struct Custody {
    pub storage: Arc<Storage>,
    pub store: Store,
    pub limits: Limits,
    pub ledger: Ledger,
}

impl Custody {
    /// Both directories must be private, local and kept across restarts.
    pub fn open(records: &Path, points: &Path, limits: Limits) -> io::Result<Self> {
        Ok(Self {
            storage: Arc::new(Storage::open(records)?),
            store: Store::open(points)?,
            limits,
            ledger: Ledger::default(),
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileOpened {
    New(SessionKey),
    /// The file is open for writing already. Show that document instead.
    Existing(SessionKey),
}

impl FileOpened {
    pub fn key(self) -> SessionKey {
        match self {
            Self::New(key) | Self::Existing(key) => key,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Settlement {
    Committed,
    NotCommitted,
    /// The commit is still running. Ask again.
    InProgress,
    /// Nothing may be written over the target until the user has decided.
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Saved {
    pub revision: u64,
    pub current: u64,
    pub modified: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Restored {
    /// The document was read from its file again and stays bound to it.
    File,
    /// The newest valid point was opened as a copy without a path.
    Point,
}

/// What a document was reopened from after its process was lost.
#[derive(Clone, Debug)]
pub struct Recovered {
    pub from: Restored,
    /// `None` when no point had been written yet.
    pub finding: Option<Finding>,
    /// The last revision the lost process confirmed, in the numbers of `held_revision`.
    /// `None` after the loss of the host.
    pub last_revision: Option<u64>,
    /// The revision now shown, in the numbers of the lost process.
    pub held_revision: u64,
}

#[derive(Debug)]
pub enum KeptEvent {
    Point(Result<recovery::Written, KeepError>),
    Save(Result<Saved, KeepError>),
    /// Edits have been unprotected for too long. Tell the user.
    Overdue {
        since_ms: u64,
        revision: u64,
    },
    /// The schedule of this document could not be read. Others are not affected.
    Failed(KeepError),
}

#[derive(Clone, Debug)]
struct OwnFile {
    path: PathBuf,
    target: FileTarget,
}

struct Saving {
    operation: OperationId,
    version: Version,
    content: ContentId,
    unknown: bool,
}

pub(super) struct Kept {
    id: DocumentId,
    app: DocumentApp,
    file: Option<OwnFile>,
    log: RecoveryLog,
    schedule: Autosave,
    status: FileStatus,
    saving: Option<Saving>,
    conflict: bool,
    captures: u64,
    stored: Option<Stored>,
    recovered: Option<Recovered>,
    /// The revision this document was opened at.
    opened_at: u64,
    /// Whether its own branch has a point. Until then a recovered copy lives in its parent.
    pointed: bool,
}

fn version(document: DocumentId, status: &FileStatus) -> Version {
    Version {
        document,
        revision: status.revision,
        calculation: status.calculation,
        external: status.external,
    }
}

impl Kept {
    fn new(
        custody: &Custody,
        app: DocumentApp,
        file: Option<OwnFile>,
        parent: Option<PointRef>,
        status: FileStatus,
        now_ms: u64,
    ) -> Result<Self, KeepError> {
        let id = DocumentId::for_worker()?;
        let origin = file.as_ref().map(|file| Origin {
            path: file.path.clone(),
            fingerprint: file.target.fingerprint,
        });
        let log = RecoveryLog::for_worker(
            &custody.store,
            (id, app),
            (origin, parent),
            custody.limits,
            custody.ledger.scope(Priority::Essential),
        )?;
        let state = state(id, &status, file.as_ref(), None, false);
        Ok(Self {
            id,
            app,
            log,
            schedule: Autosave::new(&state, now_ms),
            file,
            status,
            saving: None,
            conflict: false,
            captures: 0,
            stored: None,
            recovered: None,
            opened_at: status.revision,
            pointed: false,
        })
    }

    fn state(&self) -> FileState {
        state(
            self.id,
            &self.status,
            self.file.as_ref(),
            self.saving.as_ref(),
            self.conflict,
        )
    }

    pub(super) fn awaits_result(&self) -> bool {
        self.saving.as_ref().is_some_and(|saving| !saving.unknown)
    }

    fn observe(&mut self, status: FileStatus) {
        self.status = status;
    }
}

fn state(
    id: DocumentId,
    status: &FileStatus,
    file: Option<&OwnFile>,
    saving: Option<&Saving>,
    conflict: bool,
) -> FileState {
    let phase = match saving {
        Some(&Saving {
            version,
            content,
            unknown,
            ..
        }) => {
            if unknown {
                FilePhase::CommitUnknown { version, content }
            } else {
                FilePhase::Saving { version, content }
            }
        }
        None if conflict => FilePhase::Conflict,
        None => FilePhase::Ready,
    };
    FileState {
        version: version(id, status),
        content: ContentId::for_worker(id, status.content),
        saved: Version {
            document: id,
            revision: status.saved_revision,
            calculation: status.saved_calculation,
            external: status.saved_external,
        },
        saved_content: ContentId::for_worker(id, status.saved_content),
        edited: status.edited,
        inputs: Vec::new(),
        phase,
        access: if status.read_only {
            Access::ReadOnly
        } else if file.is_some() {
            Access::Original
        } else {
            Access::NewFile
        },
        target: file.map(|file| file.target),
    }
}

/// A branch an earlier host left behind, with the document it was reopened as.
pub type LostBranch = (BranchId, Result<Option<SessionKey>, KeepError>);

/// What is known about a document before its branch has been read.
struct Lost {
    branch: BranchId,
    app: DocumentApp,
    file: Option<PathBuf>,
    /// `None` when the host itself was lost.
    last_revision: Option<u64>,
    saved_revision: u64,
    now_ms: u64,
}

impl Record {
    fn keeping(binding: Binding, kept: Kept) -> Self {
        let mut record = Self {
            binding: Some(binding),
            recovery: Some(kept.log.branch()),
            ..Self::default()
        };
        record.checkpoint.revision = kept.status.revision;
        record.kept = Some(Box::new(kept));
        record
    }
}

fn kept(record: &mut Record) -> Result<&mut Kept, KeepError> {
    record.kept.as_deref_mut().ok_or(KeepError::NotKept)
}

impl<'a> Instance<'a> {
    /// Start an instance that keeps the files and recovery points of its documents.
    pub fn start_keeping(
        pool: &'a IdlePool,
        app: DocumentApp,
        custody: Custody,
    ) -> Result<Self, Error> {
        let mut instance = Self::start(pool, app)?;
        instance.custody = Some(custody);
        Ok(instance)
    }

    fn custody(&self) -> Result<Custody, KeepError> {
        self.custody.clone().ok_or(KeepError::NotKept)
    }

    fn owner(&self, target: &FileTarget) -> Option<SessionKey> {
        self.sessions
            .iter()
            .find(|(_, record)| {
                let file = record.kept.as_ref().and_then(|kept| kept.file.as_ref());
                file.is_some_and(|file| file.target.identity == target.identity)
            })
            .map(|(&key, _)| key)
    }

    /// Open a file for editing, or find the document that has it open under any of its names.
    pub fn open_file(&mut self, path: &Path, now_ms: u64) -> Result<FileOpened, KeepError> {
        self.detect_exit()?;
        let file = OwnFile::pin(path)?;
        if let Some(key) = self.owner(&file.target) {
            return Ok(FileOpened::Existing(key));
        }
        let own = file.clone();
        let open = |worker: &mut Worker, session| own.lend(worker, session);
        self.open_kept(open, Some(file), now_ms)
            .map(FileOpened::New)
    }

    /// Open bytes that belong to no file yet, such as a new document.
    pub fn open_untitled(&mut self, data: &[u8], now_ms: u64) -> Result<SessionKey, KeepError> {
        self.detect_exit()?;
        let open = |worker: &mut Worker, session| Ok(worker.open_data(session, data)?);
        self.open_kept(open, None, now_ms)
    }

    fn open_kept(
        &mut self,
        open: impl FnOnce(&mut Worker, SessionHandle) -> Result<DocumentHandle, KeepError>,
        file: Option<OwnFile>,
        now_ms: u64,
    ) -> Result<SessionKey, KeepError> {
        let custody = self.custody()?;
        let app = self.app;
        let number = self.opened.checked_add(1).ok_or(Error::ResourceLimit)?;
        let worker = self.ensure_worker()?;
        let binding = Binding::with(worker, open)?;
        let ready = worker
            .file_status(binding.session, binding.document)
            .map_err(KeepError::from)
            .and_then(|status| Kept::new(&custody, app, file, None, status, now_ms));
        let kept = match ready {
            Ok(kept) => kept,
            Err(error) => {
                binding.release(worker);
                return Err(error);
            }
        };
        self.opened = number;
        let key = SessionKey {
            instance: self.identity,
            number,
        };
        self.sessions.insert(key, Record::keeping(binding, kept));
        Ok(key)
    }

    fn keeping(&mut self, key: SessionKey) -> Result<&mut Kept, KeepError> {
        kept(self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?)
    }

    /// Read the state of a document's file as the host shows it.
    pub fn file_state(&mut self, key: SessionKey) -> Result<FileState, KeepError> {
        self.refresh(key)?;
        Ok(self.keeping(key)?.state())
    }

    /// The path a document is saved to. A recovered copy has none.
    pub fn file_path(&self, key: SessionKey) -> Result<Option<&Path>, KeepError> {
        let record = self.record(key)?;
        let kept = record.kept.as_ref().ok_or(KeepError::NotKept)?;
        Ok(kept.file.as_ref().map(|file| file.path.as_path()))
    }

    pub fn autosave(&mut self, key: SessionKey) -> Result<&mut Autosave, KeepError> {
        Ok(&mut self.keeping(key)?.schedule)
    }

    /// The operation of a save whose result is not known, for the host's own records.
    pub fn open_operation(&self, key: SessionKey) -> Result<Option<OperationId>, KeepError> {
        let record = self.record(key)?;
        let kept = record.kept.as_ref().ok_or(KeepError::NotKept)?;
        Ok(kept.saving.as_ref().map(|saving| saving.operation))
    }

    pub fn recovered(&self, key: SessionKey) -> Result<Option<&Recovered>, KeepError> {
        let record = self.record(key)?;
        let kept = record.kept.as_ref().ok_or(KeepError::NotKept)?;
        Ok(kept.recovered.as_ref())
    }

    /// Run one request for a kept document and notice when it took the process down.
    fn with_worker<T>(
        &mut self,
        key: SessionKey,
        run: impl FnOnce(&mut Worker, Binding, &mut Kept) -> Result<T, KeepError>,
    ) -> Result<T, KeepError> {
        self.detect_exit()?;
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        let binding = record.binding.ok_or(Error::InvalidHandle)?;
        let kept = kept(record)?;
        let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
        let result = run(worker, binding, kept);
        let confirmed = kept.status.revision;
        record.checkpoint.revision = record.checkpoint.revision.max(confirmed);
        if worker.exited()? {
            self.invalidate(result.is_err().then_some(key), None);
        }
        result
    }

    /// Edit a kept document or one of its views. A lost worker answers with `CommitUnknown`.
    pub fn apply(&mut self, key: SessionKey, request: &Request) -> Result<Update, KeepError> {
        let before = self.record(key)?.checkpoint.revision;
        let update = self.with_worker(key, |worker, binding, kept| {
            let update = worker.apply(binding.session, binding.document, request)?;
            kept.status.revision = update.version.revision;
            kept.status.calculation = update.version.calculation;
            kept.status.external = update.version.external;
            Ok(update)
        })?;
        if update.version.revision != before {
            self.completed(key);
        }
        Ok(update)
    }

    /// Read a kept document or one of its views.
    pub fn ask(&mut self, key: SessionKey, question: &Question) -> Result<Answer, KeepError> {
        self.with_worker(key, |worker, binding, _| {
            Ok(worker.ask(binding.session, binding.document, question)?)
        })
    }

    /// The last revision of a kept document that its worker confirmed.
    pub fn revision(&self, key: SessionKey) -> Result<u64, KeepError> {
        let record = self.record(key)?;
        record.kept.as_ref().ok_or(KeepError::NotKept)?;
        Ok(record.checkpoint.revision)
    }

    fn refresh(&mut self, key: SessionKey) -> Result<FileStatus, KeepError> {
        self.with_worker(key, |worker, binding, kept| {
            let status = worker.file_status(binding.session, binding.document)?;
            kept.observe(status);
            Ok(status)
        })
    }

    /// Encode the current revision for `target` and note the operation before anything is written.
    ///
    /// `None` means that the file is already current. Hand the result of `Storage::commit` to
    /// `finish_save`, from whichever thread committed.
    pub fn prepare_save(
        &mut self,
        key: SessionKey,
        purpose: Purpose,
        target: Target,
    ) -> Result<Option<Write>, KeepError> {
        let status = self.refresh(key)?;
        let pinned = target.pinned();
        let owner = pinned.as_ref().and_then(|target| self.owner(target));
        let kept = self.keeping(key)?;
        if let Some(saving) = &kept.saving
            && purpose.owns_target()
        {
            return Err(KeepError::Unsettled(saving.operation));
        }
        if status.read_only {
            return Err(SaveError::File(FileError::ReadOnly).into());
        }
        if purpose == Purpose::Save {
            let own = kept
                .file
                .as_ref()
                .ok_or(SaveError::File(FileError::NeedsNewFile))?;
            let pinned = pinned.ok_or(SaveError::WrongTarget)?;
            let reason = if pinned.identity != own.target.identity {
                Some(ConflictReason::Replaced)
            } else {
                (pinned.fingerprint != own.target.fingerprint).then_some(ConflictReason::Changed)
            };
            if let Some(reason) = reason {
                kept.conflict = true;
                return Err(SaveError::Conflict(reason).into());
            }
            if !status.needs_write {
                return Ok(None);
            }
        } else if let Some(owner) = owner {
            let owner = self.keeping(owner)?.id;
            return Err(SaveError::AlreadyOpen(owner).into());
        }
        let write = self.with_worker(key, |worker, binding, kept| {
            let data = worker.encode_file(binding.session, binding.document, status.revision)?;
            let version = version(kept.id, &status);
            let write = Write::from_worker(purpose, version, data, target)?;
            if kept.log.begin_write(&write)? {
                kept.saving = Some(Saving {
                    operation: write.operation(),
                    version,
                    content: ContentId::for_worker(kept.id, status.content),
                    unknown: false,
                });
            }
            Ok(Some(write))
        })?;
        self.completed(key);
        Ok(write)
    }

    /// Take in the result of a commit. The worker may have been lost in the meantime.
    pub fn finish_save(
        &mut self,
        key: SessionKey,
        operation: OperationId,
        result: &Result<Receipt, CommitError>,
    ) -> Result<Saved, KeepError> {
        self.detect_exit()?;
        let kept = self.keeping(key)?;
        let saving = kept
            .saving
            .as_mut()
            .filter(|saving| saving.operation == operation)
            .ok_or(KeepError::UnknownSave)?;
        match result {
            Ok(receipt) => {
                if receipt.operation() != operation {
                    return Err(KeepError::UnknownSave);
                }
                let file = OwnFile {
                    path: receipt.target().path(),
                    target: receipt.target().target(),
                };
                self.committed(key, file)
            }
            Err(CommitError::CommitUnknown { .. } | CommitError::InternalError) => {
                saving.unknown = true;
                match self.settle(key)? {
                    Settlement::Committed | Settlement::NotCommitted => self.saved(key),
                    Settlement::InProgress | Settlement::Unknown => {
                        Err(KeepError::Unsettled(operation))
                    }
                }
            }
            Err(error) => {
                kept.log.settle_save(operation, Resolution::NotCommitted)?;
                kept.saving = None;
                kept.conflict |= matches!(error, CommitError::Conflict(_));
                self.saved(key)
            }
        }
    }

    /// Ask the commit record about a save without a known result. Nothing is written again.
    pub fn settle(&mut self, key: SessionKey) -> Result<Settlement, KeepError> {
        self.detect_exit()?;
        let storage = self.custody()?.storage;
        let kept = self.keeping(key)?;
        let Some(saving) = &kept.saving else {
            return Ok(Settlement::NotCommitted);
        };
        // Until the committing thread reports, a missing record can also mean that it has not begun.
        if !saving.unknown {
            return Ok(Settlement::InProgress);
        }
        let operation = saving.operation;
        let settled = match storage.query(operation)? {
            Some(Lookup::Settled(settled)) => settled,
            Some(Lookup::InProgress) => return Ok(Settlement::InProgress),
            Some(Lookup::Damaged(_)) => return Ok(Settlement::Unknown),
            None => {
                kept.log.settle_save(operation, Resolution::NotCommitted)?;
                kept.saving = None;
                return Ok(Settlement::NotCommitted);
            }
        };
        match (settled.resolution, settled.target()) {
            (Resolution::Committed, Some(bound)) => {
                let file = OwnFile {
                    path: bound.path(),
                    target: bound.target(),
                };
                self.committed(key, file)?;
                Ok(Settlement::Committed)
            }
            (Resolution::NotCommitted, _) => {
                kept.log.settle_save(operation, Resolution::NotCommitted)?;
                kept.saving = None;
                Ok(Settlement::NotCommitted)
            }
            _ => Ok(Settlement::Unknown),
        }
    }

    /// The order matters: once the log holds the result, the commit record is no longer needed.
    fn committed(&mut self, key: SessionKey, file: OwnFile) -> Result<Saved, KeepError> {
        let storage = self.custody()?.storage;
        let confirmed = self.record(key)?.checkpoint.revision;
        let kept = self.keeping(key)?;
        let saving = kept.saving.take().ok_or(KeepError::UnknownSave)?;
        kept.file = Some(file);
        kept.conflict = false;
        kept.status.saved_revision = saving.version.revision;
        kept.status.saved_calculation = saving.version.calculation;
        kept.status.saved_external = saving.version.external;
        kept.status.saved_content = saving.content.generation();
        // A worker that is gone cannot say what the edits since the last answer amount to.
        kept.status.revision = kept.status.revision.max(confirmed);
        kept.status.edited = kept.status.content != saving.content.generation()
            || confirmed > saving.version.revision;
        kept.log
            .settle_save(saving.operation, Resolution::Committed)?;
        storage.acknowledge(saving.operation)?;
        if self.record(key)?.binding.is_some() {
            let Version {
                revision,
                calculation,
                ..
            } = saving.version;
            let marked = self.with_worker(key, |worker, binding, kept| {
                let (session, document) = (binding.session, binding.document);
                let status = worker.mark_saved(session, document, revision, calculation)?;
                kept.observe(status);
                Ok(())
            });
            // The file is written either way. A lost worker reads the document from it again.
            if let Err(error) = marked {
                eprintln!("stage=mark_saved session={} error={error:?}", key.number);
            }
        }
        let kept = self.keeping(key)?;
        let state = kept.state();
        kept.schedule.note_saved(&state)?;
        self.saved(key)
    }

    fn saved(&mut self, key: SessionKey) -> Result<Saved, KeepError> {
        let status = self.keeping(key)?.status;
        Ok(Saved {
            revision: status.saved_revision,
            current: status.revision,
            modified: status.edited,
        })
    }

    /// Save to the document's own file and wait for the result.
    pub fn save(&mut self, key: SessionKey) -> Result<Saved, KeepError> {
        let path = self.file_path(key)?.map(Path::to_path_buf);
        let path = path.ok_or(SaveError::File(FileError::NeedsNewFile))?;
        self.commit(key, Purpose::Save, Target::existing(&path)?)
    }

    /// Write another path and make it the document's file.
    pub fn save_as(&mut self, key: SessionKey, target: Target) -> Result<Saved, KeepError> {
        self.commit(key, Purpose::TakeOver, target)
    }

    fn commit(
        &mut self,
        key: SessionKey,
        purpose: Purpose,
        target: Target,
    ) -> Result<Saved, KeepError> {
        let storage = self.custody()?.storage;
        let Some(write) = self.prepare_save(key, purpose, target)? else {
            return self.saved(key);
        };
        let operation = write.operation();
        let result = storage.commit(write, &NEVER);
        let saved = self.finish_save(key, operation, &result)?;
        match result {
            Err(CommitError::Conflict(conflict)) => {
                Err(SaveError::Conflict(conflict.reason).into())
            }
            Err(CommitError::Io { kind, .. }) => Err(KeepError::Io(kind)),
            Err(CommitError::Unsettled { operation, .. }) => Err(KeepError::Unsettled(operation)),
            _ => Ok(saved),
        }
    }

    /// Write one recovery point of the current revision. `None` when the file already holds it.
    pub fn write_point(
        &mut self,
        key: SessionKey,
        schedule: Schedule,
        hooks: Hooks<'_>,
    ) -> Result<Option<recovery::Written>, KeepError> {
        let status = self.refresh(key)?;
        let written = self.with_worker(key, |worker, binding, kept| {
            let number = kept.captures + 1;
            let request = (status.revision, number);
            let (session, document) = (binding.session, binding.document);
            kept.captures = number;
            let mut write = |stored| -> Result<_, KeepError> {
                let Some(data) = worker.capture(session, document, request, stored)? else {
                    return Ok(None);
                };
                let capture = kept.log.receive(&data)?;
                drop(data);
                Ok(Some(kept.log.write(&capture, schedule, hooks, &NEVER)?))
            };
            let written = match write(kept.stored) {
                // Stored blocks are gone, so this point has to bring everything again.
                Err(KeepError::Recovery(recovery::Error::Fault(Fault::Missing)))
                    if kept.stored.take().is_some() =>
                {
                    write(None)?
                }
                other => other?,
            };
            if let Some(written) = &written {
                kept.stored = Some(Stored {
                    capture: number,
                    sequence: written.point.sequence,
                });
                kept.pointed = true;
            }
            Ok(written)
        })?;
        self.completed(key);
        Ok(written)
    }

    /// Only losses that follow each other isolate a document, so finished work starts afresh.
    fn completed(&mut self, key: SessionKey) {
        if let Some(record) = self.sessions.get_mut(&key)
            && record.binding.is_some()
        {
            record.interruption = Interruption::None;
        }
    }

    /// Do the work that is due for every open document. Trouble with one does not stop the others.
    pub fn poll(&mut self, hooks: Hooks<'_>) -> Result<Vec<(SessionKey, KeptEvent)>, Error> {
        self.detect_exit()?;
        let keys: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, record)| record.kept.is_some() && record.binding.is_some())
            .map(|(&key, _)| key)
            .collect();
        let mut events = Vec::new();
        for key in keys {
            if self.worker.is_none() {
                break;
            }
            if let Err(error) = self.poll_one(key, hooks, &mut events) {
                eprintln!("stage=custody_poll session={} error={error:?}", key.number);
                events.push((key, KeptEvent::Failed(error)));
            }
        }
        Ok(events)
    }

    fn poll_one(
        &mut self,
        key: SessionKey,
        hooks: Hooks<'_>,
        events: &mut Vec<(SessionKey, KeptEvent)>,
    ) -> Result<(), KeepError> {
        self.refresh(key)?;
        let now = (hooks.monotonic_ms)();
        let kept = self.keeping(key)?;
        let state = kept.state();
        for action in kept.schedule.poll(&state, now)? {
            match action {
                AutosaveAction::Start(request) if request.task == AutosaveTask::Recovery => {
                    let running = self.keeping(key)?.schedule.status().recovery;
                    let running = running.ok_or(AutosaveError::UnknownRequest)?;
                    let result = self.write_point(key, Schedule::of(&running), hooks);
                    let outcome = match &result {
                        Ok(Some(_)) => RecoveryOutcome::Written,
                        // A save took this content in, which the next poll sees.
                        Ok(None) => RecoveryOutcome::Cancelled,
                        Err(KeepError::Recovery(error)) => error.into(),
                        Err(error) => RecoveryOutcome::Failed(file_error(error)),
                    };
                    let end = (hooks.monotonic_ms)();
                    let schedule = &mut self.keeping(key)?.schedule;
                    schedule.finish_recovery(request.id, outcome, end)?;
                    if let Some(event) = result.transpose() {
                        events.push((key, KeptEvent::Point(event)));
                    }
                }
                AutosaveAction::Start(request) => {
                    let result = self.save(key);
                    let kept = self.keeping(key)?;
                    let outcome = match (&result, &kept.file) {
                        (Ok(_), Some(file)) => SaveOutcome::Committed(file.target),
                        (Err(KeepError::Unsettled(_)), _) => SaveOutcome::Unknown,
                        (Err(KeepError::Save(error)), _) => error.into(),
                        (Err(error), _) => SaveOutcome::Failed(file_error(error).into()),
                        (Ok(_), None) => SaveOutcome::Cancelled,
                    };
                    let end = (hooks.monotonic_ms)();
                    kept.schedule.finish_save(request.id, outcome, end)?;
                    events.push((key, KeptEvent::Save(result)));
                }
                // Work runs to its end inside this call, so nothing is left to cancel.
                AutosaveAction::Cancel(_) => {}
                AutosaveAction::Escalate { since, .. } => events.push((
                    key,
                    KeptEvent::Overdue {
                        since_ms: since.at_ms,
                        revision: since.version.revision,
                    },
                )),
            }
        }
        Ok(())
    }

    /// When `poll` next has work if nothing is edited before.
    pub fn next_due_ms(&self) -> Option<u64> {
        self.sessions
            .values()
            .filter(|record| record.binding.is_some())
            .filter_map(|record| record.kept.as_ref()?.schedule.next_due_ms())
            .min()
    }

    fn settle_lost(&mut self, key: SessionKey) -> Result<(), KeepError> {
        let started = Instant::now();
        loop {
            match self.settle(key)? {
                Settlement::InProgress if started.elapsed() < SETTLE_TIME => {
                    background(|| {
                        std::thread::sleep(SETTLE_STEP);
                        Ok::<_, Error>(())
                    })?;
                }
                Settlement::InProgress => {
                    let operation = self.open_operation(key)?.ok_or(KeepError::UnknownSave)?;
                    return Err(KeepError::Unsettled(operation));
                }
                _ => return Ok(()),
            }
        }
    }

    /// Reopen a lost document from its newest valid point, or from its file when that is newer.
    pub(super) fn restore_kept(
        &mut self,
        key: SessionKey,
        session: SessionHandle,
    ) -> Result<(Binding, DocumentState), KeepError> {
        self.settle_lost(key)?;
        if self.listed.is_none() {
            self.listed = Some(self.custody()?.store.branches()?);
        }
        let last_revision = self.record(key)?.checkpoint.revision;
        let kept = self.keeping(key)?;
        // A second attempt finds the log released by the first one.
        match kept.log.release() {
            Ok(()) | Err(recovery::Error::Closed) => {}
            Err(error) => return Err(error.into()),
        }
        let parent = kept.log.parent();
        let parent = parent.filter(|_| !kept.pointed && kept.file.is_none());
        let (branch, last_revision) = match (parent, &kept.recovered) {
            // Edits made since the last recovery follow the point it was opened from.
            (Some(parent), Some(recovered)) => {
                let edits = last_revision.saturating_sub(kept.opened_at);
                (parent.branch, recovered.held_revision + edits)
            }
            _ => (kept.log.branch(), last_revision),
        };
        let lost = Lost {
            branch,
            app: kept.app,
            file: kept.file.as_ref().map(|file| file.path.clone()),
            last_revision: Some(last_revision),
            saved_revision: kept.status.saved_revision,
            now_ms: kept.schedule.now_ms(),
        };
        let (binding, kept) = self
            .reopen(session, lost)?
            .ok_or(recovery::Error::NothingToRecover)?;
        let state = DocumentState {
            revision: kept.status.revision,
            count: usize::try_from(kept.status.objects).map_err(|_| Error::Corrupt)?,
            last: None,
        };
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        record.checkpoint.revision = state.revision;
        record.recovery = Some(kept.log.branch());
        record.committed = None;
        record.kept = Some(Box::new(kept));
        Ok((binding, state))
    }

    /// `None` when the lost host had saved everything, so that there is nothing to show again.
    fn reopen(
        &mut self,
        session: SessionHandle,
        lost: Lost,
    ) -> Result<Option<(Binding, Kept)>, KeepError> {
        let custody = self.custody()?;
        let evidence = Evidence {
            last_revision: lost.last_revision,
            outcome: &|operation| custody.storage.resolution(operation),
            observe: &Fingerprint::at,
            branches: self.listed.as_deref().unwrap_or_default(),
        };
        // Only a host that is still running knows that the document was open.
        let reads_file = lost.last_revision.is_some() && lost.file.is_some();
        let mut recovery = match custody.store.inspect(lost.branch, &evidence) {
            Ok(recovery) => Some(recovery),
            Err(recovery::Error::NothingToRecover) => None,
            Err(recovery::Error::Fault(fault)) if reads_file => {
                eprintln!(
                    "stage=recovery_branch branch={} code={fault:?}",
                    lost.branch
                );
                None
            }
            Err(error) => return Err(error.into()),
        };
        let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
        let mut opened = None;
        while opened.is_none()
            && let Some(found) = &mut recovery
            && matches!(
                found.finding().verdict,
                Verdict::Recover | Verdict::KeepBoth(_)
            )
        {
            let rebuilt = found
                .pack()
                .map_err(KeepError::from)
                .and_then(|packed| Ok(worker.rebuild(session, &packed)?));
            match rebuilt {
                Ok(document) => opened = Some(document),
                Err(error) if damaged(&error) => {
                    found.fall_back(&evidence)?;
                }
                Err(error) => return Err(error),
            }
        }
        let finding = recovery.as_ref().map(|found| found.finding().clone());
        let saved = finding
            .as_ref()
            .is_some_and(|f| matches!(f.verdict, Verdict::Saved | Verdict::Empty));
        let point = finding.as_ref().and_then(|found| found.point);
        let (from, document, file, parent, held_revision) = match (opened, point, lost.file) {
            (Some(document), Some(point), _) => {
                let parent = Some(point.point);
                (Restored::Point, document, None, parent, point.revision)
            }
            (_, _, Some(path)) if reads_file => {
                let file = OwnFile::pin(&path)?;
                let document = file.lend(worker, session)?;
                let held = finding.as_ref().and_then(|found| found.saved_revision);
                let held = held.unwrap_or(lost.saved_revision);
                (Restored::File, document, Some(file), None, held)
            }
            _ if saved && lost.last_revision.is_none() => {
                recovery.map(Recovery::finish).transpose()?;
                return Ok(None);
            }
            _ => return Err(recovery::Error::NothingToRecover.into()),
        };
        let binding = Binding { session, document };
        let status = worker.file_status(session, document)?;
        let mut kept = Kept::new(&custody, lost.app, file, parent, status, lost.now_ms)?;
        kept.recovered = Some(Recovered {
            from,
            finding,
            last_revision: lost.last_revision,
            held_revision,
        });
        if saved {
            recovery.map(Recovery::finish).transpose()?;
        }
        Ok(Some((binding, kept)))
    }

    /// Take over what an earlier host left behind. Each branch succeeds or fails on its own.
    ///
    /// `None` stands for a branch whose content is in its file. Branches of other applications and
    /// of documents that are still open somewhere are left alone.
    pub fn recover_lost(&mut self, now_ms: u64) -> Result<Vec<LostBranch>, KeepError> {
        self.detect_exit()?;
        let custody = self.custody()?;
        let settled = custody.storage.resolve()?;
        let listed = custody.store.branches()?;
        let lost: Vec<_> = listed
            .iter()
            .filter_map(|entry| match &entry.state {
                BranchState::Waiting(branch) if branch.app == self.app => Some((
                    entry.id,
                    Ok(Lost {
                        branch: entry.id,
                        app: branch.app,
                        file: entry.target.clone(),
                        last_revision: None,
                        saved_revision: 0,
                        now_ms,
                    }),
                )),
                BranchState::Faulty(fault) => {
                    Some((entry.id, Err(recovery::Error::Fault(*fault).into())))
                }
                _ => None,
            })
            .collect();
        self.listed = Some(listed);
        let mut found = Vec::new();
        for (branch, lost) in lost {
            let result = lost.and_then(|lost| self.adopt(lost));
            if let Err(error) = &result {
                eprintln!("stage=recovery_lost branch={branch} error={error:?}");
            }
            found.push((branch, result));
        }
        // The branches needed these records to tell a finished save from a lost one.
        if found.iter().all(|(_, result)| result.is_ok()) {
            for lookup in settled {
                if let Lookup::Settled(settled) = lookup
                    && settled.resolution == Resolution::Committed
                {
                    custody.storage.acknowledge(settled.operation)?;
                }
            }
        }
        Ok(found)
    }

    fn adopt(&mut self, lost: Lost) -> Result<Option<SessionKey>, KeepError> {
        let number = self.opened.checked_add(1).ok_or(Error::ResourceLimit)?;
        let session = self.ensure_worker()?.open_session()?;
        let result = self.reopen(session, lost);
        if self.worker.as_mut().map(|w| w.exited()).transpose()? == Some(true) {
            self.invalidate(None, None);
        }
        let (binding, kept) = match result {
            Ok(Some(opened)) => opened,
            other => {
                if let Some(worker) = &mut self.worker {
                    super::release(worker, session);
                }
                return other.map(|_| None);
            }
        };
        self.opened = number;
        let key = SessionKey {
            instance: self.identity,
            number,
        };
        self.sessions.insert(key, Record::keeping(binding, kept));
        Ok(Some(key))
    }

    /// End the recovery points of a document that closes. Unsaved work needs an explicit decision.
    pub(super) fn close_kept(&mut self, key: SessionKey, discard: bool) -> Result<(), KeepError> {
        let bound = self.record(key)?.binding.is_some();
        if self.keeping(key)?.saving.is_some() {
            self.settle_lost(key)?;
        }
        if bound {
            self.refresh(key)?;
        }
        let kept = self.keeping(key)?;
        if discard {
            return Ok(kept.log.discard()?);
        }
        Ok(kept.log.finish(kept.status.revision, kept.status.edited)?)
    }

    /// Close a document and give up what is not saved, on the user's explicit decision.
    pub fn discard(&mut self, key: SessionKey) -> Result<Vec<super::Ticket>, KeepError> {
        self.detect_exit()?;
        self.close_kept(key, true)?;
        Ok(self.release(key)?)
    }
}

fn damaged(error: &KeepError) -> bool {
    match error {
        KeepError::Recovery(recovery::Error::Fault(Fault::Damaged | Fault::Missing)) => true,
        KeepError::Refused(failure) => failure.code == ErrorCode::Corrupt,
        _ => false,
    }
}

fn file_error(error: &KeepError) -> FileError {
    match error {
        KeepError::Io(kind) | KeepError::Target(TargetError::Io(kind)) => FileError::Io(*kind),
        KeepError::Save(SaveError::File(error)) => *error,
        KeepError::Refused(failure) if failure.code == ErrorCode::ResourceLimit => FileError::Limit,
        KeepError::Refused(failure) if failure.code == ErrorCode::ReadOnly => FileError::ReadOnly,
        _ => FileError::Model(ModelError::InternalError),
    }
}

impl OwnFile {
    fn pin(path: &Path) -> Result<Self, KeepError> {
        let target = Target::existing(path)?;
        Ok(Self {
            path: target.path(),
            target: target.pinned().ok_or(SaveError::WrongTarget)?,
        })
    }

    /// Let the worker read the file. A change since it was pinned is noticed afterwards.
    fn lend(
        &self,
        worker: &mut Worker,
        session: SessionHandle,
    ) -> Result<DocumentHandle, KeepError> {
        let document = worker.open_file(session, &File::open(&self.path)?)?;
        if Self::pin(&self.path)?.target != self.target {
            worker.close_document(session, document)?;
            return Err(SaveError::Conflict(ConflictReason::Changed).into());
        }
        Ok(document)
    }
}
