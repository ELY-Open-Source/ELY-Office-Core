#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString, c_void};
use std::fs::{File, FileTimes, OpenOptions};
use std::io;
use std::mem::{offset_of, size_of};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::{FileTimesExt, MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

use windows_sys::Wdk::Storage::FileSystem::{
    FILE_INFORMATION_CLASS, FILE_RENAME_INFORMATION, FILE_RENAME_POSIX_SEMANTICS,
    FILE_RENAME_REPLACE_IF_EXISTS, FileRenameInformation, FileRenameInformationEx,
    NtSetInformationFile,
};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS, ERROR_HANDLE_EOF, ERROR_INSUFFICIENT_BUFFER,
    ERROR_INVALID_FUNCTION, ERROR_INVALID_LEVEL, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED,
    ERROR_SHARING_VIOLATION, GENERIC_READ, GENERIC_WRITE, INVALID_HANDLE_VALUE,
    RtlNtStatusToDosError,
};
use windows_sys::Win32::Security::{
    DACL_SECURITY_INFORMATION, GetKernelObjectSecurity, SetKernelObjectSecurity,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_ENCRYPTED, FILE_ATTRIBUTE_HIDDEN,
    FILE_ATTRIBUTE_NOT_CONTENT_INDEXED, FILE_ATTRIBUTE_OFFLINE,
    FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN, FILE_ATTRIBUTE_SYSTEM,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_ID_INFO, FILE_INFO_BY_HANDLE_CLASS, FILE_LIST_DIRECTORY,
    FILE_REMOTE_PROTOCOL_INFO, FILE_SHARE_DELETE, FILE_SHARE_READ, FileIdInfo,
    FileRemoteProtocolInfo, FindClose, FindFirstStreamW, FindNextStreamW, FindStreamInfoStandard,
    GetFileInformationByHandle, GetFileInformationByHandleEx, WIN32_FIND_STREAM_DATA, WRITE_DAC,
};
use windows_sys::Win32::System::IO::IO_STATUS_BLOCK;

use super::{Facts, Swap};
use crate::storage::ConflictReason;
use crate::storage::target::Place;
use crate::{FileIdentity, Fingerprint};

const DIRECTORY_WAIT: Duration = Duration::from_secs(2);

fn is(error: &io::Error, codes: &[u32]) -> bool {
    error
        .raw_os_error()
        .is_some_and(|code| codes.contains(&code.cast_unsigned()))
}

fn unsupported(error: &io::Error) -> bool {
    is(
        error,
        &[
            ERROR_INVALID_PARAMETER,
            ERROR_NOT_SUPPORTED,
            ERROR_INVALID_FUNCTION,
            ERROR_INVALID_LEVEL,
        ],
    )
}

pub(in crate::storage) fn name_bytes(name: &OsStr) -> Vec<u8> {
    name.encode_wide().flat_map(u16::to_le_bytes).collect()
}

pub(in crate::storage) fn name_from(bytes: &[u8]) -> Option<OsString> {
    let (units, rest) = bytes.as_chunks::<2>();
    let wide: Vec<_> = units.iter().map(|&unit| u16::from_le_bytes(unit)).collect();
    rest.is_empty().then(|| OsString::from_wide(&wide))
}

pub(in crate::storage) fn valid_name(name: &OsStr) -> bool {
    name.encode_wide().all(|unit| {
        unit >= 32 && !u8::try_from(unit).is_ok_and(|byte| b"<>:\"/\\|?*".contains(&byte))
    })
}

/// `T` must be the plain C structure that `class` fills.
unsafe fn query<T: Default>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS) -> io::Result<T> {
    let mut value = T::default();
    // SAFETY: the caller matches T to the class, and the length passed is exactly its size.
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            class,
            ptr::from_mut(&mut value).cast(),
            size_of::<T>() as u32,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(value)
}

pub(in crate::storage) fn facts(file: &File) -> io::Result<Facts> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open for the duration of the call and info is a valid out pointer.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: FILE_ID_INFO is the structure documented for FileIdInfo.
    let id = match unsafe { query::<FILE_ID_INFO>(file, FileIdInfo) } {
        Ok(id) => FileIdentity {
            volume: id.VolumeSerialNumber,
            file: u128::from_le_bytes(id.FileId.Identifier),
        },
        // Servers without 128-bit identifiers still report the 64-bit index.
        Err(error) if unsupported(&error) => {
            let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
            FileIdentity {
                volume: info.dwVolumeSerialNumber.into(),
                file: index.into(),
            }
        }
        Err(error) => return Err(error),
    };
    // SAFETY: FILE_REMOTE_PROTOCOL_INFO is the structure documented for this class.
    let remote = match unsafe { query::<FILE_REMOTE_PROTOCOL_INFO>(file, FileRemoteProtocolInfo) } {
        Ok(_) => true,
        Err(error) if unsupported(&error) => false,
        Err(error) => return Err(error),
    };
    let recall = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_OFFLINE;
    Ok(Facts {
        id,
        links: info.nNumberOfLinks.into(),
        cloud: info.dwFileAttributes & recall != 0,
        remote,
    })
}

