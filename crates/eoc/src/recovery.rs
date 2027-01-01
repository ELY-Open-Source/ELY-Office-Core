//! Recovery points that survive the loss of the process, the original file and older points.

mod blocks;
mod files;
mod format;
#[cfg(test)]
mod generated;
mod log;
mod reader;
mod retention;
mod transfer;

use std::fmt;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub use eoc_io::recovery::RecoverySecret;
use eoc_io::recovery::VaultError;
pub use format::SaveIntent;
pub use log::{Capture, Hooks, PointKind, RecoveryLog, Schedule, Step, Written};
pub(crate) use reader::RecordedSelection;
pub use reader::{
    CursorScope, DamagedPoint, Evidence, Finding, PointInfo, Reason, Rebuilt, Recovery, Restored,
    Uncovered, Verdict,
};
pub use retention::{Limits, Retention};
pub use transfer::{Earlier, Sent};

use crate::model::ModelError;
use crate::model::memory::MemoryError;
use crate::storage::{Held, OperationId};
use crate::tasks::{disk, on_disk};
use crate::{DocumentApp, FileError, Fingerprint, RecoveryOutcome};

/// Version of the files in a recovery directory, independent of the crate and the worker protocol.
pub const FORMAT_VERSION: u16 = 1;

const BRANCH: &str = "branch";
const SAVES: &str = "saves";
const CLOSED: &str = "closed";
const OWNER: &str = "owner.lock";
const READERS: &str = "readers.lock";
const POINTS: &str = "points";
const PACKS: &str = "packs";
const POINT: &str = "point";
const UNFINISHED_AGE: Duration = Duration::from_secs(3600);

/// One line of edits. A recovered copy starts a new branch, so the two never overwrite each other.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct BranchId([u8; 16]);

impl BranchId {
    fn new() -> Result<Self, Error> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable(Unavailable::Random))?;
        Ok(Self(bytes))
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn to_bytes(self) -> [u8; 16] {
        self.0
    }

    fn parse(name: &str) -> Option<Self> {
        (name.len() == 32 && !name.starts_with('+'))
            .then(|| u128::from_str_radix(name, 16).ok())
            .flatten()
            .map(|value| Self(value.to_be_bytes()))
    }
}

impl fmt::Display for BranchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", u128::from_be_bytes(self.0))
    }
}

impl fmt::Debug for BranchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PointRef {
    pub branch: BranchId,
    pub sequence: u64,
}

impl Fingerprint {
    /// `None` when nothing is at the path.
    pub fn at(path: &Path) -> io::Result<Option<Self>> {
        match File::open(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            file => Self::read(&file?).map(Some),
        }
    }
}

