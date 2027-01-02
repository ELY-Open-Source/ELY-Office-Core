//! Saving, autosave and recovery of documents that live in a worker, with real process losses.

#[path = "custody/blame.rs"]
mod blame;
mod common;
#[cfg(target_os = "linux")]
#[path = "custody/disks.rs"]
mod disks;
#[path = "custody/dying.rs"]
mod dying;
#[path = "custody/requests.rs"]
mod requests;
#[path = "custody/resume.rs"]
mod resume;
#[allow(dead_code)]
#[path = "../../eoc/tests/robust/rng.rs"]
mod rng;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use common::stop_own_child;
use eoc::desk::{Answer, Basis, Command, Operation, Query, Question, Request};
use eoc::model::{CellAddress, CellValue, Object};
use eoc::recovery::{Limits, Reason, Uncovered, Verdict};
use eoc::storage::{CommitError, Purpose, SaveError, Target};
use eoc::{
    Autosave, AutosaveAction, Conformance, Credential, EditTarget, FileFormat, FilePhase,
    RecoveryOutcome, SaveTarget, Session,
};
use eoc_worker::{
    Clocks, Custody, DocumentApp, Error, FileOpened, IdlePool, Instance, KeepError, KeptEvent,
    Reclaim, Restored, SessionKey, Settlement,
};
use resume::{PASSWORD, SECRET_TEXT, password};

const DOC: DocumentApp = DocumentApp::Doc;
const APPS: [DocumentApp; 3] = [DOC, DocumentApp::Table, DocumentApp::Show];
const ROOM: &str = "EOC_CUSTODY_ROOM";
const STAGE: &str = "EOC_CUSTODY_STAGE";
static NEVER: AtomicBool = AtomicBool::new(false);

struct Room {
    root: PathBuf,
    keep: bool,
    app: DocumentApp,
    pool: IdlePool,
    clock: Arc<AtomicU64>,
}

impl Room {
    fn at(root: PathBuf, keep: bool) -> Self {
        fs::create_dir_all(root.join("files")).unwrap();
        let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
        Self {
            root,
            keep,
            app: DOC,
            pool: IdlePool::new(program, 0, &APPS, None).unwrap(),
            clock: Arc::default(),
        }
    }

    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let name = format!(
            "custody-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.tools/tmp");
        Self::at(root.join(name), false)
    }

    fn custody(&self) -> Custody {
        let points = self.root.join("points");
        Custody::open(&self.root.join("records"), &points, Limits::default()).unwrap()
    }

    fn host(&self) -> Instance<'_> {
        Instance::start(&self.pool, self.app, self.custody()).unwrap()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join("files").join(name)
    }

    fn document(&self, name: &str, lines: &[&str]) -> PathBuf {
        let path = self.file(name);
        fs::write(&path, package(lines)).unwrap();
        path
    }

    /// Records of commits nobody has acknowledged.
    fn records(&self) -> usize {
        fs::read_dir(self.root.join("records"))
            .unwrap()
            .filter(|e| {
                let path = e.as_ref().unwrap().path();
                path.extension().is_some_and(|e| e == "eoc-commit")
            })
            .count()
    }

    fn clocks(&self) -> Clocks {
        let (now, wall) = (Arc::clone(&self.clock), Arc::clone(&self.clock));
        Clocks {
            monotonic_ms: Arc::new(move || now.load(Ordering::Relaxed)),
            wall_ms: Arc::new(move || 1_800_000_000_000 + wall.load(Ordering::Relaxed)),
        }
    }

    fn now(&self) -> u64 {
        self.clock.load(Ordering::Relaxed)
    }

    /// Start what is due and wait until it has ended.
    fn poll(&self, host: &mut Instance<'_>, at_ms: u64) -> Vec<(SessionKey, KeptEvent)> {
        self.clock.store(at_ms, Ordering::Relaxed);
        let mut events = host.poll(&self.clocks()).unwrap();
        events.extend(host.finish_work(&self.clocks()).unwrap());
        events
    }

    /// Write a point of everything that is not saved.
    fn points(&self, host: &mut Instance<'_>) -> usize {
        let events = self.poll(host, self.now());
        assert!(events.is_empty(), "{events:?}");
        let events = self.poll(host, self.now() + Autosave::RECOVERY_INTERVAL_MS);
        for (_, event) in &events {
            assert!(matches!(event, KeptEvent::Point(Ok(_))), "{event:?}");
        }
        events.len()
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        self.pool.reclaim(Reclaim::Logout).unwrap();
        if !self.keep
            && let Err(error) = fs::remove_dir_all(&self.root)
        {
            eprintln!("stage=test_cleanup error={error:?}");
        }
    }
}

/// A text document with one paragraph for each line.
fn package(lines: &[&str]) -> Vec<u8> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Docx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let blank = document.snapshot().unwrap();
    let first = blank.model().order()[0];
    let made = document.edit(blank.version(), |tx| {
        tx.replace(first, Object::Paragraph(lines[0].into()))?;
        for line in &lines[1..] {
            tx.insert(Object::Paragraph((*line).into()))?;
        }
        Ok(())
    });
    session.encode(&made.unwrap(), SaveTarget::NewFile).unwrap()
}

fn lines(data: &[u8]) -> Vec<String> {
    let mut session = Session::default();
    let id = session.open_bytes(data).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let model = snapshot.model();
    let objects = model.order().iter().map(|&id| model.object(id).unwrap());
    objects
        .map(|object| match object {
            Object::Paragraph(text) => text.clone(),
            other => panic!("{other:?}"),
        })
        .collect()
}

fn on_disk(path: &Path) -> Vec<String> {
    lines(&fs::read(path).unwrap())
}

fn change(
    host: &mut Instance<'_>,
    key: SessionKey,
    operation: Operation,
) -> Result<u64, KeepError> {
    let request = Request {
        basis: Basis::revision(host.revision(key)?),
        view: None,
        command: Command::Transaction(vec![operation]),
    };
    Ok(host.apply(key, &request)?.version.revision)
}

fn ask(host: &mut Instance<'_>, key: SessionKey, query: Query) -> Answer {
    let basis = Basis::revision(host.revision(key).unwrap());
    host.ask(key, &Question { basis, query }).unwrap()
}

fn try_insert(host: &mut Instance<'_>, key: SessionKey, text: &str) -> Result<u64, KeepError> {
    let text = text.into();
    change(host, key, Operation::InsertParagraph { before: None, text })
}

/// Add a paragraph at the end.
fn insert(host: &mut Instance<'_>, key: SessionKey, text: &str) -> u64 {
    try_insert(host, key, text).unwrap()
}

