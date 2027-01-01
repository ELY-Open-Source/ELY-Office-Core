mod batch;
mod commit;
#[cfg(test)]
mod generated;
mod held;
mod record;
mod session;
mod sys;
mod target;

use std::fmt;
use std::io;
use std::path::PathBuf;

use crate::model::{DocumentId, ModelError, Snapshot, Version};
use crate::{FileError, Fingerprint, Reservation, WorkbookSaveError};
pub use batch::{BatchError, BatchSink, BatchStream};
pub use commit::{InterruptedItem, Lookup, Resolution, Settled, Storage};
pub(crate) use held::Held;
pub use session::ReloadError;
pub use target::{Bound, Target, TargetError};

/// Durable file calls shared with the recovery store.
pub(crate) mod durable {
    use std::fs::File;
    use std::io::{self, Write};
    use std::path::{Path, PathBuf};

    use super::sys;
    use crate::tasks::disk;

    /// A file whose writes wait on an I/O slot. Put a buffer in front of it.
    pub struct SlotFile(pub File);

    impl Write for SlotFile {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            disk(|| self.0.write(data))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn flush(file: &File) -> io::Result<()> {
        sys::flush(file)
    }

    pub fn directory(path: &Path) -> io::Result<()> {
        sys::sync_directory(path)
    }

    /// Make a finished rename durable. False when the volume cannot flush directory entries.
    pub fn renamed(path: &Path) -> io::Result<bool> {
        sys::sync_found(path, path.parent().ok_or(io::ErrorKind::InvalidInput)?)
    }

    pub fn path_bytes(path: &Path) -> Vec<u8> {
        sys::name_bytes(path.as_os_str())
    }

    pub fn path_from(bytes: &[u8]) -> Option<PathBuf> {
        sys::name_from(bytes).map(PathBuf::from)
    }
}

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct OperationId([u8; 16]);

impl OperationId {
    fn new() -> Result<Self, SaveError> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| SaveError::RandomUnavailable)?;
        Ok(Self(bytes))
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn to_bytes(self) -> [u8; 16] {
        self.0
    }
}

impl fmt::Display for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:032x}", u128::from_be_bytes(self.0))
    }
}

impl fmt::Debug for OperationId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Purpose {
    /// Replace the file the document came from.
    Save,
    /// Write another path and make it the document's file.
    TakeOver,
    Copy,
    Export,
    RecoveryPoint,
}

impl Purpose {
    fn from_byte(byte: u8) -> Option<Self> {
        [
            Self::Save,
            Self::TakeOver,
            Self::Copy,
            Self::Export,
            Self::RecoveryPoint,
        ]
        .into_iter()
        .find(|&purpose| purpose as u8 == byte)
    }

    /// Whether success moves the save point and the document's path.
    pub fn owns_target(self) -> bool {
        matches!(self, Self::Save | Self::TakeOver)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Authorize,
    Record,
    Create,
    Adopt,
    Write,
    Flush,
    Verify,
    Arm,
    Hold,
    Replace,
    #[cfg(unix)]
    Displaced,
    Published,
    Finish,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConflictReason {
    Changed,
    Replaced,
    Missing,
    Appeared,
    DirectoryChanged,
    Busy,
    HardLinked,
    /// The volume cannot replace a file on condition that it is still the pinned one.
    ConditionUnavailable,
}

/// The other version is still at the path and `write` holds ours.
#[derive(Debug)]
pub struct Conflict {
    pub reason: ConflictReason,
    pub write: Box<Write>,
}

/// Why a write could not be planned. Nothing was touched.
#[derive(Debug)]
pub enum SaveError {
    File(FileError),
    Workbook(Box<WorkbookSaveError>),
    WrongTarget,
    /// This output cannot serve this purpose, such as taking over a file in another format.
    WrongPurpose,
    AlreadyOpen(DocumentId),
    ExtensionConflict {
        expected: &'static str,
    },
    Conflict(ConflictReason),
    Cancelled,
    RandomUnavailable,
}

impl From<FileError> for SaveError {
    fn from(error: FileError) -> Self {
        match error {
            FileError::Cancelled => Self::Cancelled,
            other => Self::File(other),
        }
    }
}

impl From<ModelError> for SaveError {
    fn from(error: ModelError) -> Self {
        FileError::Model(error).into()
    }
}

#[derive(Debug)]
pub enum CommitError {
    Superseded {
        committed: Version,
    },
    Cancelled,
    Conflict(Conflict),
    /// This write may have landed. Settle the operation before touching the target again.
    CommitUnknown {
        operation: OperationId,
        kept: Option<PathBuf>,
    },
    /// This write did not start because an earlier one at the same path is still unknown.
    Unsettled {
        operation: OperationId,
        kept: Option<PathBuf>,
    },
    Io {
        step: Step,
        kind: io::ErrorKind,
    },
    /// The call may not run on this thread. Nothing was touched.
    Refused(ModelError),
    InternalError,
}

impl From<ModelError> for CommitError {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::Cancelled => Self::Cancelled,
            other => Self::Refused(other),
        }
    }
}

