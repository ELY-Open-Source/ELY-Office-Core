#![allow(unsafe_code)]

use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Facts, Swap};
use crate::storage::target::Place;
use crate::storage::{ConflictReason, Step, commit::reach};
use crate::{FileIdentity, Fingerprint};

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;

pub(in crate::storage) use platform::flush;

fn is(error: &io::Error, codes: &[i32]) -> bool {
    error.raw_os_error().is_some_and(|c| codes.contains(&c))
}

fn unsupported(error: &io::Error) -> bool {
    is(error, &[libc::EINVAL, libc::ENOSYS, libc::ENOTSUP])
        || is(error, &[libc::EOPNOTSUPP, libc::ENOTTY])
}

fn checked(result: libc::c_int) -> io::Result<()> {
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidFilename.into())
}

pub(in crate::storage) fn name_bytes(name: &OsStr) -> Vec<u8> {
    name.as_bytes().to_vec()
}

pub(in crate::storage) fn name_from(bytes: &[u8]) -> Option<OsString> {
    Some(OsString::from_vec(bytes.to_vec()))
}

pub(in crate::storage) fn valid_name(name: &OsStr) -> bool {
    !name.as_bytes().contains(&0)
}

pub(in crate::storage) fn facts(file: &File) -> io::Result<Facts> {
    let data = file.metadata()?;
    let mut volume = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: the descriptor is open and volume is a valid out pointer of the expected type.
    checked(unsafe { libc::fstatfs(file.as_raw_fd(), volume.as_mut_ptr()) })?;
    // SAFETY: fstatfs succeeded, so it filled the whole structure.
    let volume = unsafe { volume.assume_init() };
    Ok(Facts {
        id: FileIdentity {
            volume: data.dev(),
            file: data.ino().into(),
        },
        links: data.nlink(),
        cloud: platform::placeholder(&data),
        remote: platform::remote(&volume),
    })
}

pub(in crate::storage) fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY)
        .open(path)
}

fn sync_names(directory: &Path) -> io::Result<bool> {
    match flush(&open_directory(directory)?) {
        Ok(()) => Ok(true),
        Err(error) if unsupported(&error) => Ok(false),
        Err(error) => Err(error),
    }
}

pub(in crate::storage) fn sync_directory(directory: &Path) -> io::Result<()> {
    sync_names(directory).map(drop)
}

pub(in crate::storage) fn sync_published(_: &File, directory: &Path) -> io::Result<bool> {
    sync_names(directory)
}

pub(in crate::storage) fn sync_found(target: &Path, directory: &Path) -> io::Result<bool> {
    flush(&File::open(target)?)?;
    sync_names(directory)
}

pub(in crate::storage) fn create_stage(path: &Path, like: Option<&File>) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(if like.is_some() { 0o600 } else { 0o666 })
        .open(path)
}

pub(in crate::storage) fn reopen_stage(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

pub(in crate::storage) fn adopt(from: &File, _: &Path, to: &File, _: &Path) -> io::Result<()> {
    let (wanted, own) = (from.metadata()?, to.metadata()?);
    if (wanted.uid(), wanted.gid()) != (own.uid(), own.gid()) {
        std::os::unix::fs::fchown(to, Some(wanted.uid()), Some(wanted.gid()))?;
    }
    platform::copy_attributes(from, to)?;
    to.set_permissions(wanted.permissions())
}

/// A process that another thread starts holds a copy of every open handle until it runs its program.
/// A file that was just written or locked then looks in use although nobody works on it.
const COPY_WAIT: Duration = Duration::from_millis(500);

/// The target, watched for writers for as long as this value lives.
pub(in crate::storage) struct Held(File);

impl Drop for Held {
    // Closing alone would leave the watch in place as long as such a copy exists.
    fn drop(&mut self) {
        if let Err(error) = platform::unwatch(&self.0) {
            eprintln!("stage=save_unwatch code={error:?}");
        }
    }
}

impl Held {
    pub fn file(&self) -> &File {
        &self.0
    }
}

pub(in crate::storage) fn hold(path: &Path) -> Result<Held, Swap> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Swap::Conflict(ConflictReason::Missing));
        }
        Err(error) if is(&error, &[libc::ELOOP]) => {
            return Err(Swap::Conflict(ConflictReason::Replaced));
        }
        Err(error) => return Err(Swap::Failed(error)),
    };
    watch(&file)?;
    Ok(Held(file))
}