/// The content of a document as the worker holds it, without touching its file or its state.
fn content(room: &Room, host: &mut Instance<'_>, key: SessionKey) -> Vec<String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = format!("copy-{}.docx", NEXT.fetch_add(1, Ordering::Relaxed));
    let path = room.file(&name);
    let write = host
        .prepare_save(key, Purpose::Copy, Target::new_file(&path).unwrap())
        .unwrap()
        .unwrap();
    let storage = room.custody().storage;
    let receipt = storage.commit(write, &NEVER).unwrap();
    storage.acknowledge(receipt.operation()).unwrap();
    let found = on_disk(&path);
    fs::remove_file(path).unwrap();
    found
}

fn recover_all(host: &mut Instance<'_>) -> Vec<(SessionKey, Result<u64, Error>)> {
    let mut found = Vec::new();
    while let Some(key) = host.begin_recovery().unwrap() {
        found.push((key, host.finish_recovery()));
    }
    found
}

fn new(opened: FileOpened) -> SessionKey {
    match opened {
        FileOpened::New(key) => key,
        FileOpened::Existing(key) => panic!("already open as {key:?}"),
    }
}

#[test]
fn a_document_in_a_worker_is_saved_once_and_its_file_opens_once() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    let again = room.file("../files/report.docx");
    assert_eq!(
        host.open_file(&again, 0).unwrap(),
        FileOpened::Existing(key)
    );
    let unchanged = fs::metadata(&path).unwrap().modified().unwrap();
    host.save(key).unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), unchanged);

    insert(&mut host, key, "2");
    let state = host.file_state(key).unwrap();
    assert!(state.is_modified());
    let unsaved = host.close(key).map_err(Error::from);
    assert!(matches!(unsaved, Err(Error::Conflict)));
    let saved = host.save(key).unwrap();
    assert_eq!((saved.revision, saved.modified), (1, false));
    assert_eq!(on_disk(&path), ["1", "2"]);
    assert_eq!(room.records(), 0);
    assert_eq!(host.open_operation(key).unwrap(), None);
    // The file behind the document is the new one, so the next save is not a conflict.
    insert(&mut host, key, "3");
    host.save(key).unwrap();
    assert_eq!(on_disk(&path), ["1", "2", "3"]);
    assert_eq!(host.open_file(&path, 0).unwrap(), FileOpened::Existing(key));
    host.close(key).unwrap();
    assert!(room.custody().store.branches().unwrap().is_empty());
    new(host.open_file(&path, 0).unwrap());
    host.shutdown().unwrap();
}

#[test]
fn due_points_are_written_for_every_open_document_within_twelve_seconds() {
    let room = Room::new();
    let mut host = room.host();
    let keys: Vec<_> = (0..8)
        .map(|n| {
            let path = room.document(&format!("{n}.docx"), &["1"]);
            new(host.open_file(&path, 0).unwrap())
        })
        .collect();
    let idle = keys[7];
    for (n, &key) in keys[..7].iter().enumerate() {
        insert(&mut host, key, "2");
        let at = 1_000 + 100 * n as u64;
        assert!(room.poll(&mut host, at).is_empty());
    }
    assert_eq!(host.next_due_ms(), Some(11_000));
    for (round, at) in [(1, 11_700), (2, 23_000), (3, 34_000)] {
        let events = room.poll(&mut host, at);
        assert_eq!(events.len(), 7, "{events:?}");
        for (key, event) in events {
            assert_ne!(key, idle);
            let KeptEvent::Point(Ok(written)) = event else {
                panic!("{event:?}");
            };
            assert_eq!(written.point.sequence, round);
            assert!(written.exposure_ms() <= 12_000, "{written:?}");
            if round > 1 {
                // Only the changed text travels and is stored again.
                assert!(written.reused_blocks > written.new_blocks, "{written:?}");
            }
        }
        for &key in &keys[..7] {
            insert(&mut host, key, "3");
        }
        assert!(room.poll(&mut host, at + 100).is_empty());
    }
    // A save covers the edits, so no further point is due.
    for &key in &keys[..7] {
        host.save(key).unwrap();
    }
    assert!(room.poll(&mut host, 60_000).is_empty());
    host.shutdown().unwrap();
}

#[test]
fn a_point_on_demand_is_written_or_its_absence_is_reported() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    insert(&mut host, key, "2");
    host.write_point(key, &room.clocks()).unwrap();
    let status = host.autosave(key).unwrap().status();
    let written = status.last_recovery.unwrap();
    assert_eq!((written.version.revision, written.at_ms), (1, 0));
    assert_eq!(status.unprotected_since, None);
    // The point holds the content already, and the next edit waits for its interval again.
    host.write_point(key, &room.clocks()).unwrap();
    assert_eq!(
        host.autosave(key).unwrap().status().last_recovery,
        Some(written)
    );
    insert(&mut host, key, "3");
    assert!(room.poll(&mut host, 100).is_empty());

    // Without protected storage nothing can be written.
    let state = host.file_state(key).unwrap();
    let schedule = host.autosave(key).unwrap();
    let actions = schedule.poll(&state, 20_000).unwrap();
    let [AutosaveAction::Start(request)] = actions[..] else {
        panic!("{actions:?}")
    };
    let missing = RecoveryOutcome::Unavailable;
    schedule
        .finish_recovery(request.id, missing, 20_000)
        .unwrap();
    room.clock.store(20_000, Ordering::Relaxed);
    assert!(matches!(
        host.write_point(key, &room.clocks()),
        Err(KeepError::Worker(Error::ProtectionUnavailable))
    ));
    host.autosave(key).unwrap().restore_recovery();
    host.write_point(key, &room.clocks()).unwrap();

    insert(&mut host, key, "4");
    stop_own_child(host.pid().unwrap()).unwrap();
    assert!(matches!(
        host.write_point(key, &room.clocks()),
        Err(KeepError::Worker(Error::InvalidHandle))
    ));
    host.shutdown().unwrap();
}