pub(in crate::storage) fn open_directory(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

pub(in crate::storage) fn flush(file: &File) -> io::Result<()> {
    file.sync_all()
}

// NTFS journals names itself. Flushing the renamed file is what makes the rename durable.
pub(in crate::storage) fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

pub(in crate::storage) fn sync_published(published: &File, _: &Path) -> io::Result<bool> {
    published.sync_all()?;
    Ok(true)
}

pub(in crate::storage) fn sync_found(target: &Path, _: &Path) -> io::Result<bool> {
    OpenOptions::new().write(true).open(target)?.sync_all()?;
    Ok(true)
}

pub(in crate::storage) fn create_stage(path: &Path, like: Option<&File>) -> io::Result<File> {
    let kept = FILE_ATTRIBUTE_HIDDEN
        | FILE_ATTRIBUTE_SYSTEM
        | FILE_ATTRIBUTE_NOT_CONTENT_INDEXED
        | FILE_ATTRIBUTE_ENCRYPTED;
    let attributes = match like {
        Some(file) => file.metadata()?.file_attributes() & kept,
        None => 0,
    };
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE | WRITE_DAC)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .attributes(attributes)
        .open(path)
}

/// A finished temporary file, opened so that it can be renamed and nobody else can write to it.
pub(in crate::storage) fn reopen_stage(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .access_mode(GENERIC_READ | GENERIC_WRITE | DELETE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)
}

fn access_list(file: &File) -> io::Result<Vec<u64>> {
    let mut words: Vec<u64> = Vec::new();
    loop {
        let mut needed = 0;
        // SAFETY: the buffer is 8-byte aligned and its full length in bytes is passed.
        let ok = unsafe {
            GetKernelObjectSecurity(
                file.as_raw_handle(),
                DACL_SECURITY_INFORMATION,
                words.as_mut_ptr().cast(),
                size_of_val(words.as_slice()) as u32,
                &mut needed,
            )
        };
        if ok != 0 {
            return Ok(words);
        }
        let error = io::Error::last_os_error();
        let length = (needed as usize).div_ceil(8);
        if !is(&error, &[ERROR_INSUFFICIENT_BUFFER]) || length <= words.len() {
            return Err(error);
        }
        words = vec![0u64; length];
    }
}

