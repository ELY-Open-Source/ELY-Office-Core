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

use eoc::desk::{Answer, Question, Request, Revision, Update};
use eoc::model::memory::Priority;
use eoc::model::tasks::{Queue, Scheduler, Task, TaskError, TaskSpec, available_compute};
use eoc::model::{ContentId, DocumentId, ModelError, Version};
use eoc::recovery::{
    self, BranchId, BranchState, Evidence, Fault, Finding, Hooks, Limits, Listed, Origin, PointRef,
    Recovery, RecoveryLog, RecoverySecret, Schedule, Store, Verdict,
};
use eoc::storage::{
    CommitError, ConflictReason, Lookup, OperationId, Purpose, Receipt, Resolution, SaveError,
    Storage, Target, TargetError, Write,
};
use eoc::{
    Access, Autosave, AutosaveAction, AutosaveError, AutosaveTask, Credential, FileError,
    FilePhase, FileState, FileTarget, Fingerprint, RecoveryOutcome, Request as DueRequest,
    RequestId, SaveOutcome,
};

use super::{Binding, Instance, Interruption, Record, SessionKey};
use crate::client::background;
use crate::persist::Stored;
use crate::process::model_error;
use crate::{
    DocumentApp, DocumentHandle, Error, ErrorCode, Failure, FileStatus, Outcome, PlayCommand,
    PlaybackState, Resumed, SessionHandle, Surface, Worker,
};

/// How long recovery waits for a commit that is still running before it asks the host to retry.
const SETTLE_TIME: Duration = Duration::from_secs(10);
const SETTLE_STEP: Duration = Duration::from_millis(20);
/// How often a request that can be stopped is looked at.
const WATCH_STEP: Duration = Duration::from_millis(5);

/// Section 9.2 allows two seconds from the time a point is due until it is durable.
const POINT_TIME: Duration = Duration::from_secs(2);
const WORK_POLL_MS: u64 = 50;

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
        Self::Worker(model_error(error))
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
                ErrorCode::InvalidPassword => Self::InvalidPassword,
                ErrorCode::ProtectionUnavailable => Self::ProtectionUnavailable,
                ErrorCode::CommitUnknown => Self::CommitUnknown,
                ErrorCode::IoError => Self::Io(io::ErrorKind::Other.into()),
                ErrorCode::InvalidHandle => Self::InvalidHandle,
                ErrorCode::Corrupt => Self::Corrupt,
                ErrorCode::ReadOnly => Self::ReadOnly,
                ErrorCode::StaleRevision => Self::StaleRevision,
                ErrorCode::Conflict => Self::Conflict,
                ErrorCode::CalculationFailed => Self::CalculationFailed,
                ErrorCode::LossySave => Self::LossySave,
                ErrorCode::Cancelled => Self::Cancelled,
                ErrorCode::DeviceLost => Self::DeviceLost,
                ErrorCode::VersionMismatch | ErrorCode::InternalError => Self::InternalError,
            },
            KeepError::Recovery(recovery::Error::Unavailable(_)) => Self::ProtectionUnavailable,
            KeepError::Recovery(recovery::Error::File(FileError::CredentialRequired)) => {
                Self::PasswordRequired
            }
            KeepError::Recovery(recovery::Error::File(FileError::InvalidCredential)) => {
                Self::InvalidPassword
            }
            KeepError::Recovery(recovery::Error::InUse | recovery::Error::Unsaved { .. })
            | KeepError::Unsettled(_) => Self::Conflict,
            KeepError::Recovery(recovery::Error::Fault(_) | recovery::Error::NothingToRecover) => {
                Self::Corrupt
            }
            KeepError::Io(kind) | KeepError::Target(TargetError::Io(kind)) => Self::Io(kind.into()),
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
    /// Writes points and automatic saves, within the limits of the whole host.
    pub scheduler: Scheduler,
}

/// The host's clocks, which its background work reads as well.
#[derive(Clone)]
pub struct Clocks {
    pub monotonic_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Milliseconds since the Unix epoch.
    pub wall_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
}

impl Custody {
    fn log(
        &self,
        document: (DocumentId, DocumentApp),
        history: (Option<Origin>, Option<PointRef>),
        credential: Option<&Credential>,
    ) -> Result<RecoveryLog, recovery::Error> {
        let secret = credential.map_or_else(RecoverySecret::none, |c| {
            RecoverySecret::of_host(c.as_bytes())
        });
        let scope = self.scheduler.ledger().scope(Priority::Essential);
        RecoveryLog::for_worker(&self.store, document, history, self.limits, secret, scope)
    }

