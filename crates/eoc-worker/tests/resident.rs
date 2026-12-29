use std::path::Path;
use std::sync::{Barrier, mpsc};
use std::thread;
use std::time::Duration;

use eoc_worker::{
    DocumentApp::{self, Doc, Show, Table},
    Error, Handshake, IdlePool, IdleStart, Reclaim, Start, Worker, local_handshake,
};

const GIB: u64 = 1 << 30;

fn program() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_eoc-worker"))
}

fn ready(pool: &IdlePool, app: DocumentApp) -> Result<u32, Error> {
    let offer = local_handshake();
    let scheduled = pool.login(app, offer)?.unwrap();
    assert_eq!(pool.ready_pid(app)?, None);
    assert!(pool.login(app, offer)?.is_none());
    let pid = scheduled.run()?.unwrap();
    assert_eq!(pool.ready_pid(app)?, Some(pid));
    assert!(pool.login(app, offer)?.is_none());
    Ok(pid)
}

#[test]
fn memory_boundaries_only_keep_an_installed_recent_app() -> Result<(), Error> {
    let offer = local_handshake();
    for (bytes, recent) in [
        (4 * GIB - 1, Some(Doc)),
        (4 * GIB, None),
        (8 * GIB, Some(Show)),
    ] {
        let pool = IdlePool::new(program(), bytes, &[Doc, Table], recent)?;
        for app in [Doc, Table, Show] {
            assert!(pool.login(app, offer)?.is_none());
            assert_eq!(pool.ready_pid(app)?, None);
        }
        if bytes < 4 * GIB {
            let mut active = pool.open(Doc, offer)?;
            assert!(active.timings().takeover.is_none());
            assert!(pool.first_screen(&mut active)?.is_none());
            active.shutdown()?;
        }
    }

    let pool = IdlePool::new(program(), 4 * GIB, &[Doc, Table], Some(Doc))?;
    let recent = ready(&pool, Doc)?;
    assert!(pool.login(Table, offer)?.is_none());
    assert!(matches!(pool.open(Show, offer), Err(Error::InvalidHandle)));
    assert_eq!(pool.ready_pid(Doc)?, Some(recent));
    let mut active = pool.open(Table, offer)?;
    assert!(active.timings().takeover.is_none());
    assert_eq!(pool.ready_pid(Doc)?, None);
    assert!(pool.login(Doc, offer)?.is_none());
    assert_eq!(pool.ready_pid(Table)?, None);
    let refill = pool.first_screen(&mut active)?.unwrap();
    let pid = refill.run()?.unwrap();
    assert_eq!(pool.ready_pid(Table)?, Some(pid));
    active.shutdown()?;
    assert_eq!(pool.ready_pid(Table)?, Some(pid));
    pool.reclaim(Reclaim::Logout)
}

#[test]
fn open_finishes_while_login_is_held_and_logout_cancels_it() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 8 * GIB, &[Doc, Table], Some(Doc))?;
    assert!(pool.login(Table, offer)?.is_none());
    let held = pool.login(Doc, offer)?.unwrap();
    let (tx, rx) = mpsc::channel();
    let mut active = thread::scope(|scope| {
        scope.spawn(|| assert!(tx.send(pool.open(Doc, offer)).is_ok()));
        let opened = rx.recv_timeout(Duration::from_secs(30));
        pool.reclaim(Reclaim::Logout)?;
        assert_eq!(held.run()?, None);
        opened.unwrap()
    })?;
    assert!(active.timings().takeover.is_none());
    assert_eq!(pool.ready_pid(Doc)?, None);
    assert!(pool.login(Doc, offer)?.is_none());
    assert!(matches!(pool.open(Doc, offer), Err(Error::InvalidHandle)));
    let session = active.open_session()?;
    active.new_document(session)?;
    active.shutdown()
}

fn concurrent_first_screens(
    pool: &IdlePool,
    a: &mut Worker,
    b: &mut Worker,
) -> Result<IdleStart, Error> {
    let gate = Barrier::new(2);
    let (first, second) = thread::scope(|scope| {
        let first = scope.spawn(|| {
            gate.wait();
            pool.first_screen(a)
        });
        gate.wait();
        let second = pool.first_screen(b);
        (first.join().unwrap(), second)
    });
    Ok(first?.xor(second?).unwrap())
}

