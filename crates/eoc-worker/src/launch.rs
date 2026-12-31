use std::io::Write;
use std::path::Path;
use std::process::{self, Child, Command, Stdio};

use crate::Error;
#[cfg(unix)]
use crate::unix::Channel;
#[cfg(windows)]
use crate::windows::{Channel, pair};

pub(super) fn random_id() -> Result<u128, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(Error::Random)?;
    match u128::from_le_bytes(bytes) {
        0 => Err(Error::InternalError),
        id => Ok(id),
    }
}

#[cfg(unix)]
use std::os::{fd::OwnedFd, unix::net::UnixStream};

#[cfg(unix)]
fn pair(_: [u8; 16]) -> std::io::Result<(Channel, Stdio)> {
    let (host, worker) = crate::unix::pair()?;
    Ok((Channel::new(host)?, Stdio::from(OwnedFd::from(worker))))
}

/// The key of the first link and, on Unix, the host's end of the private bootstrap stream.
pub(super) struct Key {
    pub value: u128,
    #[cfg(unix)]
    socket: UnixStream,
}

/// The private stream to the child that stays open to replace a lost link.
pub(super) struct Lifeline {
    #[cfg(windows)]
    input: process::ChildStdin,
    #[cfg(unix)]
    input: UnixStream,
}

pub(super) fn prepare(program: &Path) -> Result<(Command, Channel, Key), Error> {
    let program = program.canonicalize()?;
    let value = random_id()?;
    let (channel, stdout) = pair(random_id()?.to_le_bytes())?;
    let mut command = Command::new(program);
    command.env_clear().stdin(Stdio::piped()).stdout(stdout);
    #[cfg(unix)]
    let socket = {
        let (socket, stdin) = crate::unix::pair()?;
        command.stdin(OwnedFd::from(stdin));
        socket
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::DETACHED_PROCESS;
        command.creation_flags(DETACHED_PROCESS);
    }
    Ok((
        command,
        channel,
        Key {
            value,
            #[cfg(unix)]
            socket,
        },
    ))
}

pub(super) fn identify(child: &mut Child, key: Key) -> Result<Lifeline, Error> {
    #[cfg(windows)]
    let mut input = child.stdin.take().ok_or(Error::InternalError)?;
    #[cfg(unix)]
    let mut input = {
        let _ = child;
        key.socket
    };
    input.write_all(&process::id().to_le_bytes())?;
    input.write_all(&key.value.to_le_bytes())?;
    Ok(Lifeline { input })
}

/// The host's end of a new link.
pub(super) struct Reopened {
    pub channel: Channel,
    pub key: u128,
    /// macOS can destroy a socket in transit once the sender closes it, so it stays open until the child answers.
    #[cfg(unix)]
    pub passed: UnixStream,
}

impl Lifeline {
    /// Hands the running child one end of a new link and returns the other end with its key.
    pub(super) fn reopen(&mut self, child: &Child) -> Result<Reopened, Error> {
        let key = random_id()?;
        #[cfg(windows)]
        {
            let (server, client) = crate::windows::endpoints(random_id()?.to_le_bytes())?;
            let handle = crate::windows::grant(child, &client)?;
            let mut message = [0; 24];
            message[..16].copy_from_slice(&key.to_le_bytes());
            message[16..].copy_from_slice(&handle.to_le_bytes());
            self.input.write_all(&message)?;
            Ok(Reopened {
                channel: Channel::new(server)?,
                key,
            })
        }
        #[cfg(unix)]
        {
            let _ = child;
            let (host, passed) = crate::unix::pair()?;
            crate::unix::grant(&self.input, key.to_le_bytes(), &passed)?;
            Ok(Reopened {
                channel: Channel::new(host)?,
                key,
                passed,
            })
        }
    }
}
