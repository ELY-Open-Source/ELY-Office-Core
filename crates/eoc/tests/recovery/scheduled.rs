use std::fs::{self, File};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::thread;

use eoc::model::ModelError;
use eoc::model::tasks::{self, Cancellation, mark_interface_thread};
use eoc::storage::{CommitError, Purpose, Storage, Target, TargetError, Write};
use eoc::{
    Conformance, Engine, FileError, FileFormat, Limits as EngineLimits, OpenOptions, Queue,
    SaveTarget, Source, TaskError,
};

use super::common::*;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);

fn engine(limit: usize) -> Engine {
    Engine::new(EngineLimits {
        parallelism: NonZeroUsize::new(limit).unwrap(),
        ..EngineLimits::default()
    })
    .unwrap()
}

#[test]
fn recovery_points_share_the_engine_limit_and_rebuild_the_same_text() -> Result {
    for limit in [1, 3] {
        let folder = Folder::new();
        let store = folder.store();
        let engine = engine(limit);
        let mut session = engine.session();
        let mut logs = Vec::new();
        let mut tasks = Vec::new();
        for text in ["one", "two", "three"] {
            let id = session.create(DOCX)?;
            let snapshot = set_text(&session, id, text)?;
            let log = Arc::new(start(&session, id, &store)?);
            let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
            let clocks = (|| 0, || 1);
            let task = engine.write_recovery(Queue::Standard, log.clone(), capture, DUE, clocks);
            tasks.push(task.unwrap());
            logs.push((log, text));
            // The accepted point is written although its document is closed.
            session.close(id)?;
        }
        for task in tasks {
            task.wait_finished().unwrap();
            let progress = task.status().progress;
            assert_eq!(Some(progress.done), progress.total);
            assert_eq!(task.wait().unwrap().point.sequence, 1);
        }
        for (log, text) in logs {
            log.release()?;
            assert_eq!(rebuilt(&store, log.branch())?, text);
        }
        assert!(engine.scheduler().stats().peak <= limit);
    }
    Ok(())
}

#[test]
fn a_reader_of_a_busy_log_leaves_the_only_slot_to_the_writer() -> Result {
    let folder = Folder::new();
    let engine = engine(1);
    let mut session = engine.session();
    let id = session.create(DOCX)?;
    let snapshot = set_text(&session, id, "text")?;
    let log = Arc::new(start(&session, id, &folder.store())?);
    let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
    let (entered, writing) = channel();
    let (open, gate) = channel::<()>();
    let first = AtomicBool::new(true);
    // The log is locked here, and waiting on the gate gives up the slot.
    let monotonic = move || {
        if first.swap(false, Ordering::SeqCst) {
            entered.send(()).unwrap();
            tasks::blocking(|| gate.recv().unwrap()).unwrap();
        }
        0
    };
    let write = engine
        .write_recovery(
            Queue::Standard,
            log.clone(),
            capture,
            DUE,
            (monotonic, || 1),
        )
        .unwrap();
    writing.recv().unwrap();
    let shared = log.clone();
    let reader = engine
        .submit(Queue::Standard, move |_| {
            shared.last_point().map_err(TaskError::Failed)
        })
        .unwrap();
    while reader.timeline().blocked.is_none() {
        thread::yield_now();
    }
    open.send(()).unwrap();
    let written = write.wait().unwrap();
    let (point, version) = reader.wait().unwrap().unwrap();
    assert_eq!((point, version), (written.point, snapshot.version()));
    assert_eq!(engine.scheduler().stats().peak, 1);
    log.release()
}

#[test]
fn a_cancelled_point_leaves_no_file_and_the_next_one_succeeds() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let engine = engine(1);
    let mut session = engine.session();
    let id = session.create(DOCX)?;
    let snapshot = set_text(&session, id, "text")?;
    let log = Arc::new(start(&session, id, &store)?);
    let capture = || session.capture_recovery(&log, &snapshot, None);
    let (entered, writing) = channel();
    let (open, gate) = channel::<()>();
    let wall = move || {
        entered.send(()).unwrap();
        gate.recv().unwrap();
        1
    };
    let task = engine
        .write_recovery(
            Queue::Standard,
            log.clone(),
            capture()?.unwrap(),
            DUE,
            (|| 0, wall),
        )
        .unwrap();
    writing.recv().unwrap();
    assert_eq!(task.cancel(), Cancellation::Requested);
    open.send(()).unwrap();
    assert_eq!(task.wait(), Err(TaskError::Cancelled));
    let directory = folder.branch(log.branch());
    for kind in ["point", "pack", "tmp"] {
        assert!(parts(&directory, kind).is_empty(), "{kind}");
    }
    let clocks = (|| 0, || 1);
    let retry = engine
        .write_recovery(
            Queue::Standard,
            log.clone(),
            capture()?.unwrap(),
            DUE,
            clocks,
        )
        .unwrap();
    assert_eq!(retry.wait().unwrap().point.sequence, 1);
    log.release()?;
    assert_eq!(rebuilt(&store, log.branch())?, "text");
    Ok(())
}

