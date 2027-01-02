use std::ffi::c_void;
use std::fs::File;
use std::io::{self, PipeWriter};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsHandle, AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::ptr::{null, null_mut};

use eoc::model::quota::{COMMIT_RESERVE, Quota};
use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, NTSTATUS, RtlNtStatusToDosError,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    CreateRestrictedToken, DISABLE_MAX_PRIVILEGE, SID_AND_ATTRIBUTES, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_QUERY,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessAsUserW, DETACHED_PROCESS,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    OpenProcessToken, PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
    PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute,
    WaitForSingleObject,
};

const ALL_APPLICATION_PACKAGES_OPT_OUT: u32 = 1;
const CHILD_PROCESS_RESTRICTED: u32 = 1;
const DEP: u64 = 1;
const HEAP_TERMINATE: u64 = 1 << 12;
const BOTTOM_UP_ASLR: u64 = 1 << 16;
const HIGH_ENTROPY_ASLR: u64 = 1 << 20;
const STRICT_HANDLES: u64 = 1 << 24;
const NO_WIN32K: u64 = 1 << 28;
const NO_EXTENSION_POINTS: u64 = 1 << 32;
const NO_DYNAMIC_CODE: u64 = 1 << 36;
const NO_CUSTOM_FONTS: u64 = 1 << 48;
/// Also keeps the loader from searching the program's folder, which may be on a network share.
const PREFER_SYSTEM_IMAGES: u64 = 1 << 60;
const MITIGATIONS: u64 = DEP
    | HEAP_TERMINATE
    | BOTTOM_UP_ASLR
    | HIGH_ENTROPY_ASLR
    | STRICT_HANDLES
    | NO_WIN32K
    | NO_EXTENSION_POINTS
    // AddressSanitizer writes its checks into the functions of the system when the process starts.
    | if cfg!(sanitizer) { 0 } else { NO_DYNAMIC_CODE }
    | NO_CUSTOM_FONTS
    | PREFER_SYSTEM_IMAGES;

/// S-1-15-2 followed by seven random words, so no worker shares an identity with another.
#[repr(C)]
struct Package {
    revision: u8,
    count: u8,
    authority: [u8; 6],
    parts: [u32; 8],
}

impl Package {
    fn new(random: [u32; 7]) -> Self {
        let mut parts = [2; 8];
        parts[1..].copy_from_slice(&random);
        Self {
            revision: 1,
            count: 8,
            authority: [0, 0, 0, 0, 0, 15],
            parts,
        }
    }
}

fn last(ok: i32) -> io::Result<()> {
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[repr(C)]
struct ObjectAttributes {
    length: u32,
    root: HANDLE,
    name: *const c_void,
    attributes: u32,
    descriptor: *const c_void,
    quality: *const c_void,
}

#[link(name = "ntdll", kind = "raw-dylib")]
unsafe extern "system" {
    fn NtCreateLowBoxToken(
        token: *mut HANDLE,
        existing: HANDLE,
        access: u32,
        attributes: *const ObjectAttributes,
        package: *const Package,
        capability_count: u32,
        capabilities: *const SID_AND_ATTRIBUTES,
        handle_count: u32,
        handles: *const HANDLE,
    ) -> NTSTATUS;
}

/// A container token without capabilities or privileges. Unlike a registered container profile
/// it leaves no folder or registry key behind, and gives the worker no writable folder.
fn confined_token(package: &Package) -> io::Result<OwnedHandle> {
    let access = TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY;
    let mut token = null_mut();
    // SAFETY: The pseudo handle needs no release and the exclusive slot receives the token.
    last(unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut token) })?;
    // SAFETY: Success returned a new handle that nothing else owns.
    let own = unsafe { OwnedHandle::from_raw_handle(token) };
    // SAFETY: The source token is open, the lists are empty and the slot is exclusive.
    last(unsafe {
        CreateRestrictedToken(
            own.as_raw_handle(),
            DISABLE_MAX_PRIVILEGE,
            0,
            null(),
            0,
            null(),
            0,
            null(),
            &mut token,
        )
    })?;
    // SAFETY: Success returned a new handle that nothing else owns.
    let limited = unsafe { OwnedHandle::from_raw_handle(token) };
    let attributes = ObjectAttributes {
        length: size_of::<ObjectAttributes>() as u32,
        root: null_mut(),
        name: null(),
        attributes: 0,
        descriptor: null(),
        quality: null(),
    };
    // SAFETY: The token is open, the package is a complete SID and both lists are empty.
    let status = unsafe {
        NtCreateLowBoxToken(
            &mut token,
            limited.as_raw_handle(),
            access,
            &attributes,
            package,
            0,
            null(),
            0,
            null(),
        )
    };
    if status < 0 {
        // SAFETY: The conversion takes and returns plain integers.
        let code = unsafe { RtlNtStatusToDosError(status) };
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    // SAFETY: Success returned a new handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(token) })
}