/// Waits for copies of closed handles to go away. A real writer is still there afterwards.
///
/// The caller compares the content after this, so a change in the meantime is found.
fn watch(file: &File) -> Result<(), Swap> {
    let started = Instant::now();
    let mut pause = Duration::from_millis(1);
    let mut waited = false;
    loop {
        let result = platform::watch(file);
        let busy = matches!(result, Err(Swap::Conflict(ConflictReason::Busy)));
        if !busy || started.elapsed() >= COPY_WAIT {
            if waited {
                let waited_ms = started.elapsed().as_millis();
                eprintln!("stage=save_watch waited_ms={waited_ms} busy={busy}");
            }
            return result;
        }
        waited = true;
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    }
}

fn checked_directory(place: &Place) -> Result<File, Swap> {
    let directory = open_directory(&place.directory)?;
    if facts(&directory)?.id != place.id {
        return Err(Swap::Conflict(ConflictReason::DirectoryChanged));
    }
    Ok(directory)
}

pub(in crate::storage) fn replace(
    held: &Held,
    before: &Fingerprint,
    _: &File,
    place: &Place,
    temporary: &OsStr,
) -> Result<Option<PathBuf>, Swap> {
    let directory = checked_directory(place)?;
    let (stage, target) = (c_name(temporary)?, c_name(&place.name)?);
    // The exchange always keeps whatever it displaced, so a late change can be found and undone.
    match platform::rename(&directory, &stage, &target, platform::EXCHANGE) {
        Ok(()) => {}
        Err(error) if unsupported(&error) => {
            return Err(Swap::Conflict(ConflictReason::ConditionUnavailable));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Swap::Conflict(ConflictReason::Missing));
        }
        Err(error) => return Err(Swap::Failed(error)),
    }
    reach(Step::Displaced)?;
    let displaced = place.directory.join(temporary);
    let reason = match inspect(held, before, &displaced) {
        Ok(None) => {
            return Ok(match fs::remove_file(&displaced) {
                Ok(()) => None,
                Err(error) => {
                    eprintln!("stage=displaced_remove code={error:?}");
                    Some(displaced)
                }
            });
        }
        Ok(Some(reason)) => reason,
        Err(error) => {
            eprintln!("stage=displaced_check code={error:?}");
            ConflictReason::Replaced
        }
    };
    platform::rename(&directory, &stage, &target, platform::EXCHANGE)?;
    sync_names(&place.directory)?;
    Err(Swap::Conflict(reason))
}

fn inspect(
    held: &Held,
    before: &Fingerprint,
    displaced: &Path,
) -> io::Result<Option<ConflictReason>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(displaced)?;
    if facts(&file)?.id != facts(held.file())?.id {
        return Ok(Some(ConflictReason::Replaced));
    }
    Ok((!platform::untouched(held.file(), before)?).then_some(ConflictReason::Changed))
}

pub(in crate::storage) fn publish(_: &File, place: &Place, temporary: &OsStr) -> Result<(), Swap> {
    let directory = checked_directory(place)?;
    let (stage, target) = (c_name(temporary)?, c_name(&place.name)?);
    let result = match platform::rename(&directory, &stage, &target, platform::EXCLUSIVE) {
        Err(error) if unsupported(&error) => link(&directory, &stage, &target),
        result => result,
    };
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(Swap::Conflict(ConflictReason::Appeared))
        }
        Err(error) if unsupported(&error) || is(&error, &[libc::EPERM]) => {
            Err(Swap::Conflict(ConflictReason::ConditionUnavailable))
        }
        Err(error) => Err(Swap::Failed(error)),
    }
}