fn copy_access_list(from: &File, to: &File) -> io::Result<()> {
    const INHERITED: u64 = 0x0400 << 16;
    const REQUEST_INHERITED: u64 = 0x0100 << 16;
    let wanted = access_list(from)?;
    if access_list(to)? == wanted {
        return Ok(());
    }
    let mut request = wanted.clone();
    if let Some(head) = request.first_mut()
        && *head & INHERITED != 0
    {
        *head |= REQUEST_INHERITED;
    }
    // SAFETY: request is a self-relative descriptor returned by the system, in aligned memory.
    let ok = unsafe {
        SetKernelObjectSecurity(
            to.as_raw_handle(),
            DACL_SECURITY_INFORMATION,
            request.as_mut_ptr().cast(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if access_list(to)? != wanted {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

struct Streams(*mut c_void);

impl Drop for Streams {
    fn drop(&mut self) {
        // SAFETY: the handle came from FindFirstStreamW and is closed once.
        unsafe { FindClose(self.0) };
    }
}

fn named_streams(path: &Path) -> io::Result<Vec<OsString>> {
    let wide: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut data = WIN32_FIND_STREAM_DATA::default();
    // SAFETY: wide is NUL terminated and data is the structure this information level fills.
    let handle = unsafe {
        FindFirstStreamW(
            wide.as_ptr(),
            FindStreamInfoStandard,
            ptr::from_mut(&mut data).cast(),
            0,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let error = io::Error::last_os_error();
        if unsupported(&error) || is(&error, &[ERROR_HANDLE_EOF]) {
            return Ok(Vec::new());
        }
        return Err(error);
    }
    let search = Streams(handle);
    let mut names = Vec::new();
    loop {
        let name = data.cStreamName;
        let length = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let name = OsString::from_wide(&name[..length]);
        if name != "::$DATA" {
            names.push(name);
        }
        // SAFETY: the search handle is live and data is a valid out pointer.
        if unsafe { FindNextStreamW(search.0, ptr::from_mut(&mut data).cast()) } == 0 {
            let error = io::Error::last_os_error();
            return if is(&error, &[ERROR_HANDLE_EOF]) {
                Ok(names)
            } else {
                Err(error)
            };
        }
    }
}

pub(in crate::storage) fn adopt(
    from: &File,
    source: &Path,
    to: &File,
    stage: &Path,
) -> io::Result<()> {
    copy_access_list(from, to)?;
    let original = from.metadata()?;
    let encrypted = |bits: u32| bits & FILE_ATTRIBUTE_ENCRYPTED != 0;
    if encrypted(original.file_attributes()) != encrypted(to.metadata()?.file_attributes()) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let within = |path: &Path, stream: &OsStr| {
        let mut full = path.as_os_str().to_owned();
        full.push(stream);
        PathBuf::from(full)
    };
    for stream in named_streams(source)? {
        let mut input = File::open(within(source, &stream))?;
        let mut output = File::create_new(within(stage, &stream))?;
        io::copy(&mut input, &mut output)?;
        output.sync_all()?;
    }
    to.set_times(FileTimes::new().set_created(original.created()?))
}

/// The target opened so that nobody can write to it or open it for writing.
pub(in crate::storage) struct Held(File);

impl Held {
    pub fn file(&self) -> &File {
        &self.0
    }
}

pub(in crate::storage) fn hold(path: &Path) -> Result<Held, Swap> {
    match OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)
    {
        Ok(file) => Ok(Held(file)),
        Err(error) if is(&error, &[ERROR_SHARING_VIOLATION]) => {
            Err(Swap::Conflict(ConflictReason::Busy))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(Swap::Conflict(ConflictReason::Missing))
        }
        Err(error) => Err(Swap::Failed(error)),
    }
}

// Renames by path open the parent for writing, so this handle keeps them out of the directory.
fn lock_directory(place: &Place) -> Result<File, Swap> {
    let started = Instant::now();
    let directory = loop {
        match OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&place.directory)
        {
            Ok(directory) => break directory,
            Err(error) if is(&error, &[ERROR_SHARING_VIOLATION]) => {
                if started.elapsed() >= DIRECTORY_WAIT {
                    return Err(Swap::Conflict(ConflictReason::Busy));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(Swap::Failed(error)),
        }
    };
    if facts(&directory)?.id != place.id {
        return Err(Swap::Conflict(ConflictReason::DirectoryChanged));
    }
    Ok(directory)
}

// A bare name renames inside the current directory of the file without opening the parent again.
fn rename(file: &File, name: &OsStr, class: FILE_INFORMATION_CLASS, flags: u32) -> io::Result<()> {
    let wide: Vec<_> = name.encode_wide().collect();
    let length = size_of_val(wide.as_slice());
    let size = (offset_of!(FILE_RENAME_INFORMATION, FileName) + length)
        .max(size_of::<FILE_RENAME_INFORMATION>());
    let mut buffer = vec![0u64; size.div_ceil(8)];
    let info = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    let mut status = IO_STATUS_BLOCK::default();
    // SAFETY: buffer is zeroed, aligned to 8 and long enough for the header plus the whole name.
    let code = unsafe {
        (*info).Anonymous.Flags = flags;
        (*info).FileNameLength = length as u32;
        let start = ptr::addr_of_mut!((*info).FileName).cast::<u16>();
        ptr::copy_nonoverlapping(wide.as_ptr(), start, wide.len());
        NtSetInformationFile(
            file.as_raw_handle(),
            &mut status,
            info.cast(),
            size as u32,
            class,
        )
    };
    if code == 0 {
        return Ok(());
    }
    // SAFETY: this only maps one status value to another.
    let code = unsafe { RtlNtStatusToDosError(code) };
    Err(io::Error::from_raw_os_error(code.cast_signed()))
}

pub(in crate::storage) fn replace(
    held: &Held,
    _: &Fingerprint,
    stage: &File,
    place: &Place,
    _: &OsStr,
) -> Result<Option<PathBuf>, Swap> {
    let _directory = lock_directory(place)?;
    let current = match File::open(place.path()) {
        Ok(file) => facts(&file)?.id,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Swap::Conflict(ConflictReason::Missing));
        }
        Err(error) => return Err(Swap::Failed(error)),
    };
    if current != facts(held.file())?.id {
        return Err(Swap::Conflict(ConflictReason::Replaced));
    }
    let flags = FILE_RENAME_REPLACE_IF_EXISTS | FILE_RENAME_POSIX_SEMANTICS;
    match rename(stage, &place.name, FileRenameInformationEx, flags) {
        Ok(()) => Ok(None),
        Err(error) if unsupported(&error) => {
            Err(Swap::Conflict(ConflictReason::ConditionUnavailable))
        }
        Err(error) if is(&error, &[ERROR_SHARING_VIOLATION]) => {
            Err(Swap::Conflict(ConflictReason::Busy))
        }
        Err(error) => Err(Swap::Failed(error)),
    }
}

pub(in crate::storage) fn publish(stage: &File, place: &Place, _: &OsStr) -> Result<(), Swap> {
    if facts(&open_directory(&place.directory)?)?.id != place.id {
        return Err(Swap::Conflict(ConflictReason::DirectoryChanged));
    }
    match rename(stage, &place.name, FileRenameInformation, 0) {
        Ok(()) => Ok(()),
        Err(error) if is(&error, &[ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS]) => {
            Err(Swap::Conflict(ConflictReason::Appeared))
        }
        Err(error) => Err(Swap::Failed(error)),
    }
}
