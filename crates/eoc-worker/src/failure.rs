use eoc::model::FormatLoss;

use crate::{Error, Exceeded};

/// The stable names a host localizes. Every refusal carries exactly one of them.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ErrorCode {
    Unsupported,
    Corrupt,
    PasswordRequired,
    InvalidPassword,
    ProtectionUnavailable,
    ReadOnly,
    StaleRevision,
    Conflict,
    CommitUnknown,
    InvalidHandle,
    VersionMismatch,
    CalculationFailed,
    LossySave,
    ResourceLimit,
    Cancelled,
    DeviceLost,
    IoError,
    InternalError,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitState {
    NotCommitted,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Action {
    Retry,
    Refresh,
    EnterPassword,
    SaveCopy,
    ReviewLosses,
    FreeResources,
    Reconnect,
    Recover,
    Reopen,
    Update,
}

/// A place in the document at the revision the request named.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Place {
    /// Position in the document's object order. Anything in a table cell counts as its outer table.
    Object(u64),
    /// Position in the slide order.
    Slide(u64),
    Cell {
        row: u32,
        column: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Subject {
    pub document: Option<u64>,
    pub revision: Option<u64>,
    pub place: Option<Place>,
    /// The operation of a transaction that failed.
    pub step: Option<u64>,
    /// What the format of the document cannot hold, when the refusal is `Unsupported` for that.
    pub loss: Option<FormatLoss>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Failure {
    pub code: ErrorCode,
    pub subject: Subject,
    pub retryable: bool,
    pub commit: CommitState,
    /// The limit that stopped the task, when the refusal is `ResourceLimit` and one was named.
    pub quota: Option<Exceeded>,
    pub actions: &'static [Action],
}

impl ErrorCode {
    pub const ALL: [Self; 18] = [
        Self::Unsupported,
        Self::Corrupt,
        Self::PasswordRequired,
        Self::InvalidPassword,
        Self::ProtectionUnavailable,
        Self::ReadOnly,
        Self::StaleRevision,
        Self::Conflict,
        Self::CommitUnknown,
        Self::InvalidHandle,
        Self::VersionMismatch,
        Self::CalculationFailed,
        Self::LossySave,
        Self::ResourceLimit,
        Self::Cancelled,
        Self::DeviceLost,
        Self::IoError,
        Self::InternalError,
    ];

    /// Whether the same request can succeed without the user changing anything in it.
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::ResourceLimit | Self::Cancelled | Self::DeviceLost | Self::IoError
        )
    }

    pub fn actions(self) -> &'static [Action] {
        use Action::*;
        match self {
            Self::Unsupported => &[SaveCopy],
            Self::Corrupt | Self::InvalidHandle => &[Reopen],
            Self::PasswordRequired | Self::InvalidPassword => &[EnterPassword],
            Self::ProtectionUnavailable | Self::ReadOnly => &[SaveCopy],
            Self::StaleRevision | Self::Conflict => &[Refresh],
            Self::CommitUnknown => &[Reconnect, Recover],
            Self::VersionMismatch => &[Update],
            Self::CalculationFailed => &[Refresh],
            Self::LossySave => &[ReviewLosses, SaveCopy],
            Self::ResourceLimit => &[FreeResources, Retry],
            Self::Cancelled => &[Retry],
            Self::DeviceLost => &[Reconnect, Retry],
            Self::IoError => &[Retry, Reconnect],
            Self::InternalError => &[Recover],
        }
    }
}

impl Error {
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Io(_) | Self::Timeout => ErrorCode::IoError,
            Self::Random(_) | Self::InternalError | Self::Exit(_) => ErrorCode::InternalError,
            Self::Corrupt => ErrorCode::Corrupt,
            Self::VersionMismatch { .. } => ErrorCode::VersionMismatch,
            Self::Unauthorized | Self::InvalidHandle => ErrorCode::InvalidHandle,
            Self::Unsupported | Self::NotIsolated => ErrorCode::Unsupported,
            Self::StaleRevision => ErrorCode::StaleRevision,
            Self::CommitUnknown => ErrorCode::CommitUnknown,
            Self::Conflict | Self::InterfaceThread => ErrorCode::Conflict,
            Self::ResourceLimit => ErrorCode::ResourceLimit,
            Self::PasswordRequired => ErrorCode::PasswordRequired,
            Self::InvalidPassword => ErrorCode::InvalidPassword,
            Self::ProtectionUnavailable => ErrorCode::ProtectionUnavailable,
            Self::ReadOnly => ErrorCode::ReadOnly,
            Self::CalculationFailed => ErrorCode::CalculationFailed,
            Self::LossySave => ErrorCode::LossySave,
            Self::Cancelled => ErrorCode::Cancelled,
            Self::DeviceLost => ErrorCode::DeviceLost,
        }
    }

    pub fn at(&self, subject: Subject) -> Failure {
        let code = self.code();
        // The stable code says nothing about the system, and nobody can ask for it later.
        if let Self::Io(error) = self {
            let (kind, os) = (error.kind(), error.raw_os_error());
            eprintln!("stage=io_refusal kind={kind:?} os={os:?}");
        }
        Failure {
            code,
            subject,
            retryable: code.retryable(),
            commit: if code == ErrorCode::CommitUnknown {
                CommitState::Unknown
            } else {
                CommitState::NotCommitted
            },
            quota: None,
            actions: code.actions(),
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        error.at(Subject::default())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io;

    use super::*;
    use crate::wire::Status;

    fn errors() -> Vec<Error> {
        vec![
            Error::Unsupported,
            Error::Corrupt,
            Error::PasswordRequired,
            Error::InvalidPassword,
            Error::ProtectionUnavailable,
            Error::ReadOnly,
            Error::StaleRevision,
            Error::Conflict,
            Error::CommitUnknown,
            Error::InvalidHandle,
            Error::VersionMismatch {
                expected: crate::local_handshake(),
                actual: crate::local_handshake(),
            },
            Error::CalculationFailed,
            Error::LossySave,
            Error::ResourceLimit,
            Error::Cancelled,
            Error::DeviceLost,
            Error::Io(io::ErrorKind::BrokenPipe.into()),
            Error::InternalError,
        ]
    }

    #[test]
    fn eighteen_codes_survive_the_wire_and_name_an_action() {
        let codes: Vec<_> = errors().iter().map(Error::code).collect();
        assert_eq!(codes, ErrorCode::ALL);
        assert_eq!(codes.iter().collect::<HashSet<_>>().len(), 18);
        for error in errors() {
            let code = error.code();
            let status = Status::of(&error);
            // A greeting reports a version conflict with both handshakes, so its bare status is damage.
            if code != ErrorCode::VersionMismatch {
                assert_eq!(status.check().unwrap_err().code(), code);
            }
            let failure = error.at(Subject::default());
            assert!(!failure.actions.is_empty());
            assert_eq!(
                failure.commit == CommitState::Unknown,
                code == ErrorCode::CommitUnknown
            );
        }
    }

    #[test]
    fn an_unknown_outcome_is_never_offered_as_a_plain_retry() {
        assert!(!ErrorCode::CommitUnknown.retryable());
        assert!(!ErrorCode::CommitUnknown.actions().contains(&Action::Retry));
        assert!(!ErrorCode::StaleRevision.retryable());
        assert!(ErrorCode::ResourceLimit.retryable());
    }
}