fn inheritable(handle: impl Into<OwnedHandle>) -> io::Result<OwnedHandle> {
    let handle = handle.into();
    // SAFETY: The exclusively owned handle stays open during this synchronous call.
    last(unsafe {
        SetHandleInformation(
            handle.as_raw_handle(),
            HANDLE_FLAG_INHERIT,
            HANDLE_FLAG_INHERIT,
        )
    })?;
    Ok(handle)
}

fn job() -> io::Result<OwnedHandle> {
    // SAFETY: Null attributes and name request an unnamed, non-inheritable job.
    let handle = unsafe { CreateJobObjectW(null(), null()) };
    if handle.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The call above returned a new handle that nothing else owns.
    let job = unsafe { OwnedHandle::from_raw_handle(handle) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.ProcessMemoryLimit = (Quota::MemoryBytes.platform_default() + COMMIT_RESERVE) as usize;
    // SAFETY: The initialised structure matches the class and size and is only read during the call.
    last(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        )
    })?;
    Ok(job)
}

/// Every value passed to `set` must outlive the list, which only keeps pointers.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: A null list only asks for the size, which the call writes to the exclusive slot.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        let mut storage = vec![0usize; size.div_ceil(size_of::<usize>())];
        // SAFETY: The pointer-aligned buffer holds at least the requested size.
        last(unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), count, 0, &mut size)
        })?;
        Ok(Self(storage))
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn set<T: ?Sized>(&mut self, key: u32, value: &T) -> io::Result<()> {
        // SAFETY: The list is initialised and the caller keeps the value alive until it is deleted.
        last(unsafe {
            UpdateProcThreadAttribute(
                self.list(),
                0,
                key as usize,
                (&raw const *value).cast::<c_void>(),
                size_of_val(value),
                null_mut(),
                null(),
            )
        })
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: new only returns initialised lists and this is their single deletion.
        unsafe { DeleteProcThreadAttributeList(self.list()) }
    }
}

pub(super) struct Launch {
    program: Vec<u16>,
    package: Package,
    output: File,
    /// Replaces the host's own error output.
    pub(super) errors: Option<PipeWriter>,
}

impl Launch {
    pub(super) fn new(program: &Path, random: [u32; 7], output: File) -> Self {
        Self {
            program: program.as_os_str().encode_wide().chain([0]).collect(),
            package: Package::new(random),
            output,
            errors: None,
        }
    }

    pub(super) fn spawn(&mut self) -> io::Result<Child> {
        let (reader, input) = io::pipe()?;
        let reader = inheritable(reader)?;
        let output = inheritable(self.output.try_clone()?)?;
        let errors = match &self.errors {
            Some(pipe) => pipe.as_handle().try_clone_to_owned()?,
            None => io::stderr().as_handle().try_clone_to_owned()?,
        };
        let raw = errors.as_raw_handle();
        let errors = if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(inheritable(errors)?)
        };
        let mut handles: Vec<HANDLE> = vec![reader.as_raw_handle(), output.as_raw_handle()];
        handles.extend(errors.as_ref().map(AsRawHandle::as_raw_handle));

