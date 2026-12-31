#![deny(unsafe_code)]

mod block;
mod client;
mod codec;
mod edits;
mod events;
mod failure;
mod frames;
mod hub;
mod instance;
mod launch;
mod ledger;
mod link;
mod outbox;
mod playback;
#[allow(unsafe_code)]
mod priority;
mod process;
mod resident;
mod resources;
mod server;
mod surface;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
mod wire;

use std::io;

use eoc::model::memory::MemoryError;

pub use client::{DocumentHandle, Outcome, SessionHandle, Timings, Worker, WriteTicket};
pub use eoc::{DocumentApp, Handshake};
pub use events::{
    Delivery, DocumentSummary, Event, EventKind, MediaPhase, MediaState, Phase, PlaybackEvent,
    PlaybackState, SessionSnapshot, ShowStatus, Warning,
};
pub use failure::{Action, CommitState, ErrorCode, Failure, Place, Subject};
pub use frames::{Area, DOCUMENT_VIEWS, FrameInfo, MAX_FRAME_PIXEL_BYTES, VIEW_FRAMES};
pub use instance::{Affected, Completion, Instance, QUEUE_LIMIT, SessionKey, Ticket};
pub use link::Transfer;
pub use playback::PlayCommand;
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
    Exit(Option<i32>),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

// The ledger has logged the quota and the sizes. The wire carries the code alone.
impl From<MemoryError> for Error {
    fn from(_: MemoryError) -> Self {
        Self::ResourceLimit
    }
}

pub fn local_handshake() -> Handshake {
    Handshake {
        protocol: 2,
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
            | Handshake::PLAYBACK,
        max_message_bytes: wire::MAX_FRAME_BYTES as u32,
        max_in_flight: MAX_IN_FLIGHT,
        max_in_flight_bytes: REQUEST_WINDOW + outbox::LINK_STREAMS as u64 * outbox::STREAM_WINDOW,
        shared_memory: false,
        pixel_formats: Handshake::RGBA8,
    }
}