/// The disk may take its time. The host's thread goes on and so does editing.
#[test]
fn points_and_automatic_saves_are_not_written_on_the_thread_that_polls() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    insert(&mut host, key, "2");
    let caller = std::thread::current().id();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let slow = {
        let gate = Arc::clone(&gate);
        let clocks = room.clocks();
        Clocks {
            wall_ms: Arc::new(move || {
                assert_ne!(std::thread::current().id(), caller);
                let open = gate.0.lock().unwrap();
                drop(gate.1.wait_while(open, |open| !*open).unwrap());
                (clocks.wall_ms)()
            }),
            ..clocks
        }
    };
    assert!(host.poll(&slow).unwrap().is_empty());
    room.clock.store(10_000, Ordering::Relaxed);
    // The log asks for the time before it writes, so this point stands still.
    assert!(host.poll(&slow).unwrap().is_empty());
    insert(&mut host, key, "3");
    assert_eq!(host.next_due_ms(), Some(10_050));
    assert!(host.poll(&slow).unwrap().is_empty());
    let status = host.autosave(key).unwrap().status();
    assert!(status.recovery.is_some());
    assert_eq!(status.waiting.unwrap().version.revision, 2);
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    let events = host.finish_work(&slow).unwrap();
    let [(_, KeptEvent::Point(Ok(written)))] = &events[..] else {
        panic!("{events:?}");
    };
    assert_eq!(written.version.revision, 1);

    // A save the user asks for waits for an automatic one instead of colliding with it.
    let state = host.file_state(key).unwrap();
    host.autosave(key).unwrap().enable(&state, 1_000).unwrap();
    room.clock.store(12_000, Ordering::Relaxed);
    assert!(host.poll(&room.clocks()).unwrap().is_empty());
    insert(&mut host, key, "4");
    let saved = host.save(key).unwrap();
    assert_eq!((saved.revision, saved.modified), (3, false));
    assert_eq!(on_disk(&path), ["1", "2", "3", "4"]);
    let events = host.poll(&room.clocks()).unwrap();
    assert!(
        matches!(&events[..], [(_, KeptEvent::Save(Ok(_)))]),
        "{events:?}"
    );
    assert_eq!(room.records(), 0);
    host.close(key).unwrap();
    host.shutdown().unwrap();
}

#[test]
fn an_automatic_save_through_a_worker_moves_the_save_point() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    let state = host.file_state(key).unwrap();
    host.autosave(key).unwrap().enable(&state, 2_000).unwrap();
    insert(&mut host, key, "2");
    assert!(room.poll(&mut host, 100).is_empty());
    let events = room.poll(&mut host, 2_100);
    assert!(
        matches!(&events[..], [(_, KeptEvent::Save(Ok(saved)))] if !saved.modified),
        "{events:?}"
    );
    assert_eq!(on_disk(&path), ["1", "2"]);
    insert(&mut host, key, "3");
    // A new edit waits for its own interval, however long ago the saved one began.
    assert!(room.poll(&mut host, 3_000).is_empty());
    fs::write(&path, package(&["other"])).unwrap();
    let events = room.poll(&mut host, 5_000);
    assert!(
        matches!(
            &events[..],
            [(
                _,
                KeptEvent::Save(Err(KeepError::Save(SaveError::Conflict(_))))
            )]
        ),
        "{events:?}"
    );
    assert_eq!(on_disk(&path), ["other"]);
    insert(&mut host, key, "4");
    assert!(room.poll(&mut host, 9_000).is_empty());
    let paused = host.autosave(key).unwrap().status().paused;
    assert_eq!(paused, Some(eoc::PauseReason::ExternalChange));
    host.shutdown().unwrap();
}

