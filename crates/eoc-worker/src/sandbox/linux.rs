use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::ptr::null;
use std::sync::OnceLock;

use eoc::model::quota::{COMMIT_RESERVE, Quota};
#[cfg(target_arch = "x86_64")]
use libc::BPF_JGE;
use libc::{
    BPF_ABS, BPF_JEQ, BPF_JMP, BPF_JSET, BPF_K, BPF_LD, BPF_RET, BPF_W, c_long, seccomp_data,
    sock_filter, sock_fprog,
};

use super::unix::limit;

#[cfg(target_arch = "x86_64")]
const ARCHITECTURE: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const ARCHITECTURE: u32 = 0xc000_00b7;
#[cfg(target_arch = "x86_64")]
const X32_CALLS: u32 = 0x4000_0000;
const SYS_FCHMODAT2: c_long = 452;
const SYS_SETXATTRAT: c_long = 463;
const SYS_REMOVEXATTRAT: c_long = 466;
const SYS_OPEN_TREE_ATTR: c_long = 467;
const SYS_FILE_SETATTR: c_long = 469;

const LANDLOCK_VERSION: libc::c_uint = 1;
const LANDLOCK_THREADS: libc::c_uint = 1 << 3;
/// Handled file rights by Landlock version, all denied because no rule is added.
const FILE_RIGHTS: [(c_long, u64); 5] = [
    (1, (1 << 13) - 1),
    (2, 1 << 13),
    (3, 1 << 14),
    (5, 1 << 15),
    (9, 1 << 16),
];

/// Refused everywhere: sockets, programs, other processes, kernel surfaces and path metadata.
const DENIED: &[c_long] = &[
    libc::SYS_socket,
    libc::SYS_socketpair,
    libc::SYS_connect,
    libc::SYS_bind,
    libc::SYS_listen,
    libc::SYS_accept,
    libc::SYS_accept4,
    libc::SYS_execve,
    libc::SYS_execveat,
    libc::SYS_unshare,
    libc::SYS_setns,
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_process_madvise,
    libc::SYS_pidfd_open,
    libc::SYS_pidfd_getfd,
    libc::SYS_pidfd_send_signal,
    libc::SYS_kill,
    libc::SYS_tkill,
    libc::SYS_rt_sigqueueinfo,
    libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_io_uring_setup,
    libc::SYS_io_uring_enter,
    libc::SYS_io_uring_register,
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_keyctl,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_pivot_root,
    libc::SYS_chroot,
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_open_by_handle_at,
    // Landlock only covers this from version 3.
    libc::SYS_truncate,
    libc::SYS_fchmodat,
    SYS_FCHMODAT2,
    libc::SYS_fchownat,
    libc::SYS_utimensat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
    SYS_SETXATTRAT,
    SYS_REMOVEXATTRAT,
    SYS_OPEN_TREE_ATTR,
    SYS_FILE_SETATTR,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_fork,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_vfork,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chmod,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chown,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_lchown,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_utime,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_utimes,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_futimesat,
];

fn done(result: c_long) -> io::Result<c_long> {
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

fn load(offset: usize) -> sock_filter {
    step(BPF_LD | BPF_W | BPF_ABS, 0, 0, offset as u32)
}

fn step(code: u32, yes: u8, no: u8, value: u32) -> sock_filter {
    sock_filter {
        code: code as u16,
        jt: yes,
        jf: no,
        k: value,
    }
}

fn refuse(code: i32) -> sock_filter {
    step(BPF_RET | BPF_K, 0, 0, libc::SECCOMP_RET_ERRNO | code as u32)
}

fn filter() -> Vec<sock_filter> {
    let equal = BPF_JMP | BPF_JEQ | BPF_K;
    let stop = step(BPF_RET | BPF_K, 0, 0, libc::SECCOMP_RET_KILL_PROCESS);
    let mut program = vec![
        load(std::mem::offset_of!(seccomp_data, arch)),
        step(equal, 1, 0, ARCHITECTURE),
        stop,
        load(std::mem::offset_of!(seccomp_data, nr)),
    ];
    #[cfg(target_arch = "x86_64")]
    program.extend([step(BPF_JMP | BPF_JGE | BPF_K, 0, 1, X32_CALLS), stop]);
    for &call in DENIED {
        program.extend([step(equal, 0, 1, call as u32), refuse(libc::EPERM)]);
    }
    // clone3 hides its flags behind a pointer. The C library then falls back to clone.
    program.extend([
        step(equal, 0, 1, libc::SYS_clone3 as u32),
        refuse(libc::ENOSYS),
        step(equal, 0, 3, libc::SYS_clone as u32),
        load(std::mem::offset_of!(seccomp_data, args)),
        step(BPF_JMP | BPF_JSET | BPF_K, 1, 0, libc::CLONE_THREAD as u32),
        refuse(libc::EPERM),
        step(BPF_RET | BPF_K, 0, 0, libc::SECCOMP_RET_ALLOW),
    ]);
    program
}

#[repr(C)]
struct Ruleset {
    files: u64,
    network: u64,
    scopes: u64,
}

fn landlock() -> io::Result<()> {
    // SAFETY: A null attribute of size zero with this flag only asks for the version.
    let version = done(unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            null::<Ruleset>(),
            0usize,
            LANDLOCK_VERSION,
        )
    })?;
    let rules = Ruleset {
        files: FILE_RIGHTS
            .iter()
            .filter(|(since, _)| version >= *since)
            .fold(0, |rights, (_, more)| rights | more),
        network: match version {
            ..4 => 0,
            4..10 => 0b11,
            _ => 0b1111,
        },
        scopes: if version >= 6 { 0b11 } else { 0 },
    };
    // SAFETY: The initialised structure is only read, and older kernels accept its zero tail.
    let handle = done(unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            &raw const rules,
            size_of::<Ruleset>(),
            0u32,
        )
    })?;
    // SAFETY: Success returned a new descriptor that nothing else owns.
    let handle = unsafe { OwnedFd::from_raw_fd(handle as i32) };
    let flags = if version >= 8 { LANDLOCK_THREADS } else { 0 };
    // SAFETY: The descriptor is open and the call takes no pointers.
    done(unsafe { libc::syscall(libc::SYS_landlock_restrict_self, handle.as_raw_fd(), flags) })?;
    Ok(())
}

