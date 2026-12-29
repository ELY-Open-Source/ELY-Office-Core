#![deny(unsafe_code)]

mod client;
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
pub use eoc::Handshake;
pub use resident::{DocumentApp, IdlePool, IdleStart, Reclaim};
pub use server::run;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    OnDemand,
    Idle,
    Replenish,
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
        features: Handshake::SESSIONS | Handshake::BLANK_DOCUMENTS | Handshake::TAKEOVER,
        max_message_bytes: wire::CONTROL_BYTES as u32,
        max_in_flight: 1,
        max_in_flight_bytes: wire::CONTROL_BYTES as u64,
        shared_memory: false,
        pixel_formats: 0,
    }
}
