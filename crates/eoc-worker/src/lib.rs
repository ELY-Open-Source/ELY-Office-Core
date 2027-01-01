#![deny(unsafe_code)]

mod block;
mod client;
mod codec;
mod desk;
mod edits;
mod events;
mod failure;
mod files;
mod frames;
#[cfg(test)]
mod generated;
mod host;
mod hub;
mod instance;
mod launch;
mod ledger;
mod link;
mod outbox;
mod persist;
mod playback;
#[allow(unsafe_code)]
mod priority;
#[cfg(feature = "isolation-probe")]
mod probe;
mod process;
mod resident;
mod resources;
mod sandbox;
mod server;
#[cfg(windows)]
#[allow(unsafe_code)]
mod spawn;
mod surface;
mod tasks;
mod typed;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
mod wire;

use std::io;

use eoc::model::memory::{self, MemoryError};
use eoc::model::quota;

pub use client::{DocumentHandle, Outcome, SessionHandle, Timings, Worker, WriteTicket};
pub use eoc::model::quota::{Exceeded, Limits, Quota, Report, Usage};
pub use eoc::{DocumentApp, Handshake};
pub use events::{
    Delivery, DocumentSummary, Event, EventKind, MediaPhase, MediaState, Phase, PlaybackEvent,
    PlaybackState, SessionSnapshot, ShowStatus, Warning,
};
pub use failure::{Action, CommitState, ErrorCode, Failure, Place, Subject};
pub use files::{Quotas, Staged};
pub use frames::{Area, DOCUMENT_VIEWS, FrameInfo, MAX_FRAME_PIXEL_BYTES, VIEW_FRAMES};
pub use host::{Host, Picture};
pub use instance::{
    Affected, Clocks, Completion, Custody, FileOpened, Instance, KeepError, KeptEvent, LostBranch,
    QUEUE_LIMIT, Recovered, Restored, Saved, SessionKey, Settlement, Ticket,
};
pub use link::Transfer;
pub use persist::{FileStatus, Resumed};
pub use playback::PlayCommand;
#[cfg(feature = "isolation-probe")]
pub use probe::{Attempt, Probe};
pub use resident::{IdlePool, IdleStart, Reclaim};
pub use resources::{MAX_RESOURCE_BYTES, ResourceRef};
pub use server::run;
pub use surface::{FrameUpdate, Surface, ViewRequest};

pub(crate) use edits::model_error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    OnDemand,
    Idle,
    Replenish,
    Batch,
}

pub const MAX_ATOM_BYTES: usize = 256;
pub const MAX_ATOMS: usize = 256;
pub const BATCH_ATOMS: usize = 16;
pub const BATCH_REVISIONS: u64 = 64;

/// Requests the worker accepts without having answered them.
pub const MAX_IN_FLIGHT: u32 = 32;
const REQUEST_WINDOW: u64 = 4 * wire::MAX_FRAME_BYTES as u64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    InsertAtom(String),
    Undo,
    Redo,
    Inspect,
}

/// The calculation and linked-book versions a write was derived from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Inputs {
    pub calculation: u64,
    pub external: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentState {
    pub revision: u64,
    pub count: usize,
    pub last: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checkpoint {
    pub revision: u64,
    pub cursor: usize,
    pub atoms: Vec<String>,
}

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Random(getrandom::Error),
    Timeout,
    /// Waiting for a process is not allowed on the host's interface thread.
    InterfaceThread,
    Corrupt,
    VersionMismatch {
        expected: Handshake,
        actual: Handshake,
    },
    Unauthorized,
    Unsupported,
    InvalidHandle,
    StaleRevision,
    CommitUnknown,
    Conflict,
    ResourceLimit,
    InternalError,
    PasswordRequired,
    InvalidPassword,
    ProtectionUnavailable,
    ReadOnly,
    CalculationFailed,
    LossySave,
    Cancelled,
    DeviceLost,
    /// The system could not enforce the worker's isolation, so no document was read.
    NotIsolated,
    Exit(Option<i32>),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Notes the ledger's limit on the running task, whose refusal then names it.
impl From<MemoryError> for Error {
    fn from(error: MemoryError) -> Self {
        if let MemoryError::Limit(error) = error {
            quota::refuse(Exceeded {
                quota: match error.quota {
                    memory::Quota::TemporaryDisk => Quota::ScratchBytes,
                    _ => Quota::MemoryBytes,
                },
                limit: error.limit,
                requested: error.after,
            });
        }
        Self::ResourceLimit
    }
}

/// Raised when a frame changes its meaning. Client and worker must also come from one build.
pub const PROTOCOL_VERSION: u16 = 2;

pub fn local_handshake() -> Handshake {
    Handshake {
        protocol: PROTOCOL_VERSION,
        build: u64::from_le_bytes(*include_bytes!(concat!(env!("OUT_DIR"), "/build-id"))),
        features: Handshake::SESSIONS
            | Handshake::BLANK_DOCUMENTS
            | Handshake::TAKEOVER
            | Handshake::DOCUMENT_EDITS
            | Handshake::BATCH
            | Handshake::RECONNECT
            | Handshake::RESOURCES
            | Handshake::FRAMES
            | Handshake::EVENTS
            | Handshake::PLAYBACK
            | Handshake::GRANTED_FILES
            | Handshake::KEPT_DOCUMENTS,
        max_message_bytes: wire::MAX_FRAME_BYTES as u32,
        max_in_flight: MAX_IN_FLIGHT,
        max_in_flight_bytes: REQUEST_WINDOW + outbox::LINK_STREAMS as u64 * outbox::STREAM_WINDOW,
        shared_memory: false,
        pixel_formats: Handshake::RGBA8,
    }
}
