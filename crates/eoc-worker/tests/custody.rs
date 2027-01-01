//! Saving, autosave and recovery of documents that live in a worker, with real process losses.

mod common;

use std::cell::Cell;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use common::stop_own_child;
use eoc::model::{Equation, Object};
use eoc::recovery::{Hooks, Limits, Reason, Verdict};
use eoc::storage::{CommitError, Purpose, SaveError, Target};
use eoc::{Autosave, Conformance, FileFormat, FilePhase, SaveTarget, Session};
use eoc_worker::Command::{InsertAtom, Inspect};
use eoc_worker::{
    Custody, DocumentApp, Error, FileOpened, IdlePool, Instance, KeepError, KeptEvent, Reclaim,
    Restored, SessionKey, Settlement,
};

const DOC: DocumentApp = DocumentApp::Doc;
const ROOM: &str = "EOC_CUSTODY_ROOM";
const STAGE: &str = "EOC_CUSTODY_STAGE";
static NEVER: AtomicBool = AtomicBool::new(false);

struct Room {
    root: PathBuf,
    keep: bool,
    pool: IdlePool,
    clock: Cell<u64>,
}

impl Room {
    fn at(root: PathBuf, keep: bool) -> Self {
        fs::create_dir_all(root.join("files")).unwrap();
        let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
        Self {
            root,
            keep,
            pool: IdlePool::new(program, 0, &[DOC], None).unwrap(),
            clock: Cell::new(0),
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
        Instance::start_keeping(&self.pool, DOC, self.custody()).unwrap()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.root.join("files").join(name)
    }

    fn document(&self, name: &str, atoms: &[&str]) -> PathBuf {
        let path = self.file(name);
        fs::write(&path, package(atoms)).unwrap();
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

    fn poll(&self, host: &mut Instance<'_>, at_ms: u64) -> Vec<(SessionKey, KeptEvent)> {
        self.clock.set(at_ms);
        host.poll(Hooks {
            monotonic_ms: &|| self.clock.get(),
            wall_ms: &|| 1_800_000_000_000 + self.clock.get(),
            progress: &|_| {},
        })
        .unwrap()
    }

    /// Write a point of everything that is not saved.
    fn points(&self, host: &mut Instance<'_>) -> usize {
        let events = self.poll(host, self.clock.get());
        assert!(events.is_empty(), "{events:?}");
        let events = self.poll(host, self.clock.get() + Autosave::RECOVERY_INTERVAL_MS);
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

fn package(atoms: &[&str]) -> Vec<u8> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Docx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let blank = document.snapshot().unwrap();
    let made = document.edit(blank.version(), |tx| {
        for atom in atoms {
            tx.insert(Object::Equation(Equation::Atom((*atom).into())))?;
        }
        Ok(())
    });
    session.encode(&made.unwrap(), SaveTarget::NewFile).unwrap()
}

fn atoms(data: &[u8]) -> Vec<String> {
    let mut session = Session::default();
    let id = session.open_bytes(data).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let model = snapshot.model();
    let objects = model.order().iter().map(|&id| model.object(id).unwrap());
    objects
        .filter_map(|object| match object {
            Object::Equation(Equation::Atom(text)) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn on_disk(path: &Path) -> Vec<String> {
    atoms(&fs::read(path).unwrap())
}

fn insert(host: &mut Instance<'_>, key: SessionKey, text: &str) -> u64 {
    let revision = host.checkpoint(key).unwrap().revision;
    let ticket = host
        .enqueue(key, revision, InsertAtom(text.into()))
        .unwrap();
    let done = host.run_next().unwrap().unwrap();
    assert_eq!(done.ticket, ticket);
    done.result.unwrap().revision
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
        found.push((key, host.finish_recovery().map(|state| state.revision)));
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
    assert!(matches!(host.close(key), Err(Error::Conflict)));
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
        let branch = room
            .root
            .join("points")
            .join(report.recovery.unwrap().to_string());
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
        .stderr(Stdio::null())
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
        let whole = |atoms: &[String]| {
            let expected: Vec<_> = (1..=atoms.len()).map(|n| n.to_string()).collect();
            assert_eq!(atoms, expected, "{round}");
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
    let branch = affected[DAMAGED].recovery.unwrap().to_string();
    for entry in fs::read_dir(room.root.join("points").join(branch).join("packs")).unwrap() {
        fs::write(entry.unwrap().path(), [0; 40]).unwrap();
    }
    fs::remove_file(&keys[DAMAGED].1).unwrap();

    // The other instance answers while this one has lost everything.
    let read = other.enqueue(peer, 0, Inspect).unwrap();
    let done = other.run_next().unwrap().unwrap();
    assert_eq!((done.ticket, done.result.unwrap().revision), (read, 0));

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
        let (expected, atoms, file): (_, &[&str], &[&str]) = match case(n) {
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
        assert_eq!(content(&room, &mut host, key), atoms, "{n}");
        assert_eq!(on_disk(&keys[n].1), file, "{n}");
        let missing = found.finding.unwrap().uncovered.is_some();
        assert_eq!(missing, case(n) == OldPoint, "{n}");
    }
    assert_eq!(host.begin_recovery().unwrap(), None);
    host.shutdown().unwrap();
    other.shutdown().unwrap();
}
