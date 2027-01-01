use std::ffi::{CStr, c_char, c_int};
use std::io;
use std::ptr::null_mut;

use super::unix::limit;

/// Files, sockets, programs and services are denied. Descriptors that are already open keep working.
const PROFILE: &CStr = c"(version 1)
(deny default)
(allow file-read-metadata)
(allow sysctl-read)
(allow process-info* (target self))
(allow signal (target self))";

unsafe extern "C" {
    fn sandbox_init(profile: *const c_char, flags: u64, error: *mut *mut c_char) -> c_int;
    fn sandbox_free_error(error: *mut c_char);
}

/// Fails when the host already runs in App Sandbox, which cannot be nested.
pub(crate) fn confine() -> io::Result<()> {
    limit(libc::RLIMIT_CORE, 0)?;
    let mut error = null_mut();
    // SAFETY: The profile is terminated and the exclusive slot receives an optional message.
    if unsafe { sandbox_init(PROFILE.as_ptr(), 0, &mut error) } != 0 {
        let cause = io::Error::last_os_error();
        if !error.is_null() {
            // SAFETY: The failed call allocated this message and it is released once.
            unsafe { sandbox_free_error(error) };
        }
        return Err(cause);
    }
    Ok(())
}

/// Physical footprint. A failed query counts as an exhausted quota.
pub(crate) fn memory() -> u64 {
    // SAFETY: Zero is valid for this structure of integers.
    let mut usage: libc::rusage_info_v0 = unsafe { std::mem::zeroed() };
    // SAFETY: The version matches the exclusive output structure.
    let result = unsafe {
        libc::proc_pid_rusage(
            libc::getpid(),
            libc::RUSAGE_INFO_V0,
            (&raw mut usage).cast(),
        )
    };
    if result != 0 {
        return u64::MAX;
    }
    usage.ri_phys_footprint
}