// A hard link fails on an existing name on every file system, including NFS.
fn link(directory: &File, stage: &CString, target: &CString) -> io::Result<()> {
    let fd = directory.as_raw_fd();
    // SAFETY: both names are NUL terminated and the directory descriptor is open.
    checked(unsafe { libc::linkat(fd, stage.as_ptr(), fd, target.as_ptr(), 0) })?;
    // SAFETY: as above.
    checked(unsafe { libc::unlinkat(fd, stage.as_ptr(), 0) })
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;

    pub(super) const EXCHANGE: libc::c_uint = libc::RENAME_EXCHANGE;
    pub(super) const EXCLUSIVE: libc::c_uint = libc::RENAME_NOREPLACE;
    const F_SETSIG: libc::c_int = 10;
    // NFS, SMB, CIFS, SMB2, FUSE, 9p, Ceph, AFS, Coda, GFS2, OCFS2, Lustre.
    const SHARED: [u32; 12] = [
        0x6969,
        0x517b,
        0xff53_4d42,
        0xfe53_4d42,
        0x6573_5546,
        0x0102_1997,
        0x00c3_6400,
        0x5346_414f,
        0x7375_7245,
        0x0116_1970,
        0x7461_636f,
        0x0bd0_0bd0,
    ];

    pub(in crate::storage) fn flush(file: &File) -> io::Result<()> {
        file.sync_all()
    }

    pub(super) fn placeholder(_: &fs::Metadata) -> bool {
        false
    }

    pub(super) fn remote(volume: &libc::statfs) -> bool {
        SHARED.contains(&(volume.f_type as u32))
    }

    pub(super) fn rename(
        directory: &File,
        from: &CString,
        to: &CString,
        flags: libc::c_uint,
    ) -> io::Result<()> {
        let fd = directory.as_raw_fd();
        // SAFETY: both names are NUL terminated and the directory descriptor is open.
        let result = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                fd,
                from.as_ptr(),
                fd,
                to.as_ptr(),
                flags,
            )
        };
        if result == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    // Any writer prevents or breaks a read lease. SIGURG is ignored by default, unlike SIGIO.
    pub(super) fn watch(file: &File) -> Result<(), Swap> {
        let fd = file.as_raw_fd();
        // SAFETY: these fcntl commands take one integer argument and the descriptor is open.
        checked(unsafe { libc::fcntl(fd, F_SETSIG, libc::SIGURG) })?;
        // SAFETY: as above.
        match checked(unsafe { libc::fcntl(fd, libc::F_SETLEASE, libc::F_RDLCK as libc::c_int) }) {
            Ok(()) => Ok(()),
            Err(error) if is(&error, &[libc::EAGAIN]) => Err(Swap::Conflict(ConflictReason::Busy)),
            Err(error) if unsupported(&error) || is(&error, &[libc::EACCES, libc::EPERM]) => {
                Err(Swap::Conflict(ConflictReason::ConditionUnavailable))
            }
            Err(error) => Err(Swap::Failed(error)),
        }
    }

    pub(super) fn unwatch(file: &File) -> io::Result<()> {
        let fd = file.as_raw_fd();
        // SAFETY: this fcntl command takes one integer argument and the descriptor is open.
        match checked(unsafe { libc::fcntl(fd, libc::F_SETLEASE, libc::F_UNLCK as libc::c_int) }) {
            // A writer has broken the lease already.
            Err(error) if is(&error, &[libc::EAGAIN]) => Ok(()),
            result => result,
        }
    }

    pub(super) fn untouched(file: &File, _: &Fingerprint) -> io::Result<bool> {
        // SAFETY: F_GETLEASE takes no argument and the descriptor is open.
        let lease = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLEASE) };
        checked(lease)?;
        Ok(lease == libc::F_RDLCK as libc::c_int)
    }

    fn attribute(file: &File, name: &CString) -> io::Result<Option<Vec<u8>>> {
        let fd = file.as_raw_fd();
        loop {
            // SAFETY: a zero size asks for the length and writes nothing.
            let size = unsafe { libc::fgetxattr(fd, name.as_ptr(), std::ptr::null_mut(), 0) };
            let Ok(size) = usize::try_from(size) else {
                let error = io::Error::last_os_error();
                return if is(&error, &[libc::ENODATA]) {
                    Ok(None)
                } else {
                    Err(error)
                };
            };
            let mut value = vec![0u8; size];
            // SAFETY: value is writable for exactly the size passed.
            let read =
                unsafe { libc::fgetxattr(fd, name.as_ptr(), value.as_mut_ptr().cast(), size) };
            if let Ok(read) = usize::try_from(read) {
                value.truncate(read);
                return Ok(Some(value));
            }
            let error = io::Error::last_os_error();
            if !is(&error, &[libc::ERANGE]) {
                return Err(error);
            }
        }
    }

    fn names(file: &File) -> io::Result<Vec<u8>> {
        let fd = file.as_raw_fd();
        loop {
            // SAFETY: a zero size asks for the length and writes nothing.
            let size = unsafe { libc::flistxattr(fd, std::ptr::null_mut(), 0) };
            let Ok(size) = usize::try_from(size) else {
                let error = io::Error::last_os_error();
                return if unsupported(&error) {
                    Ok(Vec::new())
                } else {
                    Err(error)
                };
            };
            let mut list = vec![0u8; size];
            // SAFETY: list is writable for exactly the size passed.
            let read = unsafe { libc::flistxattr(fd, list.as_mut_ptr().cast(), size) };
            if let Ok(read) = usize::try_from(read) {
                list.truncate(read);
                return Ok(list);
            }
            let error = io::Error::last_os_error();
            if !is(&error, &[libc::ERANGE]) {
                return Err(error);
            }
        }
    }

    pub(super) fn copy_attributes(from: &File, to: &File) -> io::Result<()> {
        for name in names(from)?.split(|&b| b == 0) {
            let access = name == b"system.posix_acl_access" || name == b"security.selinux";
            if !access && !name.starts_with(b"user.") {
                continue;
            }
            let name = c_name(OsStr::from_bytes(name))?;
            let Some(value) = attribute(from, &name)? else {
                continue;
            };
            if attribute(to, &name)?.as_ref() == Some(&value) {
                continue;
            }
            // SAFETY: name is NUL terminated and value is readable for its whole length.
            checked(unsafe {
                libc::fsetxattr(
                    to.as_raw_fd(),
                    name.as_ptr(),
                    value.as_ptr().cast(),
                    value.len(),
                    0,
                )
            })?;
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    pub(super) const EXCHANGE: libc::c_uint = libc::RENAME_SWAP;
    pub(super) const EXCLUSIVE: libc::c_uint = libc::RENAME_EXCL;
    const SF_DATALESS: u32 = 0x4000_0000;

    // Only F_FULLFSYNC reaches the medium. Volumes without it still get the ordinary flush.
    pub(in crate::storage) fn flush(file: &File) -> io::Result<()> {
        match file.sync_all() {
            Err(error) if unsupported(&error) => {
                // SAFETY: the descriptor is open for the duration of the call.
                checked(unsafe { libc::fsync(file.as_raw_fd()) })
            }
            result => result,
        }
    }

    pub(super) fn placeholder(data: &fs::Metadata) -> bool {
        std::os::macos::fs::MetadataExt::st_flags(data) & SF_DATALESS != 0
    }

    pub(super) fn remote(volume: &libc::statfs) -> bool {
        volume.f_flags & libc::MNT_LOCAL as u32 == 0
    }

    pub(super) fn rename(
        directory: &File,
        from: &CString,
        to: &CString,
        flags: libc::c_uint,
    ) -> io::Result<()> {
        let fd = directory.as_raw_fd();
        // SAFETY: both names are NUL terminated and the directory descriptor is open.
        checked(unsafe { libc::renameatx_np(fd, from.as_ptr(), fd, to.as_ptr(), flags) })
    }

    // macOS has no mandatory lock. This only holds back programs that also use flock.
    pub(super) fn watch(file: &File) -> Result<(), Swap> {
        match file.try_lock() {
            Ok(()) => Ok(()),
            Err(fs::TryLockError::WouldBlock) => Err(Swap::Conflict(ConflictReason::Busy)),
            Err(fs::TryLockError::Error(error)) if unsupported(&error) => {
                Err(Swap::Conflict(ConflictReason::ConditionUnavailable))
            }
            Err(fs::TryLockError::Error(error)) => Err(Swap::Failed(error)),
        }
    }

    pub(super) fn unwatch(file: &File) -> io::Result<()> {
        file.unlock()
    }

    pub(super) fn untouched(file: &File, before: &Fingerprint) -> io::Result<bool> {
        Ok(Fingerprint::read(file)? == *before)
    }

    pub(super) fn copy_attributes(from: &File, to: &File) -> io::Result<()> {
        // SAFETY: both descriptors are open and a null state is allowed.
        checked(unsafe {
            libc::fcopyfile(
                from.as_raw_fd(),
                to.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_METADATA,
            )
        })
    }
}