    /// Both directories must be private, local and kept across restarts.
    pub fn open(records: &Path, points: &Path, limits: Limits) -> io::Result<Self> {
        Ok(Self {
            storage: Arc::new(Storage::open(records)?),
            store: Store::open(points)?,
            limits,
            scheduler: Scheduler::new(
                available_compute().map_err(|_| io::Error::from(io::ErrorKind::Unsupported))?,
            ),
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
    /// A document without a file was opened again from the bytes it came from or was last stored as.
    Bytes,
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
    /// `None` when the document was read from its file again.
    pub resumed: Option<Resumed>,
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

/// One revision of a document without a file, as the host got or gave its bytes.
#[derive(Clone)]
struct Packed {
    data: Arc<Vec<u8>>,
    revision: u64,
    calculation: u64,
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
    /// Set for an encrypted document. Its recovery points are sealed with it.
    credential: Option<Arc<Credential>>,
    log: Arc<RecoveryLog>,
    schedule: Autosave,
    status: FileStatus,
    /// What a document without a file can be read from again. No point of an older revision is kept beside it.
    base: Option<Packed>,
    /// The result of the last `encode`, which becomes the base once the host has stored it.
    encoded: Option<Packed>,
    saving: Option<Saving>,
    conflict: bool,
    captures: u64,
    stored: Option<Stored>,
    recovered: Option<Recovered>,
    /// The revision this document was opened at.
    opened_at: u64,
    /// Whether its own branch has a point. Until then a recovered copy lives in its parent.
    pointed: bool,
    point: Option<PointJob>,
    save: Option<SaveJob>,
}

struct PointJob {
    request: DueRequest,
    capture: u64,
    /// Whether the content was sent as a change of an earlier point.
    change: bool,
    task: Task<Option<recovery::Written>, KeepError>,
}

struct SaveJob {
    request: RequestId,
    operation: OperationId,
    task: Task<Result<Receipt, CommitError>, ()>,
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
        credential: Option<Arc<Credential>>,
        status: FileStatus,
        now_ms: u64,
    ) -> Result<Self, KeepError> {
        let id = DocumentId::for_worker()?;
        let origin = file.as_ref().map(|file| Origin {
            path: file.path.clone(),
            fingerprint: file.target.fingerprint,
        });
        let log = custody.log((id, app), (origin, parent), credential.as_deref())?;
        let state = state(id, &status, file.as_ref(), None, false);
        Ok(Self {
            id,
            app,
            log: Arc::new(log),
            schedule: Autosave::new(&state, now_ms),
            file,
            credential,
            status,
            base: None,
            encoded: None,
            saving: None,
            conflict: false,
            captures: 0,
            stored: None,
            recovered: None,
            opened_at: status.revision,
            pointed: false,
            point: None,
            save: None,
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

    pub(super) fn branch(&self) -> BranchId {
        self.log.branch()
    }

    pub(super) fn awaits_result(&self) -> bool {
        self.saving.as_ref().is_some_and(|saving| !saving.unknown)
    }

    fn observe(&mut self, status: FileStatus) {
        self.status = status;
    }

    /// The current revision with its bytes.
    fn packed(&self, data: &[u8]) -> Packed {
        Packed {
            data: Arc::new(data.to_vec()),
            revision: self.status.revision,
            calculation: self.status.calculation,
        }
    }

    /// Give up the points that `base` replaces. Nobody may be offered older content than the host has stored.
    fn retire_points(&mut self, custody: &Custody, base: &Packed) -> Result<(), KeepError> {
        let older = match self.log.last_point()? {
            Some((_, point)) => {
                (point.revision, point.calculation) <= (base.revision, base.calculation)
            }
            None => self.log.parent().is_some(),
        };
        if older {
            let document = (self.id, self.app);
            let log = custody.log(document, (None, None), self.credential.as_deref())?;
            self.log.discard()?;
            self.log = Arc::new(log);
            (self.pointed, self.stored) = (false, None);
            self.schedule = Autosave::new(&self.state(), self.schedule.now_ms());
        }
        Ok(())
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
    credential: Option<Arc<Credential>>,
    /// `None` when the host itself was lost.
    last_revision: Option<u64>,
    saved_revision: u64,
    /// The content of a document without a file, if the host still has it.
    base: Option<Packed>,
    now_ms: u64,
}

impl Lost {
    /// Whether the point that was found has more than the host itself.
    fn is_newer(&self, found: &Recovery) -> bool {
        self.base.as_ref().is_none_or(|base| {
            let point = found.finding().point;
            point.is_some_and(|point| {
                (point.revision, point.calculation) > (base.revision, base.calculation)
            })
        })
    }

    /// `None` for a branch that is not this application's to take over.
    fn of(entry: &Listed, app: DocumentApp, now_ms: u64) -> Option<Result<Self, KeepError>> {
        match &entry.state {
            BranchState::Waiting(branch) if branch.app == app => Some(Ok(Self {
                branch: entry.id,
                app,
                file: entry.target.clone(),
                credential: None,
                last_revision: None,
                saved_revision: 0,
                base: None,
                now_ms,
            })),
            BranchState::Faulty(fault) => Some(Err(recovery::Error::Fault(*fault).into())),
            _ => None,
        }
    }
}

impl Record {
    fn keeping(binding: Binding, kept: Kept) -> Self {
        Self {
            binding: Some(binding),
            revision: kept.status.revision,
            interruption: Interruption::None,
            kept: Box::new(kept),
        }
    }
}

impl Instance<'_> {
    fn owner(&self, target: &FileTarget) -> Option<SessionKey> {
        self.sessions
            .iter()
            .find(|(_, record)| {
                let file = record.kept.file.as_ref();
                file.is_some_and(|file| file.target.identity == target.identity)
            })
            .map(|(&key, _)| key)
    }

    /// Open a file for editing, or find the document that has it open under any of its names.
    pub fn open_file(&mut self, path: &Path, now_ms: u64) -> Result<FileOpened, KeepError> {
        self.open_owned(path, None, now_ms)
    }

    /// As `open_file`, for an encrypted file. The credential stays in memory until it is closed.
    pub fn open_protected_file(
        &mut self,
        path: &Path,
        credential: Credential,
        now_ms: u64,
    ) -> Result<FileOpened, KeepError> {
        self.open_owned(path, Some(Arc::new(credential)), now_ms)
    }

    /// Whether a document that is open already may be shown to somebody who gives this credential.
    fn check_credential(
        &mut self,
        key: SessionKey,
        given: Option<&Credential>,
    ) -> Result<(), KeepError> {
        if let Some(held) = &self.keeping(key)?.credential {
            let given = given.ok_or(Error::PasswordRequired)?;
            if given.as_bytes() != held.as_bytes() {
                return Err(Error::InvalidPassword.into());
            }
        }
        Ok(())
    }

    fn open_owned(
        &mut self,
        path: &Path,
        credential: Option<Arc<Credential>>,
        now_ms: u64,
    ) -> Result<FileOpened, KeepError> {
        self.detect_exit()?;
        let file = OwnFile::pin(path)?;
        if let Some(key) = self.owner(&file.target) {
            self.check_credential(key, credential.as_deref())?;
            return Ok(FileOpened::Existing(key));
        }
        let own = (file.clone(), credential.clone());
        let open = |worker: &mut Worker, session| own.0.lend(worker, session, own.1.as_deref());
        self.open_kept(open, Some(file), credential, now_ms)
            .map(FileOpened::New)
    }

    /// Open bytes that belong to no file yet, such as a new document.
    pub fn open_untitled(&mut self, data: &[u8], now_ms: u64) -> Result<SessionKey, KeepError> {
        self.open_loose(data, None, now_ms)
    }

    /// As `open_untitled`, for an encrypted package. The credential stays in memory until it is closed.
    pub fn open_untitled_protected(
        &mut self,
        data: &[u8],
        credential: Credential,
        now_ms: u64,
    ) -> Result<SessionKey, KeepError> {
        self.open_loose(data, Some(Arc::new(credential)), now_ms)
    }

    fn open_loose(
        &mut self,
        data: &[u8],
        credential: Option<Arc<Credential>>,
        now_ms: u64,
    ) -> Result<SessionKey, KeepError> {
        self.detect_exit()?;
        let own = credential.clone();
        let open =
            |worker: &mut Worker, session| Ok(worker.open_data(session, data, own.as_deref())?);
        let key = self.open_kept(open, None, credential, now_ms)?;
        let kept = self.keeping(key)?;
        kept.base = Some(kept.packed(data));
        Ok(key)
    }

    fn open_kept(
        &mut self,
        open: impl FnOnce(&mut Worker, SessionHandle) -> Result<DocumentHandle, KeepError>,
        file: Option<OwnFile>,
        credential: Option<Arc<Credential>>,
        now_ms: u64,
    ) -> Result<SessionKey, KeepError> {
        let custody = self.custody.clone();
        let app = self.app;
        let number = self.opened.checked_add(1).ok_or(Error::ResourceLimit)?;
        let worker = self.ensure_worker()?;
        let binding = Binding::with(worker, open)?;
        let ready = worker
            .file_status(binding.session, binding.document)
            .map_err(KeepError::from)
            .and_then(|status| Kept::new(&custody, app, file, None, credential, status, now_ms));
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
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        Ok(&mut record.kept)
    }

    /// Read the state of a document's file as the host shows it.
    pub fn file_state(&mut self, key: SessionKey) -> Result<FileState, KeepError> {
        self.refresh(key)?;
        Ok(self.keeping(key)?.state())
    }

    /// The path a document is saved to. A recovered copy has none.
    pub fn file_path(&self, key: SessionKey) -> Result<Option<&Path>, KeepError> {
        let record = self.record(key)?;
        let kept = &record.kept;
        Ok(kept.file.as_ref().map(|file| file.path.as_path()))
    }

    pub fn autosave(&mut self, key: SessionKey) -> Result<&mut Autosave, KeepError> {
        Ok(&mut self.keeping(key)?.schedule)
    }

    /// The operation of a save whose result is not known, for the host's own records.
    pub fn open_operation(&self, key: SessionKey) -> Result<Option<OperationId>, KeepError> {
        let record = self.record(key)?;
        let kept = &record.kept;
        Ok(kept.saving.as_ref().map(|saving| saving.operation))
    }

    pub fn recovered(&self, key: SessionKey) -> Result<Option<&Recovered>, KeepError> {
        let record = self.record(key)?;
        let kept = &record.kept;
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
        let kept = &mut *record.kept;
        let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
        let result = run(worker, binding, kept);
        let confirmed = kept.status.revision;
        record.revision = record.revision.max(confirmed);
        if worker.lost(result.is_err())? {
            let unknown = matches!(&result, Err(KeepError::Refused(failure))
                if failure.code == ErrorCode::CommitUnknown);
            self.invalidate(result.is_err().then_some(key), unknown);
        }
        result
    }

    /// Edit a kept document or one of its views. A lost worker answers with `CommitUnknown`.
    pub fn apply(&mut self, key: SessionKey, request: &Request) -> Result<Update, KeepError> {
        self.request(key, |worker, binding| {
            worker.apply(binding.session, binding.document, request)
        })
    }

    /// As `apply`, and stop the request once `cancelled` says so. A stopped request changes nothing.
    pub fn apply_until(
        &mut self,
        key: SessionKey,
        request: &Request,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Update, KeepError> {
        self.request(key, |worker, binding| {
            let ticket = worker.submit(binding.session, binding.document, request)?;
            let mut stopped = false;
            while let Outcome::Pending(_) = worker.outcome(&ticket)? {
                if !stopped && cancelled() {
                    worker.cancel(&ticket)?;
                    stopped = true;
                }
                std::thread::sleep(WATCH_STEP);
            }
            let update = worker.wait(&ticket)?;
            worker.confirm(&ticket)?;
            Ok(update)
        })
    }

    fn request(
        &mut self,
        key: SessionKey,
        run: impl FnOnce(&mut Worker, Binding) -> Result<Update, Failure>,
    ) -> Result<Update, KeepError> {
        let before = self.record(key)?.revision;
        let update = self.with_worker(key, |worker, binding, kept| {
            let update = run(worker, binding)?;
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

    /// The version its worker confirmed last, without asking it.
    pub fn version(&self, key: SessionKey) -> Result<Revision, KeepError> {
        let status = &self.record(key)?.kept.status;
        Ok(Revision {
            revision: status.revision,
            calculation: status.calculation,
            external: status.external,
        })
    }

    /// Add a font for the text of one document. One reopened after a loss needs it again.
    pub fn attach_font(&mut self, key: SessionKey, font: &[u8]) -> Result<(), KeepError> {
        self.with_worker(key, |worker, binding, _| {
            Ok(worker.font_data(binding.session, binding.document, font)?)
        })
    }

    /// Bring the picture of a view up to date at exactly this revision.
    pub fn paint(
        &mut self,
        key: SessionKey,
        (view, revision): (u64, u64),
        surface: &mut Surface,
    ) -> Result<(), KeepError> {
        self.with_worker(key, |worker, binding, _| {
            let (session, document) = (binding.session, binding.document);
            Ok(worker.refresh(session, document, (view, revision), surface)?)
        })
    }

    /// Encode one revision in the document's own format, for a host that stores the bytes itself.
    pub fn encode(&mut self, key: SessionKey, revision: u64) -> Result<Vec<u8>, KeepError> {
        // The bytes of a document with a file must not replace those of a save that still runs.
        let own = self.keeping(key)?.file.is_some();
        self.with_worker(key, |worker, binding, kept| {
            let (session, document) = (binding.session, binding.document);
            if own {
                return Ok(worker.export(session, document, revision)?.read_to_end()?);
            }
            let (data, _) = worker.encode_file(session, document, revision)?;
            kept.encoded = Some(kept.packed(&data));
            Ok(data)
        })
    }

    /// Note that the host stored the bytes of the last `encode`. Only for a document without a file.
    pub fn mark_saved(
        &mut self,
        key: SessionKey,
        revision: u64,
        calculation: u64,
    ) -> Result<Saved, KeepError> {
        if self.keeping(key)?.file.is_some() {
            return Err(SaveError::WrongTarget.into());
        }
        // A point that is being written belongs to the log that may end here.
        self.collect(key, true, None)?;
        let custody = self.custody.clone();
        let base = self.with_worker(key, |worker, binding, kept| {
            let (session, document) = (binding.session, binding.document);
            let encoded = kept.encoded.take_if(|encoded| {
                (encoded.revision, encoded.calculation) == (revision, calculation)
            });
            let encoded = encoded.ok_or(Error::StaleRevision)?;
            kept.observe(worker.mark_saved(session, document, revision, calculation)?);
            Ok(encoded)
        })?;
        let kept = self.keeping(key)?;
        // The host has stored the content either way, and the base is preferred to an older point.
        if let Err(error) = kept.retire_points(&custody, &base) {
            eprintln!("stage=retire_points session={} error={error:?}", key.number);
        }
        kept.base = Some(base);
        let state = kept.state();
        kept.schedule.note_saved(&state)?;
        self.saved(key)
    }

    /// Run one step of a show of a kept document. See `Worker::play`.
    pub fn play(
        &mut self,
        key: SessionKey,
        revision: u64,
        now_ms: u64,
        command: PlayCommand,
    ) -> Result<PlaybackState, KeepError> {
        self.with_worker(key, |worker, binding, _| {
            let (session, document) = (binding.session, binding.document);
            Ok(worker.play(session, document, revision, now_ms, command)?)
        })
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
        mut target: Target,
    ) -> Result<Option<Write>, KeepError> {
        if purpose.owns_target() {
            let own = |file: &OwnFile| file.target;
            let before = self.keeping(key)?.file.as_ref().map(own);
            self.collect_save(key, true, None)?;
            // An automatic save may just have replaced the file that the caller pinned.
            if let Some(file) = &self.keeping(key)?.file
                && purpose == Purpose::Save
                && target.pinned() == before
                && before != Some(file.target)
            {
                target = Target::existing(&file.path)?;
            }
        }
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
        self.collect_save(key, false, None)?;
        let storage = self.custody.storage.clone();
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
        let storage = self.custody.storage.clone();
        let confirmed = self.record(key)?.revision;
        let kept = self.keeping(key)?;
        let saving = kept.saving.take().ok_or(KeepError::UnknownSave)?;
        kept.file = Some(file);
        (kept.base, kept.encoded) = (None, None);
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
        let storage = self.custody.storage.clone();
        let Some(write) = self.prepare_save(key, purpose, target)? else {
            return self.saved(key);
        };
        let operation = write.operation();
        let result = storage.commit(write, &NEVER);
        let saved = self.finish_save(key, operation, &result)?;
        conclude(saved, result)
    }

    /// Only losses that follow each other isolate a document, so finished work starts afresh.
    fn completed(&mut self, key: SessionKey) {
        if let Some(record) = self.sessions.get_mut(&key)
            && record.binding.is_some()
        {
            record.interruption = Interruption::None;
        }
    }

    /// Start the work that is due for every open document and report what has finished since.
    ///
    /// This asks the worker for short answers only. Points and automatic saves are written by tasks,
    /// and trouble with one document does not stop the others.
    pub fn poll(&mut self, clocks: &Clocks) -> Result<Vec<(SessionKey, KeptEvent)>, Error> {
        self.detect_exit()?;
        let keys: Vec<_> = self.sessions.keys().copied().collect();
        for key in keys {
            let polled = self
                .collect(key, false, Some(clocks))
                .and_then(|()| self.poll_one(key, clocks));
            if let Err(error) = polled {
                eprintln!("stage=custody_poll session={} error={error:?}", key.number);
                self.events.push((key, KeptEvent::Failed(error)));
            }
        }
        Ok(std::mem::take(&mut self.events))
    }

    /// Wait for all running points and saves and report how they ended.
    pub fn finish_work(
        &mut self,
        clocks: &Clocks,
    ) -> Result<Vec<(SessionKey, KeptEvent)>, KeepError> {
        let keys: Vec<_> = self.sessions.keys().copied().collect();
        for key in keys {
            while self.is_working(key) {
                self.collect(key, true, Some(clocks))?;
            }
        }
        Ok(std::mem::take(&mut self.events))
    }

    /// Write a recovery point of one document now and wait for it. Nothing is written when a point or
    /// the file holds its content already.
    pub fn write_point(&mut self, key: SessionKey, clocks: &Clocks) -> Result<(), KeepError> {
        self.detect_exit()?;
        if self.record(key)?.binding.is_none() {
            return Err(Error::InvalidHandle.into());
        }
        self.collect(key, true, Some(clocks))?;
        let earlier = self.events.len();
        self.keeping(key)?.schedule.hasten_recovery(true);
        let polled = self.poll_one(key, clocks);
        self.keeping(key)?.schedule.hasten_recovery(false);
        polled?;
        while self.keeping(key)?.point.is_some() {
            self.collect(key, true, Some(clocks))?;
        }
        let point = |event: &(SessionKey, KeptEvent)| matches!(event.1, KeptEvent::Point(_));
        let found = self.events[earlier..].iter().position(point);
        if let Some(at) = found
            && let KeptEvent::Point(result) = self.events.remove(earlier + at).1
        {
            return result.map(drop);
        }
        match self.keeping(key)?.schedule.status().unprotected_since {
            None => Ok(()),
            Some(_) => Err(Error::ProtectionUnavailable.into()),
        }
    }

    fn is_working(&self, key: SessionKey) -> bool {
        let record = self.sessions.get(&key);
        record.is_some_and(|record| record.kept.point.is_some() || record.kept.save.is_some())
    }

    /// A commit always ends with a result, so nothing that depends on it goes on before.
    pub(super) fn finish_saves(&mut self) {
        let keys: Vec<_> = self.sessions.keys().copied().collect();
        for key in keys {
            if let Err(error) = self.collect_save(key, true, None) {
                eprintln!("stage=finish_save session={} error={error:?}", key.number);
            }
        }
    }

    fn poll_one(&mut self, key: SessionKey, clocks: &Clocks) -> Result<(), KeepError> {
        if self.record(key)?.binding.is_none() {
            return Ok(());
        }
        self.refresh(key)?;
        let now = (clocks.monotonic_ms)();
        let kept = self.keeping(key)?;
        let state = kept.state();
        for action in kept.schedule.poll(&state, now)? {
            match action {
                AutosaveAction::Start(request) if request.task == AutosaveTask::Recovery => {
                    if let Err(error) = self.start_point(key, request, clocks) {
                        self.end_point(key, request.id, Err(error), now)?;
                    }
                }
                AutosaveAction::Start(request) => match self.start_save(key, request.id) {
                    Ok(true) => {}
                    Ok(false) => {
                        let saved = self.saved(key);
                        self.end_save(key, request.id, saved, now)?;
                    }
                    Err(error) => self.end_save(key, request.id, Err(error), now)?,
                },
                // A commit cannot be recalled, and its result decides what happens next.
                AutosaveAction::Cancel(_) => {}
                AutosaveAction::Escalate { since, .. } => self.events.push((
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

    fn start_point(
        &mut self,
        key: SessionKey,
        request: DueRequest,
        clocks: &Clocks,
    ) -> Result<(), KeepError> {
        let scheduler = self.custody.scheduler.clone();
        let clocks = clocks.clone();
        self.with_worker(key, |worker, binding, kept| {
            let capture = kept.captures + 1;
            kept.captures = capture;
            let revision = kept.status.revision;
            let (session, document) = (binding.session, binding.document);
            let answer =
                worker.request_capture(session, document, (revision, capture), kept.stored)?;
            let running = kept.schedule.status().recovery;
            let schedule = Schedule::of(&running.ok_or(AutosaveError::UnknownRequest)?);
            let log = Arc::clone(&kept.log);
            // The point has to be there whatever happens to the document or to this handle.
            let spec = TaskSpec::new(Queue::Standard)
                .document(kept.id)
                .deadline(Instant::now() + POINT_TIME)
                .detached();
            let task = scheduler.submit(spec, &[], move |context| {
                let data = answer.read().map_err(KeepError::from)?;
                if data.is_empty() {
                    return Ok(None);
                }
                let capture = log.receive(data).map_err(KeepError::from)?;
                let hooks = Hooks {
                    monotonic_ms: &*clocks.monotonic_ms,
                    wall_ms: &*clocks.wall_ms,
                    progress: &|done| context.progress(done.written, Some(done.total)),
                };
                let written = log.write(&capture, schedule, hooks, context.cancel_flag());
                Ok(Some(written.map_err(KeepError::from)?))
            });
            kept.point = Some(PointJob {
                request,
                capture,
                change: kept.stored.is_some(),
                task: task.map_err(|_| Error::ResourceLimit)?,
            });
            Ok(())
        })
    }

    /// False when the file is current already.
    fn start_save(&mut self, key: SessionKey, request: RequestId) -> Result<bool, KeepError> {
        let Custody {
            storage, scheduler, ..
        } = self.custody.clone();
        let path = self.file_path(key)?.map(Path::to_path_buf);
        let path = path.ok_or(SaveError::File(FileError::NeedsNewFile))?;
        let target = Target::existing(&path)?;
        let Some(write) = self.prepare_save(key, Purpose::Save, target)? else {
            return Ok(false);
        };
        let operation = write.operation();
        let kept = self.keeping(key)?;
        let spec = TaskSpec::new(Queue::Standard).document(kept.id).detached();
        let task = scheduler.submit(spec, &[], move |context| {
            Ok(storage.commit(write, context.cancel_flag()))
        });
        let Ok(task) = task else {
            // Nothing was handed over, so this commit has never begun.
            self.finish_save(key, operation, &Err(CommitError::Cancelled))?;
            return Err(Error::ResourceLimit.into());
        };
        kept.save = Some(SaveJob {
            request,
            operation,
            task,
        });
        Ok(true)
    }

    /// Take in the work of one document that has ended, or wait for it.
    fn collect(
        &mut self,
        key: SessionKey,
        wait: bool,
        clocks: Option<&Clocks>,
    ) -> Result<(), KeepError> {
        let kept = self.keeping(key)?;
        let ended = |job: &mut PointJob| wait || job.task.status().state.is_final();
        if let Some(job) = kept.point.take_if(ended) {
            let result = job.task.wait().map_err(|error| match error {
                TaskError::Failed(error) => error,
                TaskError::Cancelled => recovery::Error::Cancelled.into(),
                error => {
                    eprintln!("stage=recovery_task error={error:?}");
                    Error::InternalError.into()
                }
            });
            if let Ok(Some(written)) = &result {
                kept.pointed = true;
                kept.stored = Some(Stored {
                    capture: job.capture,
                    sequence: written.point.sequence,
                });
            }
            let missing = matches!(
                result,
                Err(KeepError::Recovery(recovery::Error::Fault(Fault::Missing)))
            );
            if missing {
                kept.stored = None;
            }
            let mut result = result;
            if missing
                && job.change
                && let Some(clocks) = clocks
            {
                // Stored blocks are gone, so this point has to bring everything again.
                match self.start_point(key, job.request, clocks) {
                    Ok(()) => return self.collect_save(key, wait, Some(clocks)),
                    Err(error) => result = Err(error),
                }
            }
            let now = clocks.map(|clocks| (clocks.monotonic_ms)());
            let now = now.unwrap_or(self.keeping(key)?.schedule.now_ms());
            self.end_point(key, job.request.id, result, now)?;
        }
        self.collect_save(key, wait, clocks)
    }

    fn collect_save(
        &mut self,
        key: SessionKey,
        wait: bool,
        clocks: Option<&Clocks>,
    ) -> Result<(), KeepError> {
        let kept = self.keeping(key)?;
        let ended = |job: &mut SaveJob| wait || job.task.status().state.is_final();
        let Some(job) = kept.save.take_if(ended) else {
            return Ok(());
        };
        // A task that broke off may still have committed. The record knows.
        let result = job.task.wait().unwrap_or(Err(CommitError::InternalError));
        let now = clocks.map(|clocks| (clocks.monotonic_ms)());
        let now = now.unwrap_or(kept.schedule.now_ms());
        let saved = self
            .finish_save(key, job.operation, &result)
            .and_then(|saved| conclude(saved, result));
        self.end_save(key, job.request, saved, now)
    }

    fn end_point(
        &mut self,
        key: SessionKey,
        request: RequestId,
        result: Result<Option<recovery::Written>, KeepError>,
        now_ms: u64,
    ) -> Result<(), KeepError> {
        let outcome = match &result {
            Ok(Some(_)) => RecoveryOutcome::Written,
            // A save took this content in, which the next poll sees.
            Ok(None) => RecoveryOutcome::Cancelled,
            Err(KeepError::Recovery(error)) => error.into(),
            Err(KeepError::Refused(failure))
                if failure.code == ErrorCode::ProtectionUnavailable =>
            {
                RecoveryOutcome::Unavailable
            }
            Err(error) => RecoveryOutcome::Failed(file_error(error)),
        };
        if result.is_ok() {
            self.completed(key);
        }
        if let Some(event) = result.transpose() {
            self.events.push((key, KeptEvent::Point(event)));
        }
        let schedule = &mut self.keeping(key)?.schedule;
        Ok(schedule.finish_recovery(request, outcome, now_ms)?)
    }

    fn end_save(
        &mut self,
        key: SessionKey,
        request: RequestId,
        result: Result<Saved, KeepError>,
        now_ms: u64,
    ) -> Result<(), KeepError> {
        let kept = self.keeping(key)?;
        let outcome = match (&result, &kept.file) {
            (Ok(_), Some(file)) => SaveOutcome::Committed(file.target),
            (Err(KeepError::Unsettled(_)), _) => SaveOutcome::Unknown,
            (Err(KeepError::Save(error)), _) => error.into(),
            (Err(error), _) => SaveOutcome::Failed(file_error(error).into()),
            (Ok(_), None) => SaveOutcome::Cancelled,
        };
        let finished = kept.schedule.finish_save(request, outcome, now_ms);
        self.events.push((key, KeptEvent::Save(result)));
        Ok(finished?)
    }

    /// When `poll` next has work if nothing is edited before. Running work is asked about again soon.
    pub fn next_due_ms(&self) -> Option<u64> {
        (self.sessions.values())
            .filter_map(|record| {
                let kept = &record.kept;
                let working = kept.point.is_some() || kept.save.is_some();
                let soon = working.then(|| kept.schedule.now_ms() + WORK_POLL_MS);
                let due = (record.binding.is_some()).then(|| kept.schedule.next_due_ms());
                [soon, due.flatten()].into_iter().flatten().min()
            })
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
    ) -> Result<Binding, KeepError> {
        self.settle_lost(key)?;
        if self.listed.is_none() {
            self.listed = Some(self.custody.store.branches()?);
        }
        let last_revision = self.record(key)?.revision;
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
            credential: kept.credential.clone(),
            last_revision: Some(last_revision),
            saved_revision: kept.status.saved_revision,
            base: kept.base.clone(),
            now_ms: kept.schedule.now_ms(),
        };
        let (binding, kept) = self
            .reopen(session, lost)?
            .ok_or(recovery::Error::NothingToRecover)?;
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        record.revision = kept.status.revision;
        *record.kept = kept;
        Ok(binding)
    }

    /// `None` when the lost host had saved everything, so that there is nothing to show again.
    fn reopen(
        &mut self,
        session: SessionHandle,
        lost: Lost,
    ) -> Result<Option<(Binding, Kept)>, KeepError> {
        let custody = self.custody.clone();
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
            Err(recovery::Error::Fault(fault)) if reads_file || lost.base.is_some() => {
                eprintln!(
                    "stage=recovery_branch branch={} code={fault:?}",
                    lost.branch
                );
                None
            }
            Err(error) => return Err(error.into()),
        };
        let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
        let credential = lost.credential.as_deref();
        let mut opened = None;
        while opened.is_none()
            && let Some(found) = &mut recovery
            && lost.is_newer(found)
            && matches!(
                found.finding().verdict,
                Verdict::Recover | Verdict::KeepBoth(_)
            )
        {
            let rebuilt = found
                .pack(credential.map(Credential::as_bytes))
                .map_err(KeepError::from)
                .and_then(|packed| Ok(worker.rebuild(session, &packed, credential)?));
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
        let (document, resumed) = opened.unzip();
        let base = lost.base;
        let (from, document, file, parent, held_revision) = match (document, point, lost.file) {
            (Some(document), Some(point), _) => {
                let parent = Some(point.point);
                (Restored::Point, document, None, parent, point.revision)
            }
            _ if let Some(base) = &base => {
                let document = worker.open_data(session, &base.data, credential)?;
                (Restored::Bytes, document, None, None, base.revision)
            }
            (_, _, Some(path)) if reads_file => {
                let file = OwnFile::pin(&path)?;
                let document = file.lend(worker, session, credential)?;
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
        let mut kept = Kept::new(
            &custody,
            lost.app,
            file,
            parent,
            lost.credential,
            status,
            lost.now_ms,
        )?;
        let damaged = finding.as_ref().is_some_and(|f| !f.damaged.is_empty());
        if from == Restored::Bytes {
            kept.base = base.map(|base| kept.packed(&base.data));
        }
        kept.recovered = Some(Recovered {
            from,
            finding,
            last_revision: lost.last_revision,
            held_revision,
            resumed,
        });
        if saved {
            recovery.map(Recovery::finish).transpose()?;
        } else if from == Restored::Bytes && !damaged {
            recovery.map(Recovery::discard).transpose()?;
        }
        Ok(Some((binding, kept)))
    }

    /// Take over what an earlier host left behind. Each branch succeeds or fails on its own.
    ///
    /// `None` stands for a branch whose content is in its file. Branches of other applications and
    /// of documents that are still open somewhere are left alone. An encrypted document needs its
    /// credential and is taken over with `recover_branch`.
    pub fn recover_lost(&mut self, now_ms: u64) -> Result<Vec<LostBranch>, KeepError> {
        self.detect_exit()?;
        let custody = self.custody.clone();
        let settled = custody.storage.resolve()?;
        let listed = custody.store.branches()?;
        let lost: Vec<_> = (listed.iter())
            .filter(|entry| self.copy_of(entry.id).is_none())
            .filter_map(|entry| Some((entry.id, Lost::of(entry, self.app, now_ms)?)))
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
        self.forget_records(settled)?;
        Ok(found)
    }

    /// The open copy of a branch. The branch holds its only point until the copy has one of its own,
    /// so a second copy that is given up would take it away.
    fn copy_of(&self, branch: BranchId) -> Option<SessionKey> {
        let mut sessions = self.sessions.iter();
        let copy = sessions.find(|(_, record)| {
            let parent = record.kept.log.parent();
            parent.is_some_and(|parent| parent.branch == branch)
        });
        copy.map(|(&key, _)| key)
    }

    /// Take over one branch of a lost host, with the credential of its document if it had one.
    /// One that is taken over already gives the document that shows it.
    pub fn recover_branch(
        &mut self,
        branch: BranchId,
        credential: Option<Credential>,
        now_ms: u64,
    ) -> Result<Option<SessionKey>, KeepError> {
        self.detect_exit()?;
        if let Some(key) = self.copy_of(branch) {
            self.check_credential(key, credential.as_ref())?;
            return Ok(Some(key));
        }
        let custody = self.custody.clone();
        let settled = custody.storage.resolve()?;
        let listed = custody.store.branches()?;
        let lost = (listed.iter())
            .find(|entry| entry.id == branch)
            .and_then(|entry| Lost::of(entry, self.app, now_ms));
        self.listed = Some(listed);
        let lost = Lost {
            credential: credential.map(Arc::new),
            ..lost.ok_or(recovery::Error::NothingToRecover)??
        };
        let key = self.adopt(lost)?;
        self.forget_records(settled)?;
        Ok(key)
    }

    /// Drop the records of finished commits, except those an undecided branch still depends on.
    fn forget_records(&self, settled: Vec<Lookup>) -> Result<(), KeepError> {
        let custody = self.custody.clone();
        let branches = custody.store.branches()?;
        if (branches.iter()).any(|branch| matches!(branch.state, BranchState::Faulty(_))) {
            return Ok(());
        }
        let needed: Vec<_> = branches.iter().flat_map(|branch| &branch.open).collect();
        for lookup in settled {
            if let Lookup::Settled(settled) = lookup
                && settled.resolution == Resolution::Committed
                && !needed.contains(&&settled.operation)
            {
                custody.storage.acknowledge(settled.operation)?;
            }
        }
        Ok(())
    }

    fn adopt(&mut self, lost: Lost) -> Result<Option<SessionKey>, KeepError> {
        let number = self.opened.checked_add(1).ok_or(Error::ResourceLimit)?;
        let session = self.ensure_worker()?.open_session()?;
        let result = self.reopen(session, lost);
        let failed = result.is_err();
        if self.worker.as_mut().map(|w| w.lost(failed)).transpose()? == Some(true) {
            self.invalidate(None, false);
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
        self.collect_save(key, true, None)?;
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
    pub fn discard(&mut self, key: SessionKey) -> Result<(), KeepError> {
        self.detect_exit()?;
        self.close_kept(key, true)?;
        Ok(self.release(key)?)
    }
}

/// What a caller hears about a commit whose result has been taken in.
fn conclude(saved: Saved, result: Result<Receipt, CommitError>) -> Result<Saved, KeepError> {
    match result {
        Err(CommitError::Conflict(conflict)) => Err(SaveError::Conflict(conflict.reason).into()),
        Err(CommitError::Io { kind, .. }) => Err(KeepError::Io(kind)),
        Err(CommitError::Unsettled { operation, .. }) => Err(KeepError::Unsettled(operation)),
        _ => Ok(saved),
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
        credential: Option<&Credential>,
    ) -> Result<DocumentHandle, KeepError> {
        let document = worker.open_lent(session, &File::open(&self.path)?, credential)?;
        if Self::pin(&self.path)?.target != self.target {
            worker.close_document(session, document)?;
            return Err(SaveError::Conflict(ConflictReason::Changed).into());
        }
        Ok(document)
    }
}
