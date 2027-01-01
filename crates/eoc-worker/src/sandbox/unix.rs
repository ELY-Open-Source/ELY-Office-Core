use std::cmp::Ordering;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;

use super::Access;
use crate::launch::{Child, Lifeline};
use crate::unix;

pub(super) fn limit(resource: Resource, bytes: u64) -> io::Result<()> {
    let value = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    // SAFETY: The initialised structure is only read during the call.
    if unsafe { libc::setrlimit(resource, &value) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(super) type Resource = libc::__rlimit_resource_t;
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(super) type Resource = libc::c_int;

/// Lends one open file under a number that grows with every request.
///
/// The open mode travels with the descriptor, so a source must already be read only.
pub(crate) fn grant(
    _: &Child,
    lifeline: &Lifeline,
    file: &File,
    access: Access,
    number: u64,
) -> io::Result<u64> {
    // SAFETY: The descriptor is open and the command has no pointer argument.
    let mode = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETFL) };
    if mode < 0 {
        return Err(io::Error::last_os_error());
    }
    if (mode & libc::O_ACCMODE == libc::O_RDONLY) != (access == Access::Read) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    unix::grant(&lifeline.files, u128::from(number).to_le_bytes(), file)?;
    Ok(number)
}

/// Nothing to do: the worker closes files with older numbers when it takes the next one.
pub(crate) fn reclaim(_: &Child, _: u64) -> io::Result<()> {
    Ok(())
}

/// The worker's end of the stream that brings lent files.
pub(crate) struct Inbox(UnixStream);

impl Inbox {
    pub(crate) fn new(socket: UnixStream) -> Self {
        Self(socket)
    }

    pub(crate) fn accept(&self, granted: u64) -> io::Result<File> {
        loop {
            let (descriptor, number) =
                unix::receive(&self.0)?.ok_or(io::ErrorKind::UnexpectedEof)?;
            match u128::from_le_bytes(number).cmp(&u128::from(granted)) {
                // The request for this file was lost with its link.
                Ordering::Less => {}
                Ordering::Equal => {
                    let file = File::from(descriptor);
                    if !file.metadata()?.is_file() {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    return Ok(file);
                }
                Ordering::Greater => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_a_lost_request_is_closed_and_the_named_one_is_returned() -> io::Result<()> {
        let path = std::env::temp_dir().join(format!("eoc-inbox-{}", std::process::id()));
        std::fs::write(&path, b"second")?;
        let (host, worker) = UnixStream::pair()?;
        let inbox = Inbox::new(worker);
        let send = |number: u128, file: &File| unix::grant(&host, number.to_le_bytes(), file);
        // Each file stays open until the worker has taken it.
        let (null, file) = (File::open("/dev/null")?, File::open(&path)?);
        send(1, &null)?;
        send(2, &file)?;
        assert_eq!(io::read_to_string(inbox.accept(2)?)?, "second");
        for number in [3, 5] {
            send(number, &null)?;
            let error = inbox.accept(number.min(4) as u64).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        }
        drop(host);
        let error = inbox.accept(6).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        std::fs::remove_file(path)
    }
}