/// A06. The file is replaced while a save is on its way and editing goes on.
#[test]
fn a06_a_file_replaced_during_a_save_keeps_both_versions() {
    for lost in [false, true] {
        let room = Room::new();
        let path = room.document("shared.docx", &["1"]);
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        let write = host
            .prepare_save(key, Purpose::Save, Target::existing(&path).unwrap())
            .unwrap()
            .unwrap();
        let operation = write.operation();
        assert_eq!(host.open_operation(key).unwrap(), Some(operation));
        insert(&mut host, key, "3");
        let theirs = room.document("theirs.docx", &["theirs"]);
        fs::rename(theirs, &path).unwrap();

        let result = room.custody().storage.commit(write, &NEVER);
        let saved = host.finish_save(key, operation, &result).unwrap();
        assert!(saved.modified);
        assert_eq!(saved.revision, 0);
        let Err(CommitError::Conflict(conflict)) = result else {
            panic!("{result:?}");
        };
        assert_eq!(host.file_state(key).unwrap().phase, FilePhase::Conflict);
        assert!(matches!(
            host.save(key),
            Err(KeepError::Save(SaveError::Conflict(_)))
        ));
        // The bytes of the refused save are still at hand.
        let ours = room.file("ours.docx");
        let copy = conflict.write.into_copy(Target::new_file(&ours).unwrap());
        let copied = room.custody().storage.commit(copy.unwrap(), &NEVER);
        copied.unwrap();
        assert_eq!(on_disk(&ours), ["1", "2"]);

        if lost {
            assert_eq!(room.points(&mut host), 1);
            stop_own_child(host.pid().unwrap()).unwrap();
            assert_eq!(host.take_affected().unwrap().len(), 1);
            assert!(recover_all(&mut host)[0].1.is_ok());
            let recovered = host.recovered(key).unwrap().unwrap();
            assert_eq!(recovered.from, Restored::Point);
            assert_eq!(
                recovered.finding.as_ref().unwrap().verdict,
                Verdict::KeepBoth(vec![Reason::TargetReplaced])
            );
            assert_eq!(host.file_path(key).unwrap(), None);
            assert!(host.file_state(key).unwrap().is_modified());
        }
        assert_eq!(content(&room, &mut host, key), ["1", "2", "3"]);
        assert_eq!(on_disk(&path), ["theirs"]);
        host.shutdown().unwrap();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Moment {
    BeforePoint,
    AfterPoint,
    AfterEncode,
    AfterCommit,
    AfterSave,
    EditedAfterSave,
}

/// A07 and A14. The worker is lost before, during and after each step of a save.
#[test]
fn a07_a_worker_lost_around_any_step_leaves_a_whole_file_and_the_newest_content() {
    use Moment::*;
    for moment in [
        BeforePoint,
        AfterPoint,
        AfterEncode,
        AfterCommit,
        AfterSave,
        EditedAfterSave,
    ] {
        let room = Room::new();
        let path = room.document("report.docx", &["1"]);
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        if moment != BeforePoint {
            assert_eq!(room.points(&mut host), 1);
        }
        let mut pending = None;
        if !matches!(moment, BeforePoint | AfterPoint) {
            let target = Target::existing(&path).unwrap();
            let write = host.prepare_save(key, Purpose::Save, target).unwrap();
            pending = write;
        }
        let kill = |host: &Instance<'_>| stop_own_child(host.pid().unwrap()).unwrap();
        let mut committed = false;
        if let Some(write) = pending {
            let operation = write.operation();
            if moment == AfterEncode {
                kill(&host);
                // The commit has not reported, so this document waits and cannot be guessed at.
                assert_eq!(host.settle(key).unwrap(), Settlement::InProgress);
                assert!(matches!(host.begin_recovery(), Err(Error::Conflict)));
            }
            let result = room.custody().storage.commit(write, &NEVER);
            if moment == AfterCommit {
                kill(&host);
            }
            let saved = host.finish_save(key, operation, &result).unwrap();
            assert_eq!(saved.revision, 1, "{moment:?}");
            assert_eq!(room.records(), 0, "{moment:?}");
            committed = true;
        }
        if moment == EditedAfterSave {
            insert(&mut host, key, "3");
            assert_eq!(room.points(&mut host), 1);
        }
        if matches!(
            moment,
            BeforePoint | AfterPoint | AfterSave | EditedAfterSave
        ) {
            kill(&host);
        }
        let affected = host.take_affected().unwrap();
        assert_eq!(affected.len(), 1, "{moment:?}");
        let revision = affected[0].revision;
        let recovered = recover_all(&mut host);
        assert!(matches!(&recovered[..], [(k, Ok(_))] if *k == key));

        let found = host.recovered(key).unwrap().unwrap().clone();
        assert_eq!(found.last_revision, Some(revision));
        let expected: &[&str] = match moment {
            BeforePoint => &["1"],
            EditedAfterSave => &["1", "2", "3"],
            _ => &["1", "2"],
        };
        let from = match moment {
            AfterPoint | EditedAfterSave => Restored::Point,
            _ => Restored::File,
        };
        assert_eq!(found.from, from, "{moment:?}");
        assert_eq!(
            found.held_revision,
            if moment == BeforePoint { 0 } else { revision },
            "{moment:?}"
        );
        assert_eq!(content(&room, &mut host, key), expected, "{moment:?}");
        let whole: &[&str] = if committed { &["1", "2"] } else { &["1"] };
        assert_eq!(on_disk(&path), whole, "{moment:?}");
        let bound = host.file_path(key).unwrap().is_some();
        assert_eq!(bound, from == Restored::File, "{moment:?}");

        // Whatever it came from, the document can be edited, protected and saved again.
        insert(&mut host, key, "9");
        assert_eq!(room.points(&mut host), 1, "{moment:?}");
        assert_eq!(room.custody().store.branches().unwrap().len(), 1);
        if bound {
            host.save(key).unwrap();
        } else {
            let copy = Target::new_file(&room.file("recovered.docx")).unwrap();
            host.save_as(key, copy).unwrap();
            assert_eq!(on_disk(&path), whole, "{moment:?}");
        }
        host.close(key).unwrap();
        assert!(room.custody().store.branches().unwrap().is_empty());
        host.shutdown().unwrap();
    }
}

/// A07. The worker is lost during a recovery, and again before the copy has a point of its own.
#[test]
fn a07_a_worker_lost_during_and_right_after_a_recovery_is_recovered_again() {
    for edited in [false, true] {
        let room = Room::new();
        let path = room.document("report.docx", &["1"]);
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        assert_eq!(room.points(&mut host), 1);
        let kill = |host: &Instance<'_>| stop_own_child(host.pid().unwrap()).unwrap();
        kill(&host);
        assert_eq!(host.take_affected().unwrap().len(), 1);

        assert_eq!(host.begin_recovery().unwrap(), Some(key));
        kill(&host);
        assert!(host.finish_recovery().is_err());
        assert_eq!(host.take_affected().unwrap()[0].session, key);
        assert!(!host.is_isolated(key).unwrap());
        assert!(recover_all(&mut host)[0].1.is_ok());
        assert_eq!(content(&room, &mut host, key), ["1", "2"]);

        if edited {
            insert(&mut host, key, "3");
        }
        kill(&host);
        assert_eq!(host.take_affected().unwrap().len(), 1);
        assert!(recover_all(&mut host)[0].1.is_ok());
        assert_eq!(content(&room, &mut host, key), ["1", "2"]);
        let found = host.recovered(key).unwrap().unwrap().clone();
        assert_eq!(found.from, Restored::Point);
        assert_eq!(found.held_revision, 1);
        let uncovered = found.finding.unwrap().uncovered;
        let expected = edited.then_some(Uncovered {
            first: 2,
            last: Some(2),
        });
        assert_eq!(uncovered, expected);

        // Once a file holds the copy, its old branch is not offered to anyone again.
        let copy = room.file("copy.docx");
        host.save_as(key, Target::new_file(&copy).unwrap()).unwrap();
        assert!(room.custody().store.branches().unwrap().is_empty());
        kill(&host);
        assert_eq!(host.take_affected().unwrap().len(), 1);
        assert!(recover_all(&mut host)[0].1.is_ok());
        let found = host.recovered(key).unwrap().unwrap();
        assert_eq!(found.from, Restored::File);
        assert_eq!(content(&room, &mut host, key), ["1", "2"]);
        assert_eq!(on_disk(&path), ["1"]);
        host.close(key).unwrap();
        host.shutdown().unwrap();
    }
}

/// A07. The worker is lost while it is busy, wherever that is, and again while it recovers.
#[test]
fn a07_a_worker_lost_in_the_middle_of_its_work_keeps_everything_confirmed() {
    const FIRST: usize = 600;
    let numbers: Vec<_> = (1..=FIRST).map(|n| n.to_string()).collect();
    let numbers: Vec<_> = numbers.iter().map(String::as_str).collect();
    let mut interrupted = 0;
    for round in 0..24u64 {
        let room = Room::new();
        let path = room.document("report.docx", &numbers);
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        let (mut confirmed, mut saved) = (FIRST, FIRST);
        let pid = host.pid().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(3 * round));
                // The host may already have noticed the end and collected the process.
                stop_own_child(pid).ok();
            });
            for n in FIRST + 1..FIRST + 70 {
                if try_insert(&mut host, key, &n.to_string()).is_err() {
                    interrupted += 1;
                    break;
                }
                room.poll(&mut host, room.now());
                let due = room.now() + Autosave::RECOVERY_INTERVAL_MS;
                for (_, event) in room.poll(&mut host, due) {
                    match event {
                        KeptEvent::Point(Ok(_)) => confirmed = n,
                        _ => interrupted += 1,
                    }
                }
                if n % 3 == 0 {
                    match host.save(key) {
                        Ok(_) => (confirmed, saved) = (n, n),
                        Err(_) => interrupted += 1,
                    }
                }
                if host.pid().is_none() {
                    break;
                }
            }
        });
        assert_eq!(host.take_affected().unwrap().len(), 1, "{round}");
        assert_eq!(on_disk(&path).len(), saved, "{round}");

        assert_eq!(host.begin_recovery().unwrap(), Some(key));
        let pid = host.pid().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(Duration::from_micros(400 * round));
                stop_own_child(pid).ok();
            });
            interrupted += usize::from(host.finish_recovery().is_err());
        });
        assert_eq!(host.take_affected().unwrap().len(), 1, "{round}");
        if host.is_isolated(key).unwrap() {
            // Lost twice in a row, so the document waits for the user.
            assert_eq!(host.begin_recovery().unwrap(), None);
            host.retry(key).unwrap();
        }
        assert!(recover_all(&mut host)[0].1.is_ok(), "{round}");
        let found = content(&room, &mut host, key);
        let whole: Vec<_> = (1..=found.len()).map(|n| n.to_string()).collect();
        assert_eq!(found, whole, "{round}");
        assert!(
            found.len() >= confirmed,
            "{round} {} {confirmed}",
            found.len()
        );
        assert_eq!(on_disk(&path).len(), saved, "{round}");
        assert_eq!(room.records(), 0, "{round}");
        assert_eq!(fs::read_dir(room.file("")).unwrap().count(), 1, "{round}");
        host.discard(key).unwrap();
        assert!(room.custody().store.branches().unwrap().is_empty());
        host.shutdown().unwrap();
    }
    eprintln!("stage=interrupted_requests count={interrupted}");
}

