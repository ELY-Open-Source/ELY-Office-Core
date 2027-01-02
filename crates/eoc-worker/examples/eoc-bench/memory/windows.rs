use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::{io, mem};

use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BAD_LENGTH, ERROR_INVALID_PARAMETER, ERROR_NO_MORE_FILES, FILETIME,
    INVALID_HANDLE_VALUE, STILL_ACTIVE,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX, QueryWorkingSet,
};
use windows_sys::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

use super::{Process, Usage};

/// Working set entries saturate at this many sharing processes.
const SHARE_LIMIT: u64 = 7;

fn failed() -> io::Error {
    io::Error::last_os_error()
}

fn is(error: &io::Error, code: u32) -> bool {
    error.raw_os_error() == Some(code as i32)
}

fn open(pid: u32, access: u32) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: the call takes no pointers. A nonnull result is an open handle that nothing else owns.
    unsafe {
        let handle = OpenProcess(access, 0, pid);
        if !handle.is_null() {
            return Ok(Some(OwnedHandle::from_raw_handle(handle)));
        }
    }
    let error = failed();
    if is(&error, ERROR_INVALID_PARAMETER) {
        Ok(None)
    } else {
        Err(error)
    }
}

/// Start time and consumed processor time, or None once the process has exited.
fn times(handle: &OwnedHandle) -> io::Result<Option<(u64, u64)>> {
    let mut code = 0;
    let mut parts = [FILETIME::default(); 4];
    let [created, exited, kernel, user] = &mut parts;
    // SAFETY: the handle is open and every pointer refers to a distinct live variable.
    let done = unsafe {
        GetExitCodeProcess(handle.as_raw_handle(), &raw mut code) != 0
            && GetProcessTimes(handle.as_raw_handle(), created, exited, kernel, user) != 0
    };
    if !done {
        return Err(failed());
    }
    if code != STILL_ACTIVE as u32 {
        return Ok(None);
    }
    let ticks = parts.map(|t| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime));
    Ok(Some((ticks[0], (ticks[2] + ticks[3]) * 100)))
}

/// Number, parent and executable name of every process.
fn listed() -> io::Result<Vec<(u32, u32, String)>> {
    // SAFETY: the call takes no pointers. A valid result is an open handle that nothing else owns.
    let snapshot = unsafe {
        let handle = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if handle == INVALID_HANDLE_VALUE {
            return Err(failed());
        }
        OwnedHandle::from_raw_handle(handle)
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut all = Vec::new();
    // SAFETY: the snapshot is open and the entry carries its own size, as both calls require.
    let mut more = unsafe { Process32FirstW(snapshot.as_raw_handle(), &raw mut entry) };
    while more != 0 {
        let name = entry
            .szExeFile
            .split(|&c| c == 0)
            .next()
            .unwrap_or_default();
        let name = String::from_utf16_lossy(name);
        all.push((entry.th32ProcessID, entry.th32ParentProcessID, name));
        // SAFETY: as above.
        more = unsafe { Process32NextW(snapshot.as_raw_handle(), &raw mut entry) };
    }
    let error = failed();
    if !is(&error, ERROR_NO_MORE_FILES) {
        return Err(error);
    }
    Ok(all)
}

pub(super) fn named(names: &[String]) -> io::Result<Vec<u32>> {
    let wanted = |name: &str| names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let all = listed()?.into_iter();
    Ok(all.filter(|p| wanted(&p.2)).map(|p| p.0).collect())
}

pub(super) fn processes(root: u32) -> io::Result<Vec<(Process, u32)>> {
    let parents: Vec<_> = listed()?.into_iter().map(|(p, o, _)| (p, o)).collect();
    // Only possible relatives are opened, since other users' processes deny access.
    let mut family = vec![root];
    let mut next = 0;
    while let Some(&parent) = family.get(next) {
        next += 1;
        for &(pid, owner) in &parents {
            if owner == parent && pid != 0 && !family.contains(&pid) {
                family.push(pid);
            }
        }
    }
    let mut all = Vec::new();
    for (pid, parent) in parents {
        if !family.contains(&pid) {
            continue;
        }
        let handle = match open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
            Ok(Some(handle)) => handle,
            Ok(None) => continue,
            // A stale parent number can point at a system process that is no relative.
            Err(error) if is(&error, ERROR_ACCESS_DENIED) && pid != root => continue,
            Err(error) => return Err(error),
        };
        if let Some((started, _)) = times(&handle)? {
            all.push((Process { pid, started }, parent));
        }
    }
    Ok(all)
}

