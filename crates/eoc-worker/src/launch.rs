#[cfg(windows)]
use std::io::PipeWriter;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process;

use crate::Error;
#[cfg(windows)]
pub(super) use crate::spawn::{Child, Launch};
#[cfg(unix)]
use crate::unix::Channel;
#[cfg(windows)]
use crate::windows::{Channel, pair};
#[cfg(unix)]
pub(super) use unix::{Child, Launch};

pub(super) fn random_id() -> Result<u128, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(Error::Random)?;
    match u128::from_le_bytes(bytes) {
        0 => Err(Error::InternalError),
        id => Ok(id),
    }
}

/// The worker confines itself on Unix, before it starts a thread or reads a document.
#[cfg(unix)]
mod unix {
    use std::io::{self, PipeWriter};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    pub(crate) use std::process::Child;
    use std::process::{Command, Stdio};

    pub(crate) struct Launch {
        command: Command,
        /// Replaces the host's own error output.
        pub(crate) errors: Option<PipeWriter>,
    }

    impl Launch {
        pub(super) fn new(program: &Path, input: UnixStream, output: UnixStream) -> Self {
            let mut command = Command::new(program);
            command
                .env_clear()
                .current_dir("/")
                .stdin(Stdio::from(OwnedFd::from(input)))
                .stdout(Stdio::from(OwnedFd::from(output)));
            Self {
                command,
                errors: None,
            }
        }

        pub(crate) fn spawn(&mut self) -> io::Result<Child> {
            if let Some(errors) = self.errors.take() {
                self.command.stderr(errors);
            }
            self.command.spawn()
        }
    }
}

#[cfg(unix)]
fn pair(_: [u8; 16]) -> std::io::Result<(Channel, UnixStream)> {
    let (host, worker) = crate::unix::pair()?;
    Ok((Channel::new(host)?, worker))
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
    input: PipeWriter,
    #[cfg(unix)]
    input: UnixStream,
    /// Carries lent files, apart from the replacement links another thread waits for.
    #[cfg(unix)]
    pub(super) files: UnixStream,
    /// The child's end of `files`, kept for the same reason as `Reopened::passed`.
    #[cfg(unix)]
    passed: Option<UnixStream>,
}

pub(super) fn prepare(program: &Path) -> Result<(Launch, Channel, Key), Error> {
    let program = program.canonicalize()?;
    let value = random_id()?;
    let (channel, output) = pair(random_id()?.to_le_bytes())?;
    #[cfg(unix)]
    let (socket, input) = crate::unix::pair()?;
    #[cfg(unix)]
    let launch = Launch::new(&program, input, output);
    #[cfg(windows)]
    let launch = {
        let mut package = [0; 28];
        getrandom::fill(&mut package).map_err(Error::Random)?;
        let (words, _) = package.as_chunks();
        let package = std::array::from_fn(|i| u32::from_le_bytes(words[i]));
        Launch::new(&program, package, output)
    };
    let key = Key {
        value,
        #[cfg(unix)]
        socket,
    };
    Ok((launch, channel, key))
}

pub(super) fn identify(child: &mut Child, key: Key) -> Result<Lifeline, Error> {
    #[cfg(windows)]
    let mut input = child.take_input().ok_or(Error::InternalError)?;
    #[cfg(unix)]
    let mut input = {
        let _ = child;
        key.socket
    };
    input.write_all(&process::id().to_le_bytes())?;
    input.write_all(&key.value.to_le_bytes())?;
    #[cfg(unix)]
    let (files, passed) = crate::unix::pair()?;
    #[cfg(unix)]
    crate::unix::grant(&input, key.value.to_le_bytes(), &passed)?;
    Ok(Lifeline {
        input,
        #[cfg(unix)]
        files,
        #[cfg(unix)]
        passed: Some(passed),
    })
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
    /// The child answered its first greeting, so it holds everything passed to it before.
    #[cfg(unix)]
    pub(super) fn settled(&mut self) {
        self.passed = None;
    }

    /// Hands the running child one end of a new link and returns the other end with its key.
    pub(super) fn reopen(&mut self, child: &Child) -> Result<Reopened, Error> {
        let key = random_id()?;
        #[cfg(windows)]
        {
            let (server, client) = crate::windows::endpoints(random_id()?.to_le_bytes())?;
            let handle = crate::windows::grant(&child.process, &client)?;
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
