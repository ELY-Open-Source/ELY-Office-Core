use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{DUPLICATE_CLOSE_SOURCE, DuplicateHandle, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TokenIsAppContainer,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_APPEND_DATA, FILE_GENERIC_READ, FILE_READ_ATTRIBUTES, FILE_TYPE_DISK, FILE_WRITE_DATA,
    GetFileType, SYNCHRONIZE,
};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::ErrorReporting::{
    WER_FAULT_REPORTING_FLAG_NOHEAP, WER_FAULT_REPORTING_NO_UI, WerSetFlags,
};
use windows_sys::Win32::System::JobObjects::{
    JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, QueryInformationJobObject,
};
use windows_sys::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

use super::Access;
use crate::launch::{Child, Lifeline};

fn last(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn token_flag(class: TOKEN_INFORMATION_CLASS) -> io::Result<bool> {
    let mut token = null_mut();
    // SAFETY: The pseudo handle needs no release and the exclusive slot receives the token.
    last(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: Success returned a new handle that nothing else owns.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut value = 0u32;
    let mut length = 0;
    // SAFETY: The class yields one DWORD, which fits the aligned exclusive slot.
    last(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            (&raw mut value).cast(),
            size_of::<u32>() as u32,
            &mut length,
        )
    })?;
    Ok(value != 0)
}

/// The host confines the process when it creates it. This refuses to run without that.
pub(crate) fn confine() -> io::Result<()> {
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    // SAFETY: A null job means the caller's own job, and the output matches the class and size.
    last(unsafe {
        QueryInformationJobObject(
            null_mut(),
            JobObjectExtendedLimitInformation,
            (&raw mut limits).cast(),
            size_of_val(&limits) as u32,
            null_mut(),
        )
    })?;
    let basic = &limits.BasicLimitInformation;
    if !token_flag(TokenIsAppContainer)?
        || basic.LimitFlags & JOB_OBJECT_LIMIT_ACTIVE_PROCESS == 0
        || basic.ActiveProcessLimit != 1
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // SAFETY: Both calls only set flags of this process and take no pointers.
    let result = unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX);
        WerSetFlags(WER_FAULT_REPORTING_FLAG_NOHEAP | WER_FAULT_REPORTING_NO_UI)
    };
    if result < 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}

/// A failed query counts as an exhausted quota.
pub(crate) fn memory() -> u64 {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..PROCESS_MEMORY_COUNTERS_EX::default()
    };
    // SAFETY: The pseudo handle is valid here and the extended structure is announced by its size.
    let ok = unsafe {
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), counters.cb)
    };
    if ok == 0 {
        eprintln!(
            "stage=memory os={:?}",
            io::Error::last_os_error().raw_os_error()
        );
        return u64::MAX;
    }
    counters.PrivateUsage as u64
}

/// Returns the handle value inside the worker.
pub(crate) fn grant(
    child: &Child,
    _: &Lifeline,
    file: &File,
    access: Access,
    _: u64,
) -> io::Result<u64> {
    let rights = match access {
        Access::Read => FILE_GENERIC_READ,
        Access::Write => FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
    };
    let mut handle: HANDLE = null_mut();
    // SAFETY: Both process handles and the source stay open, and the new handle belongs to the worker.
    last(unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            file.as_raw_handle(),
            child.process.as_raw_handle(),
            &mut handle,
            rights,
            0,
            0,
        )
    })?;
    Ok(handle as usize as u64)
}

/// Closes a handle whose request never reached the worker.
pub(crate) fn reclaim(child: &Child, granted: u64) -> io::Result<()> {
    let handle = usize::try_from(granted).map_err(|_| io::ErrorKind::InvalidInput)? as HANDLE;
    // SAFETY: The value came from grant and the worker never learned it, so nothing there uses it.
    last(unsafe {
        DuplicateHandle(
            child.process.as_raw_handle(),
            handle,
            null_mut(),
            null_mut(),
            0,
            0,
            DUPLICATE_CLOSE_SOURCE,
        )
    })
}

pub(crate) struct Inbox;

impl Inbox {
    pub(crate) fn accept(&self, granted: u64) -> io::Result<File> {
        accept(granted)
    }
}

/// Takes over a handle that the host placed in this process for exactly one request.
fn accept(granted: u64) -> io::Result<File> {
    let handle = usize::try_from(granted).map_err(|_| io::ErrorKind::InvalidInput)? as HANDLE;
    if handle.is_null() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // SAFETY: Only the authenticated host sends this value, once, for a handle it created here.
    let file = unsafe { File::from_raw_handle(handle) };
    // SAFETY: The owned handle is open during the call.
    if unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}
