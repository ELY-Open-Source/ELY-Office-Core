#![deny(unsafe_code)]

mod client;
mod edits;
mod instance;
mod launch;
#[allow(unsafe_code)]
mod priority;
mod resident;
mod server;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
mod wire;

use std::io;

pub use client::{DocumentHandle, SessionHandle, Timings, Worker};
pub use eoc::{DocumentApp, Handshake};
pub use instance::{Affected, Completion, Instance, QUEUE_LIMIT, SessionKey, Ticket};
pub use resident::{IdlePool, IdleStart, Reclaim};
pub use server::run;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    InsertAtom(String),
    Undo,
    Redo,
    Inspect,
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
    Exit(Option<i32>),
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

pub fn local_handshake() -> Handshake {
    Handshake {
        protocol: 1,
        build: u64::from_le_bytes(*include_bytes!(concat!(env!("OUT_DIR"), "/build-id"))),
        features: Handshake::SESSIONS
            | Handshake::BLANK_DOCUMENTS
            | Handshake::TAKEOVER
            | Handshake::DOCUMENT_EDITS
            | Handshake::BATCH,
        max_message_bytes: wire::MAX_FRAME_BYTES as u32,
        max_in_flight: 1,
        max_in_flight_bytes: wire::MAX_FRAME_BYTES as u64,
        shared_memory: false,
        pixel_formats: 0,
    }
}
