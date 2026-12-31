use std::{fs, io};

use super::proc_text::{Stat, rollup, stat};
use super::{Process, Usage};

fn gone(error: &io::Error) -> bool {
    // procfs reports ESRCH when a process ends between opening and reading its file.
    error.kind() == io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

fn read(pid: u32, name: &str) -> io::Result<Option<String>> {
    match fs::read_to_string(format!("/proc/{pid}/{name}")) {
        Ok(text) => Ok(Some(text)),
        Err(error) if gone(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn status(pid: u32) -> io::Result<Option<Stat>> {
    let Some(text) = read(pid, "stat")? else {
        return Ok(None);
    };
    let value = stat(&text).ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(value).filter(|s| !s.zombie))
}

pub(super) fn processes(_: u32) -> io::Result<Vec<(Process, u32)>> {
    let mut all = Vec::new();
    for entry in fs::read_dir("/proc")? {
        let name = entry?.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        if let Some(value) = status(pid)? {
            let started = value.started;
            all.push((Process { pid, started }, value.parent));
        }
    }
    Ok(all)
}

pub(super) fn usage(process: Process) -> io::Result<Option<Usage>> {
    // SAFETY: sysconf reads a constant and touches no memory of this process.
    let hertz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) })
        .ok()
        .filter(|&n| n > 0)
        .ok_or_else(io::Error::last_os_error)?;
    let Some(text) = read(process.pid, "smaps_rollup")? else {
        return Ok(None);
    };
    let Some(value) = status(process.pid)?.filter(|s| s.started == process.started) else {
        return Ok(None);
    };
    let sizes = rollup(&text).ok_or(io::ErrorKind::InvalidData)?;
    Ok(Some(Usage {
        cpu_nanos: value.cpu_ticks * 1_000_000_000 / hertz,
        page_ins: value.major_faults,
        ..sizes
    }))
}