#[test]
fn parallel_opens_take_one_idle_and_schedule_only_one_clean_successor() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 8 * GIB + 1, &[Doc], None)?;
    let idle = ready(&pool, Doc)?;
    let gate = Barrier::new(2);
    let open = || {
        gate.wait();
        pool.open(Doc, offer)
    };
    let (a, b) = thread::scope(|scope| {
        let a = scope.spawn(open);
        let b = open();
        (a.join().unwrap(), b)
    });
    let (mut a, mut b) = (a?, b?);
    assert_ne!(a.pid(), b.pid());
    if a.timings().takeover.is_none() {
        std::mem::swap(&mut a, &mut b);
    }
    assert_eq!(a.pid(), idle);
    assert!(a.timings().takeover.is_some());
    assert!(a.timings().replenishment.is_none());
    assert!(b.timings().takeover.is_none());
    assert_eq!(pool.ready_pid(Doc)?, None);
    let old_session = a.open_session()?;
    let old_doc = a.new_document(old_session)?;
    let foreign = IdlePool::new(program(), 9 * GIB, &[Doc], None)?;
    assert!(matches!(
        foreign.first_screen(&mut a),
        Err(Error::InvalidHandle)
    ));
    let refill = concurrent_first_screens(&pool, &mut a, &mut b)?;
    assert_eq!(pool.ready_pid(Doc)?, None);
    let replacement = refill.run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(replacement));
    let mut successor = pool.open(Doc, offer)?;
    assert_eq!(successor.pid(), replacement);
    assert!(successor.timings().takeover.is_some());
    assert!(successor.timings().replenishment.is_some());
    assert!(pool.first_screen(&mut a)?.is_none());
    assert!(pool.first_screen(&mut b)?.is_none());
    assert_eq!(pool.ready_pid(Doc)?, None);
    a.shutdown()?;
    let own = successor.open_session()?;
    assert!(own != old_session);
    assert!(matches!(
        successor.new_document(old_session),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        successor.close_document(own, old_doc),
        Err(Error::InvalidHandle)
    ));
    let document = successor.new_document(own)?;
    b.shutdown()?;
    successor.close_document(own, document)?;
    successor.close_session(own)?;
    successor.shutdown()
}

#[test]
fn a_different_offer_requires_a_fresh_handshake() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 9 * GIB, &[Doc], None)?;
    let mut reduced = offer;
    reduced.features &= !Handshake::BLANK_DOCUMENTS;
    let pid = pool.login(Doc, reduced)?.unwrap().run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(pid));
    let mut worker = pool.open(Doc, offer)?;
    assert!(worker.timings().takeover.is_none());
    assert_eq!(worker.handshake(), offer);
    let session = worker.open_session()?;
    worker.new_document(session)?;
    let pid = pool.first_screen(&mut worker)?.unwrap().run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(pid));
    let mut stale = offer;
    stale.build ^= 1 << 63;
    assert!(matches!(
        pool.open(Doc, stale),
        Err(Error::VersionMismatch { expected, actual }) if expected == stale && actual == offer
    ));
    assert_eq!(pool.ready_pid(Doc)?, None);
    worker.close_session(session)?;
    worker.shutdown()
}

#[test]
fn reclaim_is_scoped_and_late_jobs_cannot_displace_new_ones() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 8 * GIB + 1, &[Doc, Table, Show], None)?;
    let mut independent = Worker::start(program(), Start::OnDemand, offer)?;
    let standalone = independent.open_session()?;
    assert!(matches!(
        pool.first_screen(&mut independent),
        Err(Error::InvalidHandle)
    ));
    let doc = ready(&pool, Doc)?;
    let table = ready(&pool, Table)?;
    assert_ne!(doc, table);
    let delayed = pool.login(Show, offer)?.unwrap();
    pool.reclaim(Reclaim::Upgrade(Doc))?;
    assert_eq!(pool.ready_pid(Doc)?, None);
    assert_eq!(pool.ready_pid(Table)?, Some(table));
    assert!(pool.login(Doc, offer)?.is_none());
    assert!(matches!(pool.open(Doc, offer), Err(Error::InvalidHandle)));
    pool.reclaim(Reclaim::Uninstall(Table))?;
    assert_eq!(pool.ready_pid(Table)?, None);
    assert!(pool.login(Table, offer)?.is_none());
    assert!(matches!(pool.open(Table, offer), Err(Error::InvalidHandle)));
    assert_eq!(pool.ready_pid(Doc)?, None);
    pool.reclaim(Reclaim::MemoryPressure)?;
    assert_eq!(pool.ready_pid(Doc)?, None);
    assert!(pool.login(Show, offer)?.is_none());
    let mut cold = pool.open(Show, offer)?;
    assert!(cold.timings().takeover.is_none());
    assert!(pool.first_screen(&mut cold)?.is_none());
    cold.shutdown()?;
    pool.clear_pressure()?;
    let current = pool.login(Show, offer)?.unwrap();
    assert_eq!(delayed.run()?, None);
    assert_eq!(pool.ready_pid(Show)?, None);
    let show = current.run()?.unwrap();
    assert_eq!(pool.ready_pid(Show)?, Some(show));
    pool.reclaim(Reclaim::Logout)?;
    assert_eq!(pool.ready_pid(Show)?, None);
    independent.new_document(standalone)?;
    independent.shutdown()
}

