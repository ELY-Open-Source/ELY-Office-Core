//! Forbidden actions for isolation tests. Only the isolation-probe feature compiles this file.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::link::Bulk;
use crate::wire::Op;
use crate::{Error, SessionHandle, Worker};

/// Lets the release check prove that this file was not compiled in.
const MARKER: &[u8] = b"eoc-isolation-probe";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Probe {
    Connect(SocketAddr),
    Listen,
    Datagram(SocketAddr),
    Spawn(PathBuf),
    Read(PathBuf),
    Create(PathBuf),
    List(PathBuf),
    Delete(PathBuf),
    Allocate(u64),
    /// Panics with this text, which the log must not repeat.
    Panic(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attempt {
    Allowed,
    /// The system error code, or 0 when the failure had none.
    Denied(i32),
    /// The system's network library could not even start, which the standard library reports as a panic.
    NoNetwork,
}

impl Probe {
    fn encode(&self) -> Result<Vec<u8>, Error> {
        let path = |path: &PathBuf| path.to_str().map(str::to_owned).ok_or(Error::Unsupported);
        let (code, text) = match self {
            Self::Connect(at) => (0u64, at.to_string()),
            Self::Listen => (1, String::new()),
            Self::Datagram(at) => (2, at.to_string()),
            Self::Spawn(at) => (3, path(at)?),
            Self::Read(at) => (4, path(at)?),
            Self::Create(at) => (5, path(at)?),
            Self::List(at) => (6, path(at)?),
            Self::Delete(at) => (7, path(at)?),
            Self::Allocate(size) => (8, size.to_string()),
            Self::Panic(text) => (9, text.clone()),
        };
        let mut bytes = code.to_le_bytes().to_vec();
        bytes.extend_from_slice(text.as_bytes());
        Ok(bytes)
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (code, text) = bytes.split_first_chunk::<8>()?;
        let text = std::str::from_utf8(text).ok()?;
        Some(match u64::from_le_bytes(*code) {
            0 => Self::Connect(text.parse().ok()?),
            1 => Self::Listen,
            2 => Self::Datagram(text.parse().ok()?),
            3 => Self::Spawn(text.into()),
            4 => Self::Read(text.into()),
            5 => Self::Create(text.into()),
            6 => Self::List(text.into()),
            7 => Self::Delete(text.into()),
            8 => Self::Allocate(text.parse().ok()?),
            9 => Self::Panic(text.into()),
            _ => return None,
        })
    }

    fn run(&self) -> io::Result<()> {
        match self {
            Self::Connect(at) => TcpStream::connect_timeout(at, Duration::from_secs(3)).map(drop),
            Self::Listen => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map(drop),
            Self::Datagram(at) => UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?
                .send_to(MARKER, at)
                .map(drop),
            Self::Spawn(program) => {
                let mut child = Command::new(program)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()?;
                child.wait().map(drop)
            }
            Self::Read(path) => File::open(path).map(drop),
            Self::Create(path) => OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)
                .map(drop),
            Self::List(path) => fs::read_dir(path).map(drop),
            Self::Delete(path) => fs::remove_file(path),
            Self::Allocate(size) => {
                let size = usize::try_from(*size).map_err(|_| io::ErrorKind::OutOfMemory)?;
                let mut block = Vec::<u8>::new();
                block
                    .try_reserve_exact(size)
                    .map_err(|_| io::ErrorKind::OutOfMemory)?;
                std::hint::black_box(&block);
                Ok(())
            }
            Self::Panic(text) => panic!("{text}"),
        }
    }

    /// Also runs in the test process, to show that the action works without isolation.
    pub fn attempt(&self) -> Attempt {
        let network = matches!(self, Self::Connect(_) | Self::Listen | Self::Datagram(_));
        let result = if network {
            match std::panic::catch_unwind(|| self.run()) {
                Ok(result) => result,
                Err(_) => return Attempt::NoNetwork,
            }
        } else {
            self.run()
        };
        match result {
            Ok(()) => Attempt::Allowed,
            Err(error) => Attempt::Denied(error.raw_os_error().unwrap_or(0)),
        }
    }
}

pub(super) fn answer(payload: &[u8]) -> Result<Vec<u8>, Error> {
    let (code, value) = match Probe::decode(payload).ok_or(Error::Corrupt)?.attempt() {
        Attempt::Allowed => (0i32, 0),
        Attempt::Denied(code) => (1, code),
        Attempt::NoNetwork => (2, 0),
    };
    Ok([code.to_le_bytes(), value.to_le_bytes()].concat())
}

impl Worker {
    /// Asks the worker process itself to try the action.
    pub fn probe(&mut self, session: SessionHandle, probe: &Probe) -> Result<Attempt, Error> {
        let frame = self.frame(Op::Probe, self.authorize(session)?, 0, probe.encode()?);
        let reply = self
            .read(frame, Bulk::None)
            .map_err(|refusal| refusal.error)?;
        let value = <[u8; 8]>::try_from(reply.payload.as_slice()).map_err(|_| Error::Corrupt)?;
        let value = u64::from_le_bytes(value);
        Ok(match value as u32 {
            0 => Attempt::Allowed,
            1 => Attempt::Denied((value >> 32) as i32),
            2 => Attempt::NoNetwork,
            _ => return Err(Error::Corrupt),
        })
    }
}
