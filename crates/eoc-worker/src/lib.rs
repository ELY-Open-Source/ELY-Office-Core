#![deny(unsafe_code)]

mod client;
mod server;
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix;
mod wire;
#[cfg(unix)]
use unix as platform;
#[cfg(windows)]
#[allow(unsafe_code)]
mod windows;
#[cfg(windows)]
use windows as platform;

use std::io;

pub use client::{DocumentHandle, SessionHandle, Timings, Worker};
pub use eoc::Handshake;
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

fn random_id() -> Result<u128, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(Error::Random)?;
    match u128::from_le_bytes(bytes) {
        0 => Err(Error::InternalError),
        id => Ok(id),
    }
}