/// The file a branch was opened from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Origin {
    pub path: PathBuf,
    pub fingerprint: Fingerprint,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Branch {
    pub id: BranchId,
    pub created_ms: u64,
    pub app: DocumentApp,
    pub origin: Option<Origin>,
    /// The recovery point this branch continues.
    pub parent: Option<PointRef>,
    /// Restoring needs the document's credential.
    pub protected: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unavailable {
    Random,
    KeyDerivation,
    /// The document's protection cannot be written again.
    Protection,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Fault {
    Missing,
    Damaged,
    /// Written by a later release. The files are left exactly as they are.
    Unsupported {
        version: u16,
    },
    Io(io::ErrorKind),
}

impl From<io::Error> for Fault {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Damaged,
            kind => Self::Io(kind),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Error {
    File(FileError),
    Unavailable(Unavailable),
    Fault(Fault),
    WrongDocument,
    Closed,
    Cancelled,
    /// The branch belongs to a document that is still open somewhere.
    InUse,
    Superseded {
        revision: u64,
    },
    Unsaved {
        revision: u64,
    },
    NothingToRecover,
    Capacity {
        needed: u64,
        limit: u64,
    },
    UnknownSave,
    Io {
        step: Step,
        kind: io::ErrorKind,
    },
    InternalError,
}

impl From<FileError> for Error {
    fn from(error: FileError) -> Self {
        match error {
            FileError::ProtectionRequired => Self::Unavailable(Unavailable::Protection),
            FileError::Cancelled => Self::Cancelled,
            other => Self::File(other),
        }
    }
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::Cancelled => Self::Cancelled,
            other => Self::File(FileError::Model(other)),
        }
    }
}

impl From<MemoryError> for Error {
    fn from(error: MemoryError) -> Self {
        Self::File(FileError::Memory(error))
    }
}

impl From<&Error> for RecoveryOutcome {
    fn from(error: &Error) -> Self {
        let failed = match *error {
            // The point that came first is durable and at least as new.
            Error::Superseded { .. } => return Self::Written,
            Error::Cancelled | Error::Closed => return Self::Cancelled,
            Error::Unavailable(_) => return Self::Unavailable,
            Error::File(error) => error,
            Error::Io { kind, .. } | Error::Fault(Fault::Io(kind)) => FileError::Io(kind),
            Error::Fault(Fault::Missing) => FileError::Io(io::ErrorKind::NotFound),
            Error::Fault(Fault::Damaged) => FileError::Integrity,
            Error::Fault(Fault::Unsupported { .. }) => FileError::Unsupported,
            Error::Capacity { .. } => FileError::Limit,
            Error::InUse => FileError::Io(io::ErrorKind::ResourceBusy),
            Error::WrongDocument => ModelError::WrongDocument.into(),
            Error::Unsaved { .. }
            | Error::NothingToRecover
            | Error::UnknownSave
            | Error::InternalError => ModelError::InternalError.into(),
        };
        Self::Failed(failed)
    }
}

impl From<&Result<Written, Error>> for RecoveryOutcome {
    fn from(result: &Result<Written, Error>) -> Self {
        match result {
            Ok(_) => Self::Written,
            Err(error) => error.into(),
        }
    }
}

impl From<Fault> for Error {
    fn from(fault: Fault) -> Self {
        Self::Fault(fault)
    }
}

impl From<VaultError> for Error {
    fn from(error: VaultError) -> Self {
        match error {
            VaultError::RandomUnavailable => Self::Unavailable(Unavailable::Random),
            VaultError::KeyDerivation => Self::Unavailable(Unavailable::KeyDerivation),
            VaultError::CredentialRequired => Self::File(FileError::CredentialRequired),
            VaultError::InvalidCredential => Self::File(FileError::InvalidCredential),
            VaultError::Damaged => Self::Fault(Fault::Damaged),
            VaultError::Limit => Self::File(FileError::Limit),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BranchState {
    /// Its document is open.
    Open(Branch),
    /// Its owner is gone and nobody has decided about it yet.
    Waiting(Branch),
    Faulty(Fault),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Listed {
    pub id: BranchId,
    pub state: BranchState,
    /// The file this branch was last saved to or opened from.
    pub target: Option<PathBuf>,
    pub points: usize,
    /// Saves whose result only their commit records may still tell.
    pub open: Vec<OperationId>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Cleaned {
    pub branches: usize,
    pub points: usize,
    pub failures: Vec<(BranchId, io::ErrorKind)>,
}

/// A private local directory with one subdirectory for each branch.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

/// `None` while another holder has the lock.
fn try_lock(path: &Path) -> io::Result<Option<Held>> {
    let file = files::open_lock(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(Held::new(file))),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

fn closed(directory: &Path) -> io::Result<bool> {
    directory.join(CLOSED).try_exists()
}

/// Mark a branch as decided. Its content goes when the last reader has finished with it.
fn close_branch(directory: &Path) -> io::Result<()> {
    if !directory.join(BRANCH).try_exists()? {
        return Ok(());
    }
    if !closed(directory)? {
        files::replace(
            &directory.join(CLOSED),
            &format::frame(format::Kind::Closed, &[]),
        )?;
    }
    Ok(())
}

fn remove_closed(directory: &Path) -> io::Result<bool> {
    let Some(readers) = try_lock(&directory.join(READERS))? else {
        return Ok(false);
    };
    drop(readers);
    // Points go first, so an interrupted removal can never bring a discarded version back.
    for part in [POINTS, PACKS] {
        match fs::remove_dir_all(directory.join(part)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    fs::remove_dir_all(directory)?;
    Ok(true)
}

impl Store {
    /// `root` must be local, private to the user and kept across restarts.
    pub fn open(root: &Path) -> io::Result<Self> {
        disk(|| {
            if !root.try_exists()? {
                if let Some(parent) = root.parent() {
                    fs::create_dir_all(parent)?;
                }
                files::create_directory(root)?;
            }
            Ok(Self {
                root: fs::canonicalize(root)?,
            })
        })
    }

    fn directory(&self, id: BranchId) -> PathBuf {
        self.root.join(id.to_string())
    }

    fn ids(&self) -> io::Result<Vec<BranchId>> {
        let mut ids = Vec::new();
        for entry in fs::read_dir(&self.root)? {
            if let Some(id) = entry?.file_name().to_str().and_then(BranchId::parse) {
                ids.push(id);
            }
        }
        ids.sort_unstable();
        Ok(ids)
    }

    fn state(&self, id: BranchId) -> Result<Option<BranchState>, Fault> {
        let directory = self.directory(id);
        let path = directory.join(BRANCH);
        if closed(&directory)? || !path.try_exists()? {
            return Ok(None);
        }
        let (branch, _) = format::load_branch(&path)?;
        if branch.id != id {
            return Err(Fault::Damaged);
        }
        Ok(Some(if try_lock(&directory.join(OWNER))?.is_some() {
            BranchState::Waiting(branch)
        } else {
            BranchState::Open(branch)
        }))
    }

    /// Every undecided branch. One that cannot be read is reported and does not hide the others.
    pub fn branches(&self) -> io::Result<Vec<Listed>> {
        disk(|| self.list())
    }

    fn list(&self) -> io::Result<Vec<Listed>> {
        let mut found = Vec::new();
        for id in self.ids()? {
            match self.listed(id) {
                Ok(None) => {}
                Ok(Some(listed)) => found.push(listed),
                Err(fault) => {
                    eprintln!("stage=recovery_branch branch={id} code={fault:?}");
                    found.push(Listed {
                        id,
                        state: BranchState::Faulty(fault),
                        target: None,
                        points: 0,
                        open: Vec::new(),
                    });
                }
            }
        }
        Ok(found)
    }

    fn listed(&self, id: BranchId) -> Result<Option<Listed>, Fault> {
        let Some(state) = self.state(id)? else {
            return Ok(None);
        };
        let directory = self.directory(id);
        let (BranchState::Open(branch) | BranchState::Waiting(branch)) = &state else {
            return Err(Fault::Damaged);
        };
        let saves = format::Saves::load(&directory.join(SAVES))?;
        let target = saves
            .committed
            .map(|save| save.path)
            .or_else(|| branch.origin.as_ref().map(|origin| origin.path.clone()));
        Ok(Some(Listed {
            id,
            points: reader::points(&directory)?.len(),
            open: saves.open.iter().map(|save| save.operation).collect(),
            state,
            target,
        }))
    }

    /// Drop a branch that cannot be read, on the user's explicit decision.
    pub fn discard_faulty(&self, id: BranchId) -> Result<(), Error> {
        on_disk(|| self.drop_faulty(id))?
    }

    fn drop_faulty(&self, id: BranchId) -> Result<(), Error> {
        let directory = self.directory(id);
        match self.state(id) {
            Err(Fault::Missing | Fault::Damaged) => {}
            Err(fault) => return Err(fault.into()),
            Ok(_) => return Err(Error::InUse),
        }
        let step = |kind: io::Error| Error::Io {
            step: Step::Retain,
            kind: kind.kind(),
        };
        if try_lock(&directory.join(OWNER)).map_err(step)?.is_none() {
            return Err(Error::InUse);
        }
        close_branch(&directory).map_err(step)?;
        remove_closed(&directory).map_err(step).map(drop)
    }

    /// Remove decided branches and expired points. The last valid point of a waiting branch stays.
    pub fn clean(&self, limits: &Limits, wall_ms: u64) -> io::Result<Cleaned> {
        disk(|| {
            let mut report = Cleaned::default();
            for id in self.ids()? {
                if let Err(error) = self.clean_branch(id, limits, wall_ms, &mut report) {
                    eprintln!("stage=recovery_clean branch={id} code={error:?}");
                    report.failures.push((id, error.kind()));
                }
            }
            Ok(report)
        })
    }

    fn clean_branch(
        &self,
        id: BranchId,
        limits: &Limits,
        wall_ms: u64,
        report: &mut Cleaned,
    ) -> io::Result<()> {
        let directory = self.directory(id);
        let Some(owner) = try_lock(&directory.join(OWNER))? else {
            return Ok(());
        };
        if closed(&directory)? {
            drop(owner);
            report.branches += usize::from(remove_closed(&directory)?);
            return Ok(());
        }
        if !directory.join(BRANCH).try_exists()? {
            let age = SystemTime::now().duration_since(fs::metadata(&directory)?.modified()?);
            if age.is_ok_and(|age| age > UNFINISHED_AGE) {
                drop(owner);
                fs::remove_dir_all(&directory)?;
                report.branches += 1;
            }
            return Ok(());
        }
        // An unreadable header may belong to a later release, so nothing below it is touched.
        if format::load_branch(&directory.join(BRANCH)).is_err() {
            return Ok(());
        }
        let points = reader::points(&directory)?;
        let index = blocks::Index::scan(&directory.join(PACKS))?;
        let newest = points
            .iter()
            .rev()
            .find(|&&point| reader::verify(&directory, &index, point).is_ok());
        if let Some(&keep) = newest {
            report.points += retention::apply(&directory, limits, wall_ms, keep)?.removed_points;
        }
        Ok(())
    }
}