/// A07. Points that cannot be read are passed over, and the file is the last resort.
#[test]
fn a07_damaged_points_fall_back_to_an_older_one_and_then_to_the_file() {
    for damaged in [1, 2] {
        let room = Room::new();
        let path = room.document("report.docx", &["1"]);
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        for text in ["2", "3"] {
            insert(&mut host, key, text);
            assert_eq!(room.points(&mut host), 1);
        }
        let report = {
            stop_own_child(host.pid().unwrap()).unwrap();
            host.take_affected().unwrap().remove(0)
        };
        let branch = room.root.join("points").join(report.recovery.to_string());
        let mut points: Vec<_> = fs::read_dir(branch.join("points"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        points.sort();
        for path in points.iter().rev().take(damaged) {
            let data = fs::read(path).unwrap();
            fs::write(path, &data[..data.len() / 2]).unwrap();
        }
        assert!(recover_all(&mut host)[0].1.is_ok());
        let found = host.recovered(key).unwrap().unwrap().clone();
        let finding = found.finding.unwrap();
        assert_eq!(finding.damaged.len(), damaged);
        let (from, expected): (_, &[&str]) = if damaged == 1 {
            (Restored::Point, &["1", "2"])
        } else {
            (Restored::File, &["1"])
        };
        assert_eq!(found.from, from);
        assert_eq!(content(&room, &mut host, key), expected);
        assert_eq!(on_disk(&path), ["1"]);
        host.shutdown().unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a07_a_folder_that_cannot_be_written_keeps_the_file_and_the_edits() {
    use std::os::unix::fs::PermissionsExt;
    let room = Room::new();
    let folder = room.file("locked");
    fs::create_dir(&folder).unwrap();
    let path = room.document("locked/report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    insert(&mut host, key, "2");
    let allow = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o500);
    if fs::write(folder.join("probe"), b"").is_ok() {
        eprintln!("stage=read_only_folder skipped=privileged_user");
        allow(0o700);
        return;
    }
    let refused = host.save(key);
    allow(0o700);
    assert!(matches!(refused, Err(KeepError::Io(_))), "{refused:?}");
    assert_eq!(room.records(), 0);
    assert!(host.file_state(key).unwrap().is_modified());
    assert_eq!(on_disk(&path), ["1"]);
    host.save(key).unwrap();
    assert_eq!(on_disk(&path), ["1", "2"]);
    host.shutdown().unwrap();
}

/// A14. A lost reply is answered by the record, and an older save cannot follow a newer one.
#[test]
fn a14_a_lost_reply_is_settled_from_the_record_and_never_written_twice() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    insert(&mut host, key, "2");
    let target = Target::existing(&path).unwrap();
    let write = host.prepare_save(key, Purpose::Save, target).unwrap();
    let write = write.unwrap();
    let operation = write.operation();
    let unknown = Err(CommitError::CommitUnknown {
        operation,
        kept: None,
    });

    insert(&mut host, key, "3");
    // A second save has to wait for the first one, whose bytes are older.
    let second = host.prepare_save(key, Purpose::Save, Target::existing(&path).unwrap());
    assert!(
        matches!(second, Err(KeepError::Unsettled(open)) if open == operation),
        "{second:?}"
    );
    room.custody().storage.commit(write, &NEVER).unwrap();
    assert_eq!(room.records(), 1);
    let saved = host.finish_save(key, operation, &unknown).unwrap();
    assert_eq!((saved.revision, saved.current), (1, 2));
    assert!(saved.modified);
    assert_eq!(room.records(), 0);
    assert!(matches!(
        host.finish_save(key, operation, &unknown),
        Err(KeepError::UnknownSave)
    ));
    assert_eq!(on_disk(&path), ["1", "2"]);

    // Nothing was committed, so the record is empty and the edits stay unsaved.
    let target = Target::existing(&path).unwrap();
    let write = host.prepare_save(key, Purpose::Save, target).unwrap();
    let operation = write.unwrap().operation();
    let unknown = Err(CommitError::CommitUnknown {
        operation,
        kept: None,
    });
    let saved = host.finish_save(key, operation, &unknown).unwrap();
    assert!(saved.modified);

    let taken = room.file("taken.docx");
    let saved = host
        .save_as(key, Target::new_file(&taken).unwrap())
        .unwrap();
    assert!(!saved.modified);
    assert_eq!(
        host.file_path(key).unwrap(),
        Some(fs::canonicalize(&taken).unwrap().as_path())
    );
    insert(&mut host, key, "4");
    host.save(key).unwrap();
    assert_eq!(on_disk(&taken), ["1", "2", "3", "4"]);
    assert_eq!(on_disk(&path), ["1", "2"]);
    host.shutdown().unwrap();
}

/// The host that will be lost. It stops at one stage and waits for its end.
#[test]
#[ignore = "started and killed by the tests below"]
fn lost_host() {
    let Some(root) = std::env::var_os(ROOM) else {
        return;
    };
    let stage = std::env::var(STAGE).unwrap();
    let room = Room::at(root.into(), true);
    let reach = |name: &str| {
        if stage == name {
            println!("\nreached");
            loop {
                std::thread::park();
            }
        }
    };
    let path = room.file("report.docx");
    let mut host = room.host();
    println!("\nworker {}", host.pid().unwrap());
    if stage == "protected" {
        let opened = host.open_protected_file(&path, password(PASSWORD), 0);
        let key = new(opened.unwrap());
        mark(&mut host, key, DOC, SECRET_TEXT);
        assert_eq!(room.points(&mut host), 1);
        host.save(key).unwrap();
        mark(&mut host, key, DOC, SECRET_TEXT);
        assert_eq!(room.points(&mut host), 1);
        reach("protected");
    }
    let key = new(host.open_file(&path, 0).unwrap());
    reach("opened");
    insert(&mut host, key, "2");
    assert_eq!(room.points(&mut host), 1);
    reach("point");
    let storage = room.custody().storage;
    if stage == "loop" {
        println!("\nreached");
        for n in 3..200 {
            insert(&mut host, key, &n.to_string());
            room.points(&mut host);
            host.save(key).unwrap();
        }
        panic!("not stopped");
    }
    let target = Target::existing(&path).unwrap();
    let write = host.prepare_save(key, Purpose::Save, target).unwrap();
    let write = write.unwrap();
    let operation = write.operation();
    reach("noted");
    let result = storage.commit(write, &NEVER);
    reach("committed");
    host.finish_save(key, operation, &result).unwrap();
    reach("saved");
    insert(&mut host, key, "3");
    assert_eq!(room.points(&mut host), 1);
    reach("edited");
    panic!("unknown stage {stage}");
}

fn lose_host(room: &Room, stage: &str, after: Duration) {
    let mut child = Process::new(std::env::current_exe().unwrap())
        .args(["lost_host", "--exact", "--ignored", "--nocapture"])
        .env(ROOM, &room.root)
        .env(STAGE, stage)
        .stdout(Stdio::piped())
        .stderr(fs::File::create(room.root.join("log")).unwrap())
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let reached = lines.map_while(Result::ok).any(|line| line == "reached");
    assert!(reached, "{stage}");
    std::thread::sleep(after);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A07 and A14. The host itself is lost, and the next one takes over what it left on disk.
#[test]
fn a07_a_host_lost_at_any_stage_is_taken_over_by_the_next_one() {
    for (stage, file, recovered) in [
        ("opened", &["1"][..], None),
        ("point", &["1"], Some(&["1", "2"][..])),
        ("noted", &["1"], Some(&["1", "2"])),
        ("committed", &["1", "2"], None),
        ("saved", &["1", "2"], None),
        ("edited", &["1", "2"], Some(&["1", "2", "3"])),
    ] {
        let room = Room::new();
        let path = room.document("report.docx", &["1"]);
        lose_host(&room, stage, Duration::ZERO);
        let mut host = room.host();
        let mut found = host.recover_lost(0).unwrap();
        assert_eq!(on_disk(&path), file, "{stage}");
        assert_eq!(room.records(), 0, "{stage}");
        assert_eq!(found.len(), usize::from(stage != "opened"), "{stage}");
        let key = found.pop().and_then(|(_, result)| result.unwrap());
        assert_eq!(key.is_some(), recovered.is_some(), "{stage}");
        if let (Some(key), Some(expected)) = (key, recovered) {
            assert_eq!(content(&room, &mut host, key), expected, "{stage}");
            assert_eq!(host.file_path(key).unwrap(), None);
            assert_eq!(host.recovered(key).unwrap().unwrap().last_revision, None);
            host.discard(key).unwrap();
        }
        assert!(host.recover_lost(0).unwrap().is_empty(), "{stage}");
        host.shutdown().unwrap();
    }
}

/// A07. No moment of a running host may leave a torn file or lose what was confirmed on disk.
#[test]
fn a07_a_host_lost_at_an_arbitrary_moment_leaves_whole_files_and_points() {
    for round in 0..12u64 {
        let room = Room::new();
        let path = room.document("report.docx", &["1"]);
        lose_host(&room, "loop", Duration::from_millis(37 * round));
        let whole = |lines: &[String]| {
            let expected: Vec<_> = (1..=lines.len()).map(|n| n.to_string()).collect();
            assert_eq!(lines, expected, "{round}");
        };
        let mut host = room.host();
        let found = host.recover_lost(0).unwrap();
        let saved = on_disk(&path);
        whole(&saved);
        assert_eq!(found.len(), 1, "{round}");
        for (_, result) in found {
            if let Some(key) = result.unwrap() {
                let recovered = content(&room, &mut host, key);
                whole(&recovered);
                assert!(recovered.len() >= saved.len(), "{round}");
                host.discard(key).unwrap();
            }
        }
        assert_eq!(room.records(), 0, "{round}");
        let names: Vec<_> = fs::read_dir(room.file(""))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["report.docx"], "{round}");
        host.shutdown().unwrap();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Case {
    Saved,
    OldPoint,
    Unsaved,
    Replaced,
    Unknown,
}

/// A22. One worker holds 100 documents in mixed states and is killed.
#[test]
fn a22_a_lost_worker_with_100_files_recovers_each_one_on_its_own_terms() {
    use Case::*;
    const DAMAGED: usize = 42;
    let room = Room::new();
    let mut host = room.host();
    let mut other = room.host();
    let case = |n: usize| [Saved, OldPoint, Unsaved, Replaced, Unknown][n % 5];
    let mut keys = Vec::new();
    for n in 0..100 {
        let path = room.document(&format!("{n}.docx"), &["1"]);
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        keys.push((key, path));
    }
    let pid = host.pid().unwrap();
    let peer_path = room.document("peer.docx", &["1"]);
    let peer = new(other.open_file(&peer_path, 0).unwrap());
    assert_ne!(other.pid(), Some(pid));
    assert_eq!(room.points(&mut host), 100);
    for (n, (key, path)) in keys.iter().enumerate() {
        match case(n) {
            Saved => {
                insert(&mut host, *key, "3");
                host.save(*key).unwrap();
            }
            OldPoint => {
                insert(&mut host, *key, "3");
            }
            Unsaved => {}
            Replaced => fs::write(path, package(&["theirs"])).unwrap(),
            Unknown => {
                let target = Target::existing(path).unwrap();
                let write = host.prepare_save(*key, Purpose::Save, target).unwrap();
                let write = write.unwrap();
                let operation = write.operation();
                room.custody().storage.commit(write, &NEVER).unwrap();
                // The record is torn and the file has moved on, so nothing proves the result.
                let name = format!("{operation}.eoc-commit");
                let record = room.root.join("records").join(name);
                let mut data = fs::read(&record).unwrap();
                data[20] ^= 0xff;
                fs::write(&record, data).unwrap();
                fs::write(path, package(&["theirs"])).unwrap();
                let lost = Err(CommitError::CommitUnknown {
                    operation,
                    kept: None,
                });
                assert!(matches!(
                    host.finish_save(*key, operation, &lost),
                    Err(KeepError::Unsettled(_))
                ));
                assert_eq!(host.settle(*key).unwrap(), Settlement::Unknown);
            }
        }
    }
    assert_eq!(host.pid(), Some(pid));
    stop_own_child(pid).unwrap();
    let affected = host.take_affected().unwrap();
    assert_eq!(affected.len(), 100);
    let branch = affected[DAMAGED].recovery.to_string();
    for entry in fs::read_dir(room.root.join("points").join(branch).join("packs")).unwrap() {
        fs::write(entry.unwrap().path(), [0; 40]).unwrap();
    }
    fs::remove_file(&keys[DAMAGED].1).unwrap();

    // The other instance answers while this one has lost everything.
    let answer = ask(&mut other, peer, Query::Info);
    assert!(matches!(answer, Answer::Info(info) if info.version.revision == 0 && !info.modified));

    let recovered = recover_all(&mut host);
    assert_eq!(recovered.len(), 100);
    for (key, result) in recovered {
        let n = keys.iter().position(|(k, _)| *k == key).unwrap();
        if n == DAMAGED {
            assert!(result.is_err());
            continue;
        }
        result.unwrap();
        let found = host.recovered(key).unwrap().unwrap().clone();
        let verdict = found.finding.as_ref().unwrap().verdict.clone();
        let (expected, lines, file): (_, &[&str], &[&str]) = match case(n) {
            Saved => (Verdict::Saved, &["1", "2", "3"], &["1", "2", "3"]),
            OldPoint | Unsaved => (Verdict::Recover, &["1", "2"], &["1"]),
            Replaced => (
                Verdict::KeepBoth(vec![Reason::TargetReplaced]),
                &["1", "2"],
                &["theirs"],
            ),
            Unknown => (
                Verdict::KeepBoth(vec![Reason::CommitUnknown]),
                &["1", "2"],
                &["theirs"],
            ),
        };
        assert_eq!(verdict, expected, "{n}");
        assert_eq!(content(&room, &mut host, key), lines, "{n}");
        assert_eq!(on_disk(&keys[n].1), file, "{n}");
        let missing = found.finding.unwrap().uncovered.is_some();
        assert_eq!(missing, case(n) == OldPoint, "{n}");
    }
    assert_eq!(host.begin_recovery().unwrap(), None);
    host.shutdown().unwrap();
    other.shutdown().unwrap();
}

fn first_table(host: &mut Instance<'_>, key: SessionKey) -> CellAddress {
    let Answer::Objects(objects) = ask(host, key, Query::Objects { first: 0, count: 1 }) else {
        unreachable!()
    };
    CellAddress {
        table: objects[0].id,
        row: 1,
        column: 2,
    }
}

fn first_slide(host: &mut Instance<'_>, key: SessionKey) -> eoc::desk::SlideInfo {
    let Answer::Slides(mut slides) = ask(host, key, Query::Slides) else {
        unreachable!()
    };
    slides.remove(0)
}

fn mark(host: &mut Instance<'_>, key: SessionKey, app: DocumentApp, text: &str) {
    let operation = match app {
        DocumentApp::Doc => Operation::InsertParagraph {
            before: None,
            text: text.into(),
        },
        DocumentApp::Table => Operation::SetCell {
            cell: first_table(host, key),
            value: CellValue::Text(text.into()),
        },
        DocumentApp::Show => Operation::SetNotes {
            slide: first_slide(host, key).id,
            text: text.into(),
        },
    };
    change(host, key, operation).unwrap();
}

fn marked_target(host: &mut Instance<'_>, key: SessionKey, app: DocumentApp) -> EditTarget {
    match app {
        DocumentApp::Doc => {
            let query = Query::Objects {
                first: 0,
                count: usize::MAX,
            };
            let Answer::Objects(objects) = ask(host, key, query) else {
                unreachable!()
            };
            EditTarget::Object(objects.last().unwrap().id)
        }
        DocumentApp::Table => EditTarget::Cell(first_table(host, key)),
        DocumentApp::Show => panic!("notes are not a target"),
    }
}

fn marked(host: &mut Instance<'_>, key: SessionKey, app: DocumentApp) -> String {
    if app == DocumentApp::Show {
        return first_slide(host, key).notes;
    }
    let target = marked_target(host, key, app);
    let Answer::Text(text) = ask(host, key, Query::Text(target)) else {
        unreachable!()
    };
    text
}

/// A07 for every format that can be saved: text, cells and notes survive a point and a save.
#[test]
fn a07_a_lost_worker_gives_back_documents_of_every_format() {
    use eoc::Conformance::{Strict, Transitional};
    use eoc::OdfVersion::V1_4;
    for format in [
        FileFormat::Docx(Transitional),
        FileFormat::Docx(Strict),
        FileFormat::Xlsx(Transitional),
        FileFormat::Pptx(Transitional),
        FileFormat::Odt(V1_4),
        FileFormat::Ods(V1_4),
        FileFormat::Odp(V1_4),
    ] {
        let app = format.app();
        let mut room = Room::new();
        room.app = app;
        let path = room.file("original");
        let mut session = Session::default();
        let id = session.create(format).unwrap();
        let blank = session.document(id).unwrap().snapshot().unwrap();
        let original = session.encode(&blank, SaveTarget::NewFile).unwrap();
        fs::write(&path, &original).unwrap();
        let mut host = room.host();
        let key = new(host.open_file(&path, 0).unwrap());
        let kill = |host: &Instance<'_>| stop_own_child(host.pid().unwrap()).unwrap();

        mark(&mut host, key, app, "in a point 点");
        assert_eq!(room.points(&mut host), 1, "{format:?}");
        kill(&host);
        assert_eq!(host.take_affected().unwrap().len(), 1);
        assert!(recover_all(&mut host)[0].1.is_ok(), "{format:?}");
        assert_eq!(marked(&mut host, key, app), "in a point 点", "{format:?}");
        assert_eq!(fs::read(&path).unwrap(), original, "{format:?}");

        let extension = match app {
            DocumentApp::Doc => ["docx", "odt"],
            DocumentApp::Table => ["xlsx", "ods"],
            DocumentApp::Show => ["pptx", "odp"],
        };
        let odf = matches!(
            format,
            FileFormat::Odt(_) | FileFormat::Ods(_) | FileFormat::Odp(_)
        );
        let copy = room.file(&format!("copy.{}", extension[usize::from(odf)]));
        host.save_as(key, Target::new_file(&copy).unwrap()).unwrap();
        mark(&mut host, key, app, "in the file");
        let target = Target::existing(&copy).unwrap();
        let write = host.prepare_save(key, Purpose::Save, target).unwrap();
        let write = write.unwrap();
        let operation = write.operation();
        kill(&host);
        let result = room.custody().storage.commit(write, &NEVER);
        let saved = host.finish_save(key, operation, &result).unwrap();
        assert!(!saved.modified, "{format:?}");
        assert_eq!(host.take_affected().unwrap().len(), 1);
        assert!(recover_all(&mut host)[0].1.is_ok(), "{format:?}");
        let found = host.recovered(key).unwrap().unwrap();
        assert_eq!(found.from, Restored::File, "{format:?}");
        assert_eq!(marked(&mut host, key, app), "in the file", "{format:?}");
        host.close(key).unwrap();
        host.shutdown().unwrap();
    }
}

fn kill(host: &Instance<'_>) {
    stop_own_child(host.pid().unwrap()).unwrap();
}

#[test]
fn two_losses_during_a_recovery_isolate_only_the_offending_document() {
    let room = Room::new();
    let mut host = room.host();
    let [branch, fault, other] = ["a.docx", "b.docx", "c.docx"].map(|name| {
        let path = room.document(name, &["1"]);
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        key
    });
    assert_eq!(room.points(&mut host), 3);
    kill(&host);
    assert_eq!(host.take_affected().unwrap().len(), 3);
    assert_eq!(host.begin_recovery().unwrap(), Some(branch));
    assert!(matches!(host.begin_recovery(), Err(Error::Conflict)));
    host.finish_recovery().unwrap();
    assert_eq!(host.begin_recovery().unwrap(), Some(fault));
    kill(&host);
    let lost = host.take_affected().unwrap();
    let keys: Vec<_> = lost.iter().map(|report| report.session).collect();
    assert_eq!(keys, [branch, fault]);
    assert!(
        lost.iter()
            .all(|report| !report.isolated && !report.unknown)
    );

    assert_eq!(host.begin_recovery().unwrap(), Some(other));
    host.finish_recovery().unwrap();
    insert(&mut host, other, "3");
    assert_eq!(host.begin_recovery().unwrap(), Some(branch));
    host.finish_recovery().unwrap();
    assert_eq!(host.begin_recovery().unwrap(), Some(fault));
    kill(&host);
    assert_eq!(host.take_affected().unwrap().len(), 3);
    // Nothing of this document ran yet, so it is not at fault although it was next.
    assert!(!host.is_isolated(fault).unwrap());
    let mut isolated = Vec::new();
    // A recovery takes ten times as long under a sanitizer.
    let step = if cfg!(sanitizer) { 1_000 } else { 100 };
    for tries in 0..300 {
        blame::lose_recovery(&mut host, fault, Duration::from_micros(step * (tries % 30)));
        let lost = host.take_affected().unwrap();
        isolated.extend(
            lost.iter()
                .filter(|report| report.isolated)
                .map(|report| report.session),
        );
        if !isolated.is_empty() {
            break;
        }
    }
    assert_eq!(isolated, [fault]);
    assert!(host.is_isolated(fault).unwrap());

    let recovered = recover_all(&mut host);
    assert_eq!(recovered.len(), 2);
    assert!(recovered.iter().all(|(key, r)| *key != fault && r.is_ok()));
    for key in [branch, other] {
        assert!(!host.is_isolated(key).unwrap());
        assert_eq!(content(&room, &mut host, key), ["1", "2"]);
    }
    assert!(!host.is_open(fault).unwrap());
    assert!(try_insert(&mut host, fault, "3").is_err());
    host.retry(fault).unwrap();
    assert!(matches!(host.retry(fault), Err(Error::Conflict)));
    assert_eq!(host.begin_recovery().unwrap(), Some(fault));
    host.finish_recovery().unwrap();
    assert!(!host.is_isolated(fault).unwrap());
    insert(&mut host, fault, "3");
    assert_eq!(content(&room, &mut host, fault), ["1", "2", "3"]);
    assert_eq!(host.begin_recovery().unwrap(), None);
    host.shutdown().unwrap();
}

#[test]
fn a_finished_recovery_breaks_a_series_of_losses_and_a_closed_document_leaves_the_others() {
    let room = Room::new();
    let mut host = room.host();
    let [first, peer, last] = ["a.docx", "b.docx", "c.docx"].map(|name| {
        let path = room.document(name, &["1"]);
        new(host.open_file(&path, 0).unwrap())
    });
    for _ in 0..2 {
        kill(&host);
        assert_eq!(host.take_affected().unwrap().len(), 3);
        assert_eq!(host.begin_recovery().unwrap(), Some(first));
        kill(&host);
        assert!(matches!(host.finish_recovery(), Err(Error::InvalidHandle)));
        let lost = host.take_affected().unwrap();
        assert_eq!((lost.len(), lost[0].session), (1, first));
        assert!(!lost[0].isolated);
        assert_eq!(recover_all(&mut host).len(), 3);
    }
    kill(&host);
    assert_eq!(host.begin_recovery().unwrap(), Some(first));
    host.close(first).unwrap();
    host.close(last).unwrap();
    assert!(matches!(host.finish_recovery(), Err(Error::InvalidHandle)));
    assert_eq!(host.begin_recovery().unwrap(), Some(peer));
    host.finish_recovery().unwrap();
    assert_eq!(host.begin_recovery().unwrap(), None);
    insert(&mut host, peer, "2");
    assert_eq!(content(&room, &mut host, peer), ["1", "2"]);
    for closed in [first, last] {
        assert!(matches!(host.retry(closed), Err(Error::InvalidHandle)));
    }
    host.shutdown().unwrap();
}

/// A document as one thread would leave it: every state since it was opened and the newest point.
struct Paper {
    key: SessionKey,
    states: Vec<Vec<String>>,
    at: usize,
    point: Option<Vec<String>>,
}

#[test]
fn generated_orders_of_edits_points_and_losses_match_one_thread() {
    for seed in 0..4 {
        let mut rng = rng::Rng::new(seed);
        let room = Room::new();
        let mut host = room.host();
        let mut papers: Vec<_> = (0..3)
            .map(|n| {
                let path = room.document(&format!("{n}.docx"), &["1"]);
                let key = new(host.open_file(&path, 0).unwrap());
                insert(&mut host, key, "first");
                Paper {
                    key,
                    states: vec![vec!["1".to_owned(), "first".to_owned()]],
                    at: 0,
                    point: None,
                }
            })
            .collect();
        for step in 0..40 {
            let paper = &mut papers[rng.below(3)];
            match rng.below(12) {
                0 => {
                    room.points(&mut host);
                    for paper in &mut papers {
                        paper.point = Some(paper.states[paper.at].clone());
                    }
                }
                1 => {
                    kill(&host);
                    assert_eq!(host.take_affected().unwrap().len(), 3);
                    let recovered = recover_all(&mut host);
                    assert!(recovered.iter().all(|(_, result)| result.is_ok()));
                    for paper in &mut papers {
                        let held = paper.point.clone();
                        paper.states = vec![held.unwrap_or_else(|| vec!["1".to_owned()])];
                        paper.at = 0;
                    }
                }
                2 if paper.at > 0 => {
                    let request = Request {
                        basis: Basis::revision(host.revision(paper.key).unwrap()),
                        view: None,
                        command: Command::Undo,
                    };
                    host.apply(paper.key, &request).unwrap();
                    paper.at -= 1;
                }
                _ => {
                    let text = step.to_string();
                    insert(&mut host, paper.key, &text);
                    paper.states.truncate(paper.at + 1);
                    let mut next = paper.states[paper.at].clone();
                    next.push(text);
                    paper.states.push(next);
                    paper.at += 1;
                }
            }
        }
        for paper in &papers {
            let found = content(&room, &mut host, paper.key);
            assert_eq!(found, paper.states[paper.at], "seed {seed}");
        }
        host.shutdown().unwrap();
    }
}
