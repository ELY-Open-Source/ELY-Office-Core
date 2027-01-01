//! A worker that is being ended while a document is recovered in it.

use super::*;

/// On Windows a process refuses files and closes its pipe before it counts as ended. Such a refusal
/// must not pass for a failed recovery, which would leave the document on nobody's list.
///
/// Whether a round meets the refusal is chance. `refused_by_a_worker_that_is_not_gone` forces it.
#[test]
fn a_document_whose_recovery_meets_a_dying_worker_is_recovered_again() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    let busy = AtomicBool::new(true);
    let (mut refused, mut recovered) = (0, 0);
    std::thread::scope(|scope| {
        let cores = std::thread::available_parallelism().unwrap().get();
        for _ in 0..cores.min(8) {
            scope.spawn(|| {
                while busy.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        // A failed check would otherwise leave the other threads running.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for round in 0..200u64 {
                stop_own_child(host.pid().unwrap()).unwrap();
                assert_eq!(host.take_affected().unwrap().len(), 1, "{round}");
                assert_eq!(host.begin_recovery().unwrap(), Some(key), "{round}");
                let pid = host.pid().unwrap();
                let result = std::thread::scope(|scope| {
                    scope.spawn(move || {
                        std::thread::sleep(Duration::from_micros(round % 20 * 50));
                        // The host may already have collected the process.
                        stop_own_child(pid).ok();
                    });
                    host.finish_recovery()
                });
                if result.is_ok() {
                    recovered += 1;
                } else {
                    refused += 1;
                }
                let lost = host.take_affected().unwrap();
                assert_eq!(lost.len(), 1, "{round} {result:?}");
                if host.is_isolated(key).unwrap() {
                    host.retry(key).unwrap();
                }
                // Nothing else is needed to get the document back.
                let again = recover_all(&mut host);
                assert_eq!(again.len(), 1, "{round}");
                assert!(again[0].1.is_ok(), "{round} {again:?}");
            }
        }));
        busy.store(false, Ordering::Relaxed);
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    });
    eprintln!("stage=dying refused={refused} recovered={recovered}");
    assert_eq!(content(&room, &mut host, key), ["1"]);
    host.close(key).unwrap();
    host.shutdown().unwrap();
}

#[cfg(target_os = "linux")]
const INNER: &str = "EOC_CUSTODY_DYING";

/// The sockets of this process and how many descriptors name each of them.
#[cfg(target_os = "linux")]
fn sockets() -> std::collections::BTreeMap<PathBuf, Vec<i32>> {
    let mut found = std::collections::BTreeMap::<_, Vec<_>>::new();
    for entry in fs::read_dir("/proc/self/fd").unwrap() {
        let entry = entry.unwrap();
        // The listing itself is gone by the time it is looked at.
        let Ok(target) = fs::read_link(entry.path()) else {
            continue;
        };
        if target.to_str().is_some_and(|t| t.starts_with("socket:")) {
            let number = entry.file_name().to_str().unwrap().parse().unwrap();
            found.entry(target).or_default().push(number);
        }
    }
    found
}

#[cfg(target_os = "linux")]
#[test]
fn a_recovery_refused_by_a_worker_that_is_not_gone_yet_counts_as_a_loss() {
    // The sockets of other tests must not be mistaken for those of this worker.
    let done = Process::new(std::env::current_exe().unwrap())
        .args(["dying::refused_by_a_worker_that_is_not_gone", "--exact"])
        .args(["--ignored", "--nocapture"])
        .env(INNER, "1")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&done.stdout) + String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
    assert!(
        text.contains("stage=lend_file op=OpenFile kind=BrokenPipe"),
        "{text}"
    );
}

/// A worker that is being ended takes no files and gives no answers, but still exists.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "run in its own process by a_recovery_refused_by_a_worker_that_is_not_gone_yet"]
fn refused_by_a_worker_that_is_not_gone() {
    if std::env::var_os(INNER).is_none() {
        return;
    }
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    stop_own_child(host.pid().unwrap()).unwrap();
    assert_eq!(host.take_affected().unwrap().len(), 1);
    let before = sockets();
    assert_eq!(host.begin_recovery().unwrap(), Some(key));
    let pid = host.pid().unwrap();
    let worker = libc::pid_t::try_from(pid).unwrap();
    // SAFETY: The test owns this running child, and the signal has no pointer argument.
    assert_eq!(unsafe { libc::kill(worker, libc::SIGSTOP) }, 0);
    // Its threads go on for a moment and could still answer, which a process that is ending cannot.
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    let flags = libc::WSTOPPED | libc::WNOWAIT;
    // SAFETY: The child is not collected here, and the aligned output is exclusive until the call returns.
    let stopped = unsafe { libc::waitid(libc::P_PID, pid, info.as_mut_ptr(), flags) };
    assert_eq!(stopped, 0);
    let mut closed = 0;
    for (socket, numbers) in sockets() {
        // The link is held by its reader and its writer too. Files and new links have one holder each.
        if let [number] = numbers[..]
            && !before.contains_key(&socket)
        {
            // SAFETY: The descriptor is open and stays so, and the call has no pointer argument.
            assert_eq!(unsafe { libc::shutdown(number, libc::SHUT_RDWR) }, 0);
            closed += 1;
        }
    }
    assert!(closed > 0);
    let result = std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(Duration::from_millis(500));
            // The host may have ended the process itself.
            stop_own_child(pid).ok();
        });
        host.finish_recovery()
    });
    assert!(result.is_err());
    let lost = host.take_affected().unwrap();
    assert_eq!(lost.len(), 1, "{result:?}");
    let again = recover_all(&mut host);
    assert_eq!(again.len(), 1);
    assert!(again[0].1.is_ok(), "{again:?}");
    assert_eq!(content(&room, &mut host, key), ["1"]);
    host.close(key).unwrap();
    host.shutdown().unwrap();
}
