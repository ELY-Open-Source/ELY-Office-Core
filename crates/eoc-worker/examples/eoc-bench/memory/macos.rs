use std::{io, mem};

use super::{Process, Usage};

fn record(pid: u32) -> io::Result<Option<libc::rusage_info_v4>> {
    // SAFETY: the structure holds only integers and byte arrays, for which zero is valid.
    let mut info: libc::rusage_info_v4 = unsafe { mem::zeroed() };
    // SAFETY: the flavor names exactly this structure, which the kernel fills during the call.
    let status = unsafe {
        libc::proc_pid_rusage(
            pid as libc::c_int,
            libc::RUSAGE_INFO_V4,
            (&raw mut info).cast(),
        )
    };
    if status == 0 {
        return Ok(Some(info));
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(error)
    }
}

fn children(pid: u32) -> io::Result<Vec<u32>> {
    let mut list = vec![0 as libc::pid_t; 64];
    loop {
        let bytes = libc::c_int::try_from(mem::size_of_val(list.as_slice()))
            .map_err(|_| io::ErrorKind::InvalidData)?;
        // SAFETY: the buffer is valid for writes of exactly the given number of bytes.
        let count = unsafe {
            libc::proc_listchildpids(pid as libc::pid_t, list.as_mut_ptr().cast(), bytes)
        };
        let count = usize::try_from(count).map_err(|_| io::Error::last_os_error())?;
        // A full buffer may be truncated.
        if count < list.len() {
            list.truncate(count);
            return Ok(list.into_iter().map(|p| p as u32).collect());
        }
        list.resize(list.len() * 2, 0);
    }
}

pub(super) fn processes(root: u32) -> io::Result<Vec<(Process, u32)>> {
    let mut all = Vec::new();
    let mut pending = vec![(root, 0)];
    while let Some((pid, parent)) = pending.pop() {
        let Some(info) = record(pid)? else {
            continue;
        };
        let started = info.ri_proc_start_abstime;
        all.push((Process { pid, started }, parent));
        pending.extend(children(pid)?.into_iter().map(|child| (child, pid)));
    }
    Ok(all)
}

// libc points to another crate for the time base, which is one call here.
#[allow(deprecated)]
pub(super) fn usage(process: Process) -> io::Result<Option<Usage>> {
    let Some(info) = record(process.pid)?.filter(|i| i.ri_proc_start_abstime == process.started)
    else {
        return Ok(None);
    };
    let mut scale = libc::mach_timebase_info { numer: 0, denom: 0 };
    // SAFETY: the call writes one structure through a valid exclusive pointer.
    let status = unsafe { libc::mach_timebase_info(&raw mut scale) };
    if status != 0 || scale.denom == 0 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let ticks = u128::from(info.ri_user_time) + u128::from(info.ri_system_time);
    let nanos = ticks * u128::from(scale.numer) / u128::from(scale.denom);
    Ok(Some(Usage {
        // The footprint already charges shared, compressed and graphics memory to one owner.
        private: info.ri_phys_footprint,
        resident: info.ri_resident_size,
        cpu_nanos: u64::try_from(nanos).map_err(|_| io::ErrorKind::InvalidData)?,
        page_ins: info.ri_pageins,
        ..Usage::default()
    }))
}
