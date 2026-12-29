use std::fs::File;
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::process::Stdio;

pub(super) fn pair(_: [u8; 16]) -> io::Result<(UnixStream, Stdio)> {
    let (host, worker) = UnixStream::pair()?;
    Ok((host, Stdio::from(OwnedFd::from(worker))))
}

pub(super) fn inherited(parent_pid: u32) -> io::Result<UnixStream> {
    // SAFETY: getppid is thread-safe, has no pointer arguments and returns an initialized pid.
    let parent = unsafe { libc::getppid() };
    if parent <= 0 || parent as u32 != parent_pid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    if !file.metadata()?.file_type().is_socket() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let stream = UnixStream::from(OwnedFd::from(file));
    if !stream.local_addr()?.is_unnamed() || !stream.peer_addr()?.is_unnamed() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}
