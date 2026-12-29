use std::io::{Read, Write};
use std::path::Path;
use std::process::{self, Child, Command, Stdio};

use crate::Error;
#[cfg(windows)]
use crate::windows::pair;

pub(super) fn random_id() -> Result<u128, Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(Error::Random)?;
    match u128::from_le_bytes(bytes) {
        0 => Err(Error::InternalError),
        id => Ok(id),
    }
}

#[cfg(unix)]
fn pair(_: [u8; 16]) -> std::io::Result<(std::os::unix::net::UnixStream, Stdio)> {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    let (host, worker) = UnixStream::pair()?;
    Ok((host, Stdio::from(OwnedFd::from(worker))))
}

pub(super) fn prepare(
    program: &Path,
) -> Result<(Command, impl Read + Write + Send + 'static, u128), Error> {
    let program = program.canonicalize()?;
    let key = random_id()?;
    let (channel, stdout) = pair(random_id()?.to_le_bytes())?;
    let mut command = Command::new(program);
    command.env_clear().stdin(Stdio::piped()).stdout(stdout);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::DETACHED_PROCESS;
        command.creation_flags(DETACHED_PROCESS);
    }
    Ok((command, channel, key))
}

pub(super) fn identify(child: &mut Child, key: u128) -> Result<(), Error> {
    let mut input = child.stdin.take().ok_or(Error::InternalError)?;
    input.write_all(&process::id().to_le_bytes())?;
    input.write_all(&key.to_le_bytes())?;
    Ok(())
}
