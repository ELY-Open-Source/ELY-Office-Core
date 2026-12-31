use std::io;

use super::ConflictReason;
use crate::FileIdentity;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(super) use unix::*;
#[cfg(windows)]
pub(super) use windows::*;

pub(super) struct Facts {
    pub id: FileIdentity,
    pub links: u64,
    pub cloud: bool,
    pub remote: bool,
}

pub(super) enum Swap {
    /// The target was left, or put back, exactly as the other program had it.
    Conflict(ConflictReason),
    /// The call failed and the caller must look at both names to learn what happened.
    Failed(io::Error),
}

impl From<io::Error> for Swap {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}