fn statistics() -> Option<&'static File> {
    static FILE: OnceLock<Option<File>> = OnceLock::new();
    FILE.get_or_init(|| File::open("/proc/self/statm").ok())
        .as_ref()
}

/// A checked process looks for leaks when it ends. That needs a second process and ptrace, which a
/// confined one has given up, so it ends just before. Its host and the tests are searched.
#[cfg(sanitizer)]
fn end_unsearched() -> io::Result<()> {
    type End = extern "C" fn(libc::c_int, *mut libc::c_void);
    // SAFETY: glibc declares the function with these types.
    unsafe extern "C" {
        fn on_exit(end: End, value: *mut libc::c_void) -> libc::c_int;
    }
    extern "C" fn end(status: libc::c_int, _: *mut libc::c_void) {
        // SAFETY: The call takes a plain integer and does not return.
        unsafe { libc::_exit(status) }
    }
    // SAFETY: The function lives as long as the process and does not use the null value.
    done(unsafe { on_exit(end, std::ptr::null_mut()) }.into())?;
    Ok(())
}

/// Fails on a kernel without Landlock or seccomp instead of running with fewer limits.
pub(crate) fn confine() -> io::Result<()> {
    #[cfg(sanitizer)]
    end_unsearched()?;
    statistics().ok_or(io::ErrorKind::Unsupported)?;
    limit(libc::RLIMIT_CORE, 0)?;
    // The shadow memory of a sanitizer counts as data and is far larger than any limit.
    if !cfg!(sanitizer) {
        limit(
            libc::RLIMIT_DATA,
            Quota::MemoryBytes.platform_default() + COMMIT_RESERVE,
        )?;
    }
    for option in [(libc::PR_SET_NO_NEW_PRIVS, 1), (libc::PR_SET_DUMPABLE, 0)] {
        // SAFETY: Both options take plain integers.
        done(unsafe { libc::prctl(option.0, option.1 as libc::c_ulong, 0, 0, 0) }.into())?;
    }
    landlock()?;
    let mut steps = filter();
    let program = sock_fprog {
        len: steps.len() as u16,
        filter: steps.as_mut_ptr(),
    };
    // SAFETY: The program and its steps are initialised and outlive the call, which copies them.
    done(unsafe {
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_TSYNC,
            &raw const program,
        )
    })
    .and_then(|thread| match thread {
        0 => Ok(()),
        _ => Err(io::ErrorKind::Unsupported.into()),
    })
}

/// Private data and stacks. A failed read counts as an exhausted quota.
pub(crate) fn memory() -> u64 {
    if cfg!(sanitizer) {
        return 0;
    }
    let read = || -> Option<u64> {
        let mut text = [0; 128];
        let length = statistics()?.read_at(&mut text, 0).ok()?;
        let pages: u64 = std::str::from_utf8(&text[..length])
            .ok()?
            .split_ascii_whitespace()
            .nth(5)?
            .parse()
            .ok()?;
        // SAFETY: The call takes no pointers.
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        pages.checked_mul(u64::try_from(page).ok()?)
    };
    read().unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};

    use super::*;

    const CHILD: &str = "EOC_CONFINED_TEST_PATH";
    const NAME: &str = "sandbox::linux::tests::a_confined_process_cannot_change_a_file_by_path";

    /// The confined part runs in its own process, because the limits cannot be lifted again.
    #[test]
    fn a_confined_process_cannot_change_a_file_by_path() {
        if let Some(path) = std::env::var_os(CHILD) {
            let path = path.into_string().unwrap();
            let name = CString::new(path.as_str()).unwrap();
            // SAFETY: The terminated path outlives each synchronous call.
            let truncate = |size| done(unsafe { libc::truncate(name.as_ptr(), size) }.into());
            let mode = |bits| fs::set_permissions(&path, Permissions::from_mode(bits));
            truncate(6).unwrap();
            mode(0o600).unwrap();
            confine().unwrap();
            for error in [
                truncate(0).unwrap_err(),
                mode(0o644).unwrap_err(),
                fs::read(&path).unwrap_err(),
                fs::rename(&path, format!("{path}-moved")).unwrap_err(),
                fs::hard_link(&path, format!("{path}-linked")).unwrap_err(),
            ] {
                assert!(matches!(
                    error.raw_os_error(),
                    Some(libc::EPERM | libc::EACCES)
                ));
            }
            return;
        }
        let path = std::env::temp_dir().join(format!("eoc-confined-{}", std::process::id()));
        fs::write(&path, b"foreign").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1"])
            .env(CHILD, &path)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&output.stdout);
        let errors = String::from_utf8_lossy(&output.stderr);
        let passed = output.status.success() && log.contains("1 passed");
        assert!(passed, "{:?} {log} {errors}", output.status);
        assert_eq!(fs::read(&path).unwrap(), b"foreig");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_file(path).unwrap();
    }
}