/// Finished bytes of one snapshot, bound to one pinned target.
pub struct Write {
    operation: OperationId,
    purpose: Purpose,
    version: Version,
    /// `None` when the document lives in another process.
    snapshot: Option<Snapshot>,
    bytes: Vec<u8>,
    after: Fingerprint,
    extension: Option<&'static str>,
    target: Target,
    memory: Option<Reservation>,
}

impl fmt::Debug for Write {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Write")
            .field("operation", &self.operation)
            .field("purpose", &self.purpose)
            .field("version", &self.version)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

fn check_extension(target: &Target, expected: Option<&'static str>) -> Result<(), SaveError> {
    if let Some(expected) = expected
        && let Some(found) = target.path().extension()
        && !found.eq_ignore_ascii_case(expected)
    {
        return Err(SaveError::ExtensionConflict { expected });
    }
    Ok(())
}

impl Write {
    fn new(
        purpose: Purpose,
        snapshot: &Snapshot,
        (bytes, after): (Vec<u8>, Fingerprint),
        extension: Option<&'static str>,
        target: Target,
        memory: Option<Reservation>,
    ) -> Result<Self, SaveError> {
        if purpose != Purpose::Save {
            check_extension(&target, extension)?;
        }
        Ok(Self {
            operation: OperationId::new()?,
            purpose,
            version: snapshot.version(),
            snapshot: Some(snapshot.clone()),
            after,
            bytes,
            extension,
            target,
            memory,
        })
    }

    fn measured(
        purpose: Purpose,
        snapshot: &Snapshot,
        bytes: Vec<u8>,
        target: Target,
    ) -> Result<Self, SaveError> {
        let after = Fingerprint::of(&bytes);
        Self::new(purpose, snapshot, (bytes, after), None, target, None)
    }

    /// Write bytes the caller has already converted, for example a confirmed conversion.
    pub fn copy(snapshot: &Snapshot, bytes: Vec<u8>, target: Target) -> Result<Self, SaveError> {
        Self::measured(Purpose::Copy, snapshot, bytes, target)
    }

    pub fn export(snapshot: &Snapshot, bytes: Vec<u8>, target: Target) -> Result<Self, SaveError> {
        Self::measured(Purpose::Export, snapshot, bytes, target)
    }

    pub fn recovery_point(
        snapshot: &Snapshot,
        bytes: Vec<u8>,
        target: Target,
    ) -> Result<Self, SaveError> {
        Self::measured(Purpose::RecoveryPoint, snapshot, bytes, target)
    }

    /// Write what another process encoded and checked. This process does not parse it.
    pub fn from_worker(
        purpose: Purpose,
        version: Version,
        (bytes, extension): (Vec<u8>, &'static str),
        target: Target,
    ) -> Result<Self, SaveError> {
        let extension = Some(extension);
        if purpose != Purpose::Save {
            check_extension(&target, extension)?;
        }
        Ok(Self {
            operation: OperationId::new()?,
            purpose,
            version,
            snapshot: None,
            after: Fingerprint::of(&bytes),
            bytes,
            extension,
            target,
            memory: None,
        })
    }

    /// Send the same bytes elsewhere after a conflict, without taking the new path over.
    pub fn into_copy(self, target: Target) -> Result<Self, SaveError> {
        let purpose = if self.purpose.owns_target() {
            Purpose::Copy
        } else {
            self.purpose
        };
        check_extension(&target, self.extension)?;
        Ok(Self {
            operation: OperationId::new()?,
            purpose,
            target,
            ..self
        })
    }

    pub fn operation(&self) -> OperationId {
        self.operation
    }

    pub fn purpose(&self) -> Purpose {
        self.purpose
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.after
    }

    pub fn path(&self) -> PathBuf {
        self.target.path()
    }

    /// The content this write may replace, or `None` when the path must still be free.
    pub fn replaces(&self) -> Option<Fingerprint> {
        self.target.pinned.as_ref().map(|pinned| pinned.fingerprint)
    }

    /// Bytes charged to the engine until this write is committed or dropped.
    pub fn held_bytes(&self) -> u64 {
        self.memory.as_ref().map_or(0, Reservation::bytes)
    }
}

/// Proof that one write is in place at its target.
#[derive(Clone)]
pub struct Receipt {
    operation: OperationId,
    purpose: Purpose,
    version: Version,
    bound: Bound,
    names_synced: bool,
    leftover: Option<PathBuf>,
}

impl fmt::Debug for Receipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Receipt")
            .field("operation", &self.operation)
            .field("purpose", &self.purpose)
            .field("version", &self.version)
            .field("names_synced", &self.names_synced)
            .finish_non_exhaustive()
    }
}

impl Receipt {
    pub fn operation(&self) -> OperationId {
        self.operation
    }

    pub fn purpose(&self) -> Purpose {
        self.purpose
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn target(&self) -> &Bound {
        &self.bound
    }

    /// False when the volume has no way to flush directory entries.
    pub fn names_synced(&self) -> bool {
        self.names_synced
    }

    /// The previous version, when it was displaced but could not be removed.
    pub fn leftover(&self) -> Option<&std::path::Path> {
        self.leftover.as_deref()
    }
}

#[cfg(test)]
mod tests;