#[test]
fn first_screen_can_replenish_while_a_login_task_is_still_queued() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 8 * GIB, &[Doc], Some(Doc))?;
    drop(pool.login(Doc, offer)?.unwrap());
    let queued = pool.login(Doc, offer)?.unwrap();
    let mut active = pool.open(Doc, offer)?;
    assert!(active.timings().takeover.is_none());
    let refill = pool.first_screen(&mut active)?.unwrap();
    assert_eq!(queued.run()?, None);
    assert_eq!(pool.ready_pid(Doc)?, None);
    let pid = refill.run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(pid));
    assert!(pool.first_screen(&mut active)?.is_none());
    active.shutdown()?;
    pool.reclaim(Reclaim::Logout)
}

#[cfg(unix)]
fn stop_own_child(pid: u32) -> std::io::Result<()> {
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
fn stop_own_child(pid: u32) -> std::io::Result<()> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{WAIT_FAILED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };

    // SAFETY: This test retains the child in its pool, takes sole ownership of a second non-null handle and uses it synchronously on this thread.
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

#[test]
fn first_screen_replaces_a_login_worker_that_exited_without_a_pid_query() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 9 * GIB, &[Doc], None)?;
    let login = pool.login(Doc, offer)?.unwrap();
    let mut active = pool.open(Doc, offer)?;
    let pid = login.run()?.unwrap();
    stop_own_child(pid)?;
    let refill = pool.first_screen(&mut active)?.unwrap();
    assert!(pool.first_screen(&mut active)?.is_none());
    assert_eq!(pool.ready_pid(Doc)?, None);
    let replacement = refill.run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(replacement));
    let adopted = pool.open(Doc, offer)?;
    assert_eq!(adopted.pid(), replacement);
    assert!(adopted.timings().takeover.is_some());
    assert!(adopted.timings().replenishment.is_some());
    assert!(pool.first_screen(&mut active)?.is_none());
    adopted.shutdown()?;
    active.shutdown()?;
    pool.reclaim(Reclaim::Logout)
}

#[test]
fn first_screens_keep_a_live_login_and_replace_a_dead_refill_only_once() -> Result<(), Error> {
    let offer = local_handshake();
    let pool = IdlePool::new(program(), 8 * GIB, &[Doc], Some(Doc))?;
    let login = pool.login(Doc, offer)?.unwrap();
    let mut first = pool.open(Doc, offer)?;
    let mut a = pool.open(Doc, offer)?;
    let mut b = pool.open(Doc, offer)?;
    let pid = login.run()?.unwrap();
    assert!(pool.first_screen(&mut first)?.is_none());
    assert_eq!(pool.ready_pid(Doc)?, Some(pid));
    let mut adopted = pool.open(Doc, offer)?;
    assert_eq!(adopted.pid(), pid);
    let refill = pool.first_screen(&mut adopted)?.unwrap().run()?.unwrap();
    stop_own_child(refill)?;
    let task = concurrent_first_screens(&pool, &mut a, &mut b)?;
    assert_eq!(pool.ready_pid(Doc)?, None);
    let replacement = task.run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(replacement));
    for mut worker in [first, a, b, adopted] {
        assert!(pool.first_screen(&mut worker)?.is_none());
        worker.shutdown()?;
    }
    pool.reclaim(Reclaim::Logout)
}

#[test]
fn an_idle_process_that_exited_after_self_check_is_never_adopted() -> Result<(), Error> {
    let pool = IdlePool::new(program(), 9 * GIB, &[Doc], None)?;
    let pid = ready(&pool, Doc)?;
    stop_own_child(pid)?;
    let mut cold = pool.open(Doc, local_handshake())?;
    assert!(cold.timings().takeover.is_none());
    let session = cold.open_session()?;
    cold.new_document(session)?;
    let replacement = pool.first_screen(&mut cold)?.unwrap().run()?.unwrap();
    assert_eq!(pool.ready_pid(Doc)?, Some(replacement));
    cold.shutdown()?;
    stop_own_child(replacement)?;
    assert_eq!(pool.ready_pid(Doc)?, None);
    pool.reclaim(Reclaim::Logout)
}