        let job = job()?;
        let jobs = [job.as_raw_handle()];
        let token = confined_token(&self.package)?;
        let mut attributes = Attributes::new(5)?;
        // The runtime of AddressSanitizer does not start with the rights of a restricted package. No
        // such build is shipped.
        if !cfg!(sanitizer) {
            attributes.set(
                PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
                &ALL_APPLICATION_PACKAGES_OPT_OUT,
            )?;
        }
        attributes.set(
            PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
            &CHILD_PROCESS_RESTRICTED,
        )?;
        attributes.set(PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, &MITIGATIONS)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;
        attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, handles.as_slice())?;

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        startup.StartupInfo.hStdInput = handles[0];
        startup.StartupInfo.hStdOutput = handles[1];
        startup.StartupInfo.hStdError = handles.get(2).copied().unwrap_or(null_mut());
        startup.lpAttributeList = attributes.list();

        // The working directory must not pin or reveal the host's own directory.
        let mut directory = [0u16; 260];
        // SAFETY: The call writes at most the given number of units to the exclusive buffer.
        let length = unsafe { GetSystemDirectoryW(directory.as_mut_ptr(), directory.len() as u32) };
        if length == 0 || length as usize >= directory.len() {
            return Err(io::Error::last_os_error());
        }
        let mut arguments: Vec<u16> = "eoc-worker\0".encode_utf16().collect();
        let environment = [0u16; 2];
        let mut process = PROCESS_INFORMATION::default();
        // SAFETY: All strings are terminated, the argument buffer is writable, and every pointer in the attribute list lives until after this call.
        last(unsafe {
            CreateProcessAsUserW(
                token.as_raw_handle(),
                self.program.as_ptr(),
                arguments.as_mut_ptr(),
                null(),
                null(),
                1,
                DETACHED_PROCESS | EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                environment.as_ptr().cast(),
                directory.as_ptr(),
                (&raw const startup).cast(),
                &mut process,
            )
        })?;
        // SAFETY: Success returns two new handles, each taken over exactly once here.
        let (handle, _thread) = unsafe {
            (
                OwnedHandle::from_raw_handle(process.hProcess),
                OwnedHandle::from_raw_handle(process.hThread),
            )
        };
        Ok(Child {
            process: handle,
            pid: process.dwProcessId,
            input: Some(input),
            _job: job,
        })
    }
}

/// Closing the job handle ends the worker, so it cannot outlive its host.
pub(super) struct Child {
    pub(super) process: OwnedHandle,
    pid: u32,
    input: Option<PipeWriter>,
    _job: OwnedHandle,
}

impl Child {
    pub(super) fn id(&self) -> u32 {
        self.pid
    }

    /// The private stream that names the host and later brings replacement links.
    pub(super) fn take_input(&mut self) -> Option<PipeWriter> {
        self.input.take()
    }

    fn poll(&self, milliseconds: u32) -> io::Result<Option<ExitStatus>> {
        // SAFETY: The owned process handle stays open during the wait.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), milliseconds) } {
            WAIT_OBJECT_0 => {
                let mut code = 0;
                // SAFETY: The process handle is open and the exclusive slot receives the code.
                last(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) })?;
                Ok(Some(ExitStatus::from_raw(code)))
            }
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }

    pub(super) fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.poll(0)
    }

    pub(super) fn wait(&mut self) -> io::Result<ExitStatus> {
        self.input = None;
        self.poll(INFINITE)?
            .ok_or_else(|| io::ErrorKind::TimedOut.into())
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        // SAFETY: The owned handle has full access to this child and stays open during the call.
        let stopped = last(unsafe { TerminateProcess(self.process.as_raw_handle(), 1) });
        // A process that is already ending refuses this call shortly before its handle is signalled.
        if stopped.is_err() && self.poll(1000)?.is_some() {
            return Ok(());
        }
        stopped
    }
}
