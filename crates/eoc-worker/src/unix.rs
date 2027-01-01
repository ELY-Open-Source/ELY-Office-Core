use std::fs::File;
use std::io::{self, Read, Write};
use std::mem;
use std::net::Shutdown;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;

const KEY_BYTES: usize = 16;
const FD_BYTES: libc::c_uint = mem::size_of::<RawFd>() as libc::c_uint;

pub(super) struct Channel(UnixStream);

impl Channel {
    pub(super) fn new(socket: UnixStream) -> io::Result<Self> {
        Ok(Self(socket))
    }

    pub(super) fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    pub(super) fn into_socket(self) -> UnixStream {
        self.0
    }

    pub(super) fn close(&self) -> io::Result<()> {
        match self.0.shutdown(Shutdown::Both) {
            Err(error) if error.kind() == io::ErrorKind::NotConnected => Ok(()),
            result => result,
        }
    }
}

impl Read for Channel {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.0.read(buffer)
    }
}

impl Write for Channel {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// A private pair. macOS would otherwise end a C host with SIGPIPE when it writes to a lost worker.
pub(super) fn pair() -> io::Result<(UnixStream, UnixStream)> {
    let pair = UnixStream::pair()?;
    #[cfg(target_os = "macos")]
    for socket in [&pair.0, &pair.1] {
        let on: libc::c_int = 1;
        // SAFETY: The option value is a live integer and its real size is passed.
        let set = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_NOSIGPIPE,
                (&raw const on).cast(),
                mem::size_of_val(&on) as libc::socklen_t,
            )
        };
        if set != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(pair)
}

fn private_socket(descriptor: OwnedFd, parent_pid: u32) -> io::Result<UnixStream> {
    // SAFETY: getppid is thread-safe, has no pointer arguments and returns an initialized pid.
    let parent = unsafe { libc::getppid() };
    if parent <= 0 || parent as u32 != parent_pid {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let stream = socket(descriptor)?;
    if !stream.local_addr()?.is_unnamed() || !stream.peer_addr()?.is_unnamed() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}

pub(super) fn socket(descriptor: OwnedFd) -> io::Result<UnixStream> {
    let file = File::from(descriptor);
    if !file.metadata()?.file_type().is_socket() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(UnixStream::from(OwnedFd::from(file)))
}

pub(super) fn inherited(parent_pid: u32) -> io::Result<Channel> {
    let descriptor = io::stdout().as_fd().try_clone_to_owned()?;
    Channel::new(private_socket(descriptor, parent_pid)?)
}

/// Sends one descriptor together with the key that names it.
pub(super) fn grant(
    socket: &UnixStream,
    key: [u8; KEY_BYTES],
    descriptor: &impl AsFd,
) -> io::Result<()> {
    let mut key = key;
    let mut part = libc::iovec {
        iov_base: key.as_mut_ptr().cast(),
        iov_len: key.len(),
    };
    let mut control = [0_u64; 8];
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_NOSIGNAL;
    #[cfg(not(target_os = "linux"))]
    let flags = 0;
    // SAFETY: The message points at live, aligned stack buffers. The zeroed control area is larger than one descriptor record, and sendmsg only reads it.
    let sent = unsafe {
        let mut message: libc::msghdr = mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(FD_BYTES) as _;
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(FD_BYTES) as _;
        libc::CMSG_DATA(header)
            .cast::<RawFd>()
            .write_unaligned(descriptor.as_fd().as_raw_fd());
        libc::sendmsg(socket.as_raw_fd(), &message, flags)
    };
    match sent {
        n if n < 0 => Err(io::Error::last_os_error()),
        n if n as usize == KEY_BYTES => Ok(()),
        _ => Err(io::ErrorKind::WriteZero.into()),
    }
}

/// Waits for the next link. `None` means that the parent closed its end.
pub(super) fn adopt(
    socket: &UnixStream,
    parent_pid: u32,
) -> io::Result<Option<(Channel, [u8; KEY_BYTES])>> {
    let Some((descriptor, key)) = receive(socket)? else {
        return Ok(None);
    };
    Ok(Some((
        Channel::new(private_socket(descriptor, parent_pid)?)?,
        key,
    )))
}

pub(super) fn receive(socket: &UnixStream) -> io::Result<Option<(OwnedFd, [u8; KEY_BYTES])>> {
    let mut key = [0_u8; KEY_BYTES];
    let mut part = libc::iovec {
        iov_base: key.as_mut_ptr().cast(),
        iov_len: key.len(),
    };
    let mut control = [0_u64; 8];
    #[cfg(target_os = "linux")]
    let flags = libc::MSG_CMSG_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = 0;
    // SAFETY: The message points at live, aligned and exclusive stack buffers with their real sizes. A received descriptor is new to this process and is owned exactly once.
    let (count, descriptor) = unsafe {
        let mut message: libc::msghdr = mem::zeroed();
        message.msg_iov = &mut part;
        message.msg_iovlen = 1;
        message.msg_control = control.as_mut_ptr().cast();
        message.msg_controllen = libc::CMSG_SPACE(FD_BYTES) as _;
        let count = loop {
            let count = libc::recvmsg(socket.as_raw_fd(), &mut message, flags);
            if count >= 0 {
                break count as usize;
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        };
        let header = libc::CMSG_FIRSTHDR(&message);
        let descriptor = (!header.is_null()
            && (*header).cmsg_level == libc::SOL_SOCKET
            && (*header).cmsg_type == libc::SCM_RIGHTS
            && (*header).cmsg_len as usize == libc::CMSG_LEN(FD_BYTES) as usize)
            .then(|| {
                OwnedFd::from_raw_fd(libc::CMSG_DATA(header).cast::<RawFd>().read_unaligned())
            });
        (count, descriptor)
    };
    if count == 0 {
        return Ok(None);
    }
    let descriptor = descriptor.ok_or(io::ErrorKind::PermissionDenied)?;
    if count != KEY_BYTES {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    #[cfg(not(target_os = "linux"))]
    // SAFETY: fcntl only changes the flags of the descriptor owned above.
    if unsafe { libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some((descriptor, key)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_granted_end_carries_data_and_the_next_wait_sees_the_parent_leave() -> io::Result<()> {
        // SAFETY: getppid has no arguments and cannot fail.
        let parent = unsafe { libc::getppid() } as u32;
        let (host, worker) = UnixStream::pair()?;
        let (mut server, client) = UnixStream::pair()?;
        grant(&host, [7; KEY_BYTES], &client)?;
        let (mut adopted, key) = adopt(&worker, parent)?.unwrap();
        drop(client);
        assert_eq!(key, [7; KEY_BYTES]);
        server.write_all(&[1, 2, 3])?;
        let mut data = [0; 3];
        adopted.read_exact(&mut data)?;
        assert_eq!(data, [1, 2, 3]);
        adopted.close()?;
        assert_eq!(server.read(&mut data)?, 0);
        drop(host);
        assert!(adopt(&worker, parent)?.is_none());
        Ok(())
    }

    #[test]
    fn a_key_without_a_descriptor_or_from_another_parent_is_refused() -> io::Result<()> {
        let (mut host, worker) = UnixStream::pair()?;
        host.write_all(&[7; KEY_BYTES])?;
        assert_eq!(
            adopt(&worker, 1).err().map(|error| error.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        let (_server, client) = UnixStream::pair()?;
        grant(&host, [7; KEY_BYTES], &client)?;
        assert_eq!(
            adopt(&worker, u32::MAX).err().map(|error| error.kind()),
            Some(io::ErrorKind::PermissionDenied)
        );
        Ok(())
    }
}