#[test]
fn a_save_runs_through_the_engine_after_its_document_is_closed() -> Result {
    let folder = Folder::new();
    let storage = Arc::new(Storage::open(&folder.0.join("records")).unwrap());
    let path = folder.0.join("report.docx");
    let engine = engine(1);
    let mut session = engine.session();
    let id = session.create(DOCX)?;
    let snapshot = set_text(&session, id, "saved")?;
    let target = Target::new_file(&path).unwrap();
    let write = session
        .plan_write(&snapshot, Purpose::Copy, target)
        .unwrap()
        .unwrap();
    let (entered, running) = channel();
    let (open, gate) = channel::<()>();
    // The only compute slot stays busy, so the commit has to finish on an I/O slot.
    let busy = engine
        .submit::<(), ()>(Queue::Interactive, move |_| {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            Ok(())
        })
        .unwrap();
    running.recv().unwrap();
    let commit = engine
        .commit_write(Queue::Standard, storage.clone(), write)
        .unwrap();
    session.close(id)?;
    let receipt = commit.wait().unwrap();
    open.send(()).unwrap();
    busy.wait().unwrap();
    assert_eq!(receipt.version(), snapshot.version());
    let copy = session.open_bytes(&fs::read(&path).unwrap())?;
    assert_eq!(text(&session, copy)?, "saved");
    Ok(())
}

#[test]
fn the_interface_thread_attaches_files_but_never_waits_for_the_disk() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let storage = Storage::open(&folder.0.join("records")).unwrap();
    let path = folder.0.join("report.docx");
    let engine = engine(1);
    let mut session = engine.session();
    let id = session.create(DOCX)?;
    let snapshot = set_text(&session, id, "text")?;
    fs::write(&path, session.encode(&snapshot, SaveTarget::NewFile)?).unwrap();
    let log = start(&session, id, &store)?;
    point(&session, &log)?;
    let target = Target::existing(&path).unwrap();
    let write = Write::copy(&snapshot, b"new".to_vec(), target).unwrap();
    let operation = write.operation();
    let before = fs::read(&path).unwrap();
    let file = File::open(&path).unwrap();
    let open = engine
        .open_file(
            Queue::Standard,
            file.try_clone().unwrap(),
            OpenOptions::default(),
        )
        .unwrap();
    let opened = open.wait().unwrap();
    thread::scope(|scope| {
        let check = scope.spawn(|| {
            mark_interface_thread();
            let refused = ModelError::Task(tasks::Error::InterfaceThread);
            let mut own = engine.session();
            let source = Source {
                file: &file,
                credential: None,
            };
            let id = own.attach_opened(opened, Some(source)).unwrap();
            assert!(own.document_info(id).unwrap().has_source);
            own.close(id).unwrap();

            let busy = std::io::ErrorKind::WouldBlock;
            assert_eq!(Target::existing(&path).err(), Some(TargetError::Io(busy)));
            assert!(matches!(
                storage.commit(write, &NEVER),
                Err(CommitError::Refused(error)) if error == refused
            ));
            assert_eq!(storage.query(operation).unwrap_err().kind(), busy);
            assert_eq!(store.branches().unwrap_err().kind(), busy);
            let refused = Some(eoc::recovery::Error::File(FileError::Model(refused)));
            assert_eq!(inspect(&store, log.branch()).err(), refused);
            assert_eq!(log.discard().err(), refused);
            assert!(log.last_point().unwrap().is_some());
        });
        check.join().unwrap();
    });
    assert_eq!(fs::read(&path).unwrap(), before);
    assert!(storage.query(operation).unwrap().is_none());
    // A refused end does not stop the log.
    set_text(&session, id, "later")?;
    assert_eq!(point(&session, &log)?.point.sequence, 2);
    log.release()
}