/// Raw working set entries, one per resident page.
fn pages(handle: &OwnedHandle) -> io::Result<Vec<usize>> {
    let mut entries = vec![0_usize; 1 << 16];
    loop {
        let bytes = u32::try_from(mem::size_of_val(entries.as_slice()))
            .map_err(|_| io::ErrorKind::InvalidData)?;
        // SAFETY: the buffer is writable for the given size and aligned for a count then entries.
        let done =
            unsafe { QueryWorkingSet(handle.as_raw_handle(), entries.as_mut_ptr().cast(), bytes) };
        let error = failed();
        let count = entries[0];
        if done != 0 {
            entries.truncate(count + 1);
            entries.remove(0);
            return Ok(entries);
        }
        if !is(&error, ERROR_BAD_LENGTH) {
            return Err(error);
        }
        // The set can grow before the next call.
        entries.resize((count + count / 8 + 1024).max(entries.len() * 2), 0);
    }
}

/// Splits pages into private bytes, this process's share and the possible overstatement.
fn split(entries: &[usize], page: u64) -> (u64, u64, u64) {
    let mut private = 0;
    let mut shared = 0.;
    let mut saturated = 0;
    for entry in entries {
        // Bits 0 to 4 hold the protection, 5 to 7 the share count and 8 the shared flag.
        if entry >> 8 & 1 == 0 {
            private += page;
            continue;
        }
        let count = (entry >> 5 & 7) as u64;
        shared += page as f64 / count.max(1) as f64;
        if count == SHARE_LIMIT {
            saturated += page;
        }
    }
    (private, shared.round() as u64, saturated / SHARE_LIMIT)
}

pub(super) fn usage(process: Process) -> io::Result<Option<Usage>> {
    let access = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ;
    let Some(handle) = open(process.pid, access)? else {
        return Ok(None);
    };
    let read = || -> io::Result<_> {
        let mut counters = PROCESS_MEMORY_COUNTERS_EX {
            cb: mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
            ..Default::default()
        };
        // SAFETY: the extended structure begins with the basic one and its size is passed along.
        let done = unsafe {
            GetProcessMemoryInfo(
                handle.as_raw_handle(),
                (&raw mut counters).cast(),
                counters.cb,
            )
        };
        if done == 0 {
            return Err(failed());
        }
        Ok((pages(&handle)?, counters))
    };
    let result = read();
    // An exiting process fails these reads, which is an end rather than an error.
    let Some((_, cpu_nanos)) = times(&handle)?.filter(|t| t.0 == process.started) else {
        return Ok(None);
    };
    let (entries, counters) = result?;
    let mut system = SYSTEM_INFO::default();
    // SAFETY: the call fills one structure through a valid exclusive pointer.
    unsafe { GetSystemInfo(&raw mut system) };
    let page = u64::from(system.dwPageSize);
    let (private, shared, shared_error) = split(&entries, page);
    Ok(Some(Usage {
        private,
        shared,
        shared_error,
        resident: entries.len() as u64 * page,
        commit: Some(counters.PrivateUsage as u64),
        cpu_nanos,
        page_ins: u64::from(counters.PageFaultCount),
        ..Usage::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS_EX2;

    fn entry(count: usize, shared: bool) -> usize {
        0x7000 | usize::from(shared) << 8 | count << 5 | 4
    }

    #[test]
    fn shared_pages_are_divided_and_saturation_is_reported() {
        let entries = [
            entry(0, false),
            entry(0, false),
            entry(1, true),
            entry(4, true),
            entry(7, true),
        ];
        let (private, shared, error) = split(&entries, 4096);
        assert_eq!(private, 8192);
        assert_eq!(shared, (4096. + 1024. + 4096. / 7_f64).round() as u64);
        assert_eq!(error, 4096 / 7);
        assert_eq!(split(&[], 4096), (0, 0, 0));
    }

    #[test]
    fn private_pages_match_the_system_counter() {
        let pid = std::process::id();
        let process = super::super::group(pid).unwrap()[0];
        let measured = usage(process).unwrap().unwrap();
        let handle = open(pid, PROCESS_QUERY_INFORMATION).unwrap().unwrap();
        let mut counters = PROCESS_MEMORY_COUNTERS_EX2 {
            cb: mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32,
            ..Default::default()
        };
        // SAFETY: the structure begins with the basic counters and its size is passed along.
        let done = unsafe {
            GetProcessMemoryInfo(
                handle.as_raw_handle(),
                (&raw mut counters).cast(),
                counters.cb,
            )
        };
        assert_ne!(done, 0);
        // Other tests allocate between the two reads, and more of it under a sanitizer.
        let others = if cfg!(sanitizer) { 256 } else { 32 };
        let system = counters.PrivateWorkingSetSize as u64;
        assert!(
            measured.private.abs_diff(system) < others << 20,
            "{} {system}",
            measured.private
        );
        assert!(measured.charged() <= measured.resident);
    }
}
