#[cfg(unix)]
pub(crate) fn stop_own_child(pid: u32) -> std::io::Result<()> {
    let child = libc::pid_t::try_from(pid).unwrap();
    assert!(child > 0);
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: The test owns this unreaped child. Only the positive PID is signalled and the aligned output is exclusive until waitid returns.
    unsafe {
        if libc::kill(child, libc::SIGKILL) != 0
            || libc::waitid(
                libc::P_PID,
                pid,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            ) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn stop_own_child(pid: u32) -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };

    // SAFETY: This test retains the worker's child handle, takes sole ownership of a second non-null handle and uses it synchronously on this thread.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid);
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let child = OwnedHandle::from_raw_handle(handle);
        if TerminateProcess(child.as_raw_handle(), 1) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let status = WaitForSingleObject(child.as_raw_handle(), 10000);
        if status == WAIT_FAILED {
            return Err(std::io::Error::last_os_error());
        }
        assert_eq!(status, WAIT_OBJECT_0);
    }
    Ok(())
}
