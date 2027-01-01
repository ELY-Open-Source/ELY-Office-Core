use std::cell::RefCell;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::*;
use crate::model::tasks::Cancellation;
use crate::model::{Document, Model, Object};
use crate::{Canceller, Engine, Limits, Queue, TaskError};

type Hook = Box<dyn FnMut(Step) -> io::Result<()>>;
type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

pub(super) fn reach(step: Step) -> io::Result<()> {
    HOOK.with_borrow_mut(|hook| hook.as_mut().map_or(Ok(()), |hook| hook(step)))
}

fn hook(run: impl FnMut(Step) -> io::Result<()> + 'static) {
    HOOK.set(Some(Box::new(run)));
}

fn once(step: Step, run: impl FnOnce() -> io::Result<()> + 'static) {
    let mut run = Some(run);
    hook(move |now| {
        if now == step
            && let Some(run) = run.take()
        {
            return run();
        }
        Ok(())
    });
}

const STEPS: &[Step] = &[
    Step::Authorize,
    Step::Record,
    Step::Create,
    Step::Adopt,
    Step::Write,
    Step::Flush,
    Step::Verify,
    Step::Arm,
    Step::Hold,
    Step::Replace,
    #[cfg(unix)]
    Step::Displaced,
    Step::Published,
    Step::Finish,
];

fn landed(step: Step) -> bool {
    #[cfg(unix)]
    if step == Step::Displaced {
        return true;
    }
    matches!(step, Step::Published | Step::Finish)
}

fn needs_original(step: Step) -> bool {
    #[cfg(unix)]
    if step == Step::Displaced {
        return true;
    }
    step == Step::Adopt
}

const OLD: &[u8] = b"the version that was here before";
const OTHER: &[u8] = b"written by another program";
static NEVER: AtomicBool = AtomicBool::new(false);

struct Room(PathBuf);

impl Room {
    fn new() -> io::Result<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../.tools/tmp")
            .join(format!(
                "storage-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        fs::create_dir_all(path.join("files"))?;
        Ok(Self(path))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join("files").join(name)
    }

    fn storage(&self) -> io::Result<Storage> {
        Storage::open(&self.0.join("records"))
    }

    fn records(&self) -> io::Result<usize> {
        let names = fs::read_dir(self.0.join("records"))?;
        Ok(names
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|e| e == "eoc-commit"))
            .count())
    }

    fn names(&self) -> io::Result<Vec<String>> {
        let mut names: Vec<_> = fs::read_dir(self.0.join("files"))?
            .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<_>>()?;
        names.sort();
        Ok(names)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        HOOK.set(None);
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("stage=test_cleanup code={error:?}");
        }
    }
}

fn new_bytes() -> Vec<u8> {
    (0..3 * 1024 * 1024 + 17u32)
        .map(|i| (i % 251) as u8)
        .collect()
}

fn snapshot() -> Result<Snapshot, ModelError> {
    Document::new(Model::default())?.snapshot()
}

fn pin(path: &Path) -> Result<Target, TargetError> {
    if path.exists() {
        Target::existing(path)
    } else {
        Target::new_file(path)
    }
}

fn save(path: &Path) -> Result<Write, Box<dyn std::error::Error>> {
    let target = pin(path).map_err(|e| format!("{e:?}"))?;
    Write::export(&snapshot().map_err(debug)?, new_bytes(), target).map_err(debug)
}

fn debug(error: impl fmt::Debug) -> Box<dyn std::error::Error> {
    format!("{error:?}").into()
}

fn conflict(result: Result<Receipt, CommitError>) -> Conflict {
    match result {
        Err(CommitError::Conflict(conflict)) => conflict,
        other => panic!("expected=conflict actual={other:?}"),
    }
}

fn settled(lookup: Lookup) -> Settled {
    match lookup {
        Lookup::Settled(settled) => *settled,
        other => panic!("expected=settled actual={other:?}"),
    }
}

#[test]
fn a_fault_at_any_step_leaves_one_whole_version_and_the_true_result() -> Outcome {
    for existing in [true, false] {
        for &step in STEPS {
            if needs_original(step) && !existing {
                continue;
            }
            let room = Room::new()?;
            let storage = room.storage()?;
            let path = room.file("report.docx");
            if existing {
                fs::write(&path, OLD)?;
            }
            let write = save(&path)?;
            let operation = write.operation();
            once(step, || Err(io::Error::other("injected")));
            let result = storage.commit(write, &NEVER);
            HOOK.set(None);
            if landed(step) {
                let receipt = result.map_err(debug)?;
                assert_eq!(receipt.operation(), operation);
                assert!(fs::read(&path)? == new_bytes());
                let found = settled(storage.query(operation)?.unwrap());
                assert_eq!(found.resolution, Resolution::Committed, "{step:?}");
                storage.acknowledge(operation)?;
            } else {
                let expected = if step == Step::Hold {
                    Step::Replace
                } else {
                    step
                };
                assert!(
                    matches!(result, Err(CommitError::Io { step, .. }) if step == expected),
                    "{step:?} {result:?}"
                );
                assert_eq!(path.exists(), existing);
                if existing {
                    assert_eq!(fs::read(&path)?, OLD);
                }
                assert_eq!(storage.query(operation)?, None);
                storage.commit(save(&path)?, &NEVER).map_err(debug)?;
                assert!(fs::read(&path)? == new_bytes());
            }
            assert_eq!(room.names()?, ["report.docx"], "{step:?}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "started and killed by killing_the_process_at_any_step"]
fn killed_child() -> Outcome {
    let room = PathBuf::from(std::env::var("EOC_STORAGE_ROOM")?);
    let wanted = std::env::var("EOC_STORAGE_STEP")?;
    let marker = room.join("reached");
    hook(move |step| {
        if format!("{step:?}") == wanted {
            fs::write(&marker, b"")?;
            loop {
                std::thread::park();
            }
        }
        Ok(())
    });
    let storage = Storage::open(&room.join("records"))?;
    let write = save(&room.join("files/report.docx"))?;
    fs::write(room.join("operation"), write.operation().to_bytes())?;
    storage.commit(write, &NEVER).map_err(debug)?;
    Err("the step was never reached".into())
}

#[test]
fn killing_the_process_at_any_step_leaves_one_whole_version_and_a_settled_record() -> Outcome {
    for existing in [true, false] {
        for &step in STEPS {
            if needs_original(step) && !existing {
                continue;
            }
            let room = Room::new()?;
            let path = room.file("report.docx");
            if existing {
                fs::write(&path, OLD)?;
            }
            let mut child = Command::new(std::env::current_exe()?)
                .args(["--exact", "storage::tests::killed_child", "--ignored"])
                .env("EOC_STORAGE_ROOM", &room.0)
                .env("EOC_STORAGE_STEP", format!("{step:?}"))
                .stdout(std::process::Stdio::null())
                .spawn()?;
            let started = Instant::now();
            while !room.0.join("reached").exists() {
                assert_eq!(child.try_wait()?, None, "{step:?}");
                assert!(started.elapsed() < Duration::from_secs(60), "{step:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
            let storage = room.storage()?;
            let bytes: [u8; 16] = fs::read(room.0.join("operation"))?
                .try_into()
                .map_err(debug)?;
            let operation = OperationId::from_bytes(bytes);
            let recorded = !matches!(step, Step::Authorize | Step::Record);
            assert_eq!(
                storage.query(operation)?,
                recorded.then_some(Lookup::InProgress),
                "{step:?}"
            );
            child.kill()?;
            child.wait()?;

            let committed = landed(step);
            let found = storage.resolve()?;
            assert_eq!(found.len(), usize::from(recorded), "{step:?}");
            for lookup in found {
                let found = settled(lookup);
                let expected = if committed {
                    Resolution::Committed
                } else {
                    Resolution::NotCommitted
                };
                assert_eq!(found.operation, operation);
                assert_eq!(found.resolution, expected, "{step:?}");
                assert_eq!(found.after, Some(Fingerprint::of(&new_bytes())));
                assert_eq!(found.before, existing.then(|| Fingerprint::of(OLD)));
            }
            if committed {
                assert!(fs::read(&path)? == new_bytes());
            } else {
                assert_eq!(path.exists(), existing);
                if existing {
                    assert_eq!(fs::read(&path)?, OLD);
                }
                storage.commit(save(&path)?, &NEVER).map_err(debug)?;
            }
            assert_eq!(room.names()?, ["report.docx"], "{step:?}");
        }
    }
    Ok(())
}

#[test]
fn an_unprovable_result_blocks_the_target_until_it_is_acknowledged() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    let write = save(&path)?;
    let operation = write.operation();
    let target = path.clone();
    once(Step::Published, move || {
        fs::remove_file(&target)?;
        fs::write(&target, OTHER)?;
        Err(io::Error::other("lost"))
    });
    let unknown = |result: Result<Receipt, CommitError>| {
        assert!(
            matches!(result, Err(CommitError::CommitUnknown { operation: o, .. }) if o == operation),
            "{result:?}"
        );
    };
    let blocked = |result: Result<Receipt, CommitError>| {
        assert!(
            matches!(result, Err(CommitError::Unsettled { operation: o, .. }) if o == operation),
            "{result:?}"
        );
    };
    unknown(storage.commit(write, &NEVER));
    blocked(storage.commit(save(&path)?, &NEVER));
    drop(storage);
    let storage = room.storage()?;
    blocked(storage.commit(save(&path)?, &NEVER));
    storage
        .commit(save(&room.file("elsewhere.docx"))?, &NEVER)
        .map_err(debug)?;
    let found = settled(storage.query(operation)?.unwrap());
    assert_eq!(found.resolution, Resolution::Unknown);
    assert_eq!(fs::read(&path)?, OTHER);
    storage.acknowledge(operation)?;
    assert_eq!(storage.query(operation)?, None);
    storage.commit(save(&path)?, &NEVER).map_err(debug)?;
    Ok(())
}

#[test]
fn a_document_waits_in_commit_unknown_until_the_record_settles_it() -> Outcome {
    use crate::{Access, FilePhase, SaveStateError, SaveTarget, Session};
    for landed in [true, false] {
        let room = Room::new()?;
        let storage = room.storage()?;
        let path = room.file("report.docx");
        let mut session = Session::default();
        let format = crate::DocumentApp::Doc.default_format();
        let id = session.create(format).map_err(debug)?;
        let first = session.document(id).and_then(|d| d.snapshot());
        let first = first.map_err(debug)?;
        let target = Target::new_file(&path).map_err(debug)?;
        let write = session.plan_write(&first, Purpose::TakeOver, target);
        let write = write.map_err(debug)?.ok_or("nothing to write")?;
        let save = session.begin_write(&write).map_err(debug)?.ok_or("save")?;
        let (from, aside) = (path.clone(), room.file("aside"));
        let moved = aside.clone();
        once(Step::Published, move || {
            fs::rename(from, moved)?;
            Err(io::Error::other("lost"))
        });
        let result = storage.commit(write, &NEVER);
        let operation = match &result {
            Err(CommitError::CommitUnknown { operation, .. }) => *operation,
            other => panic!("{other:?}"),
        };
        session.finish_write(id, save, &result).map_err(debug)?;
        let version = first.version();
        assert!(matches!(
            session.file_phase(id).map_err(debug)?,
            FilePhase::CommitUnknown { version: v, .. } if v == version
        ));
        assert_eq!(
            session.begin_save(&first, SaveTarget::NewFile),
            Err(SaveStateError::CommitUnknown(version))
        );
        let found = settled(storage.query(operation)?.ok_or("record")?);
        assert_eq!(found.resolution, Resolution::Unknown);
        session.finish_settled(id, save, &found).map_err(debug)?;
        assert!(session.saved_file(id).map_err(debug)?.is_none());

        if landed {
            fs::rename(&aside, &path)?;
            let found = settled(storage.query(operation)?.ok_or("record")?);
            assert_eq!(found.resolution, Resolution::Committed);
            session.finish_settled(id, save, &found).map_err(debug)?;
            let state = session.file_state(id).map_err(debug)?;
            assert_eq!(state.access, Access::Original);
            assert_eq!(state.saved, version);
            let bound = session.saved_file(id).map_err(debug)?.ok_or("bound")?;
            assert_eq!(bound.path(), fs::canonicalize(&path)?);
            session
                .observe_source(id, &File::open(&path)?)
                .map_err(debug)?;
        } else {
            let failed = crate::SaveOutcome::Failed(FileError::SourceChanged.into());
            session.finish_save(id, save, failed).map_err(debug)?;
            storage.acknowledge(operation)?;
            let state = session.file_state(id).map_err(debug)?;
            assert_eq!(state.phase, FilePhase::Conflict);
            assert_eq!(state.access, Access::NewFile);
        }
    }
    Ok(())
}

#[test]
fn an_external_change_before_the_lock_wins_and_our_bytes_go_to_a_copy() -> Outcome {
    type Change = fn(&Path) -> io::Result<()>;
    let cases: [(Step, ConflictReason, Change); 5] = [
        (Step::Hold, ConflictReason::Changed, |p| fs::write(p, OTHER)),
        (Step::Hold, ConflictReason::Replaced, |p| {
            let new = p.with_extension("new");
            fs::write(&new, OTHER)?;
            fs::rename(new, p)
        }),
        (Step::Hold, ConflictReason::Missing, |p| fs::remove_file(p)),
        (Step::Hold, ConflictReason::HardLinked, |p| {
            fs::hard_link(p, p.with_extension("link"))
        }),
        (Step::Replace, ConflictReason::Replaced, |p| {
            let new = p.with_extension("new");
            fs::write(&new, OTHER)?;
            fs::rename(new, p)
        }),
    ];
    for (step, reason, change) in cases {
        let room = Room::new()?;
        let storage = room.storage()?;
        let path = room.file("report.docx");
        fs::write(&path, OLD)?;
        let write = save(&path)?;
        let target = path.clone();
        once(step, move || change(&target));
        let found = conflict(storage.commit(write, &NEVER));
        assert_eq!(found.reason, reason);
        let kept = match reason {
            ConflictReason::Missing => None,
            ConflictReason::HardLinked => Some(OLD.to_vec()),
            _ => Some(OTHER.to_vec()),
        };
        assert_eq!(fs::read(&path).ok(), kept);
        assert!(!room.names()?.iter().any(|name| name.starts_with("~eoc")));

        let beside = room.file("report (ours).docx");
        let copy = found
            .write
            .into_copy(Target::new_file(&beside).map_err(debug)?)
            .map_err(debug)?;
        storage.commit(copy, &NEVER).map_err(debug)?;
        assert!(fs::read(&beside)? == new_bytes());
        assert_eq!(fs::read(&path).ok(), kept);
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn nobody_can_write_between_the_check_and_the_replacement() -> Outcome {
    use std::fs::OpenOptions;
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    let write = save(&path)?;
    let target = path.clone();
    once(Step::Replace, move || {
        assert!(OpenOptions::new().write(true).open(&target).is_err());
        assert!(fs::write(&target, OTHER).is_err());
        Ok(())
    });
    storage.commit(write, &NEVER).map_err(debug)?;
    assert!(fs::read(&path)? == new_bytes());

    let writer = OpenOptions::new().write(true).open(&path)?;
    let found = conflict(storage.commit(save(&path)?, &NEVER));
    assert_eq!(found.reason, ConflictReason::Busy);
    drop(writer);
    storage
        .commit(save(&path)?, &NEVER)
        .map_err(debug)
        .map(drop)
}

#[test]
fn a_new_file_never_replaces_one_that_appeared_meanwhile() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("new.docx");
    let write = save(&path)?;
    let target = path.clone();
    once(Step::Replace, move || fs::write(&target, OTHER));
    let found = conflict(storage.commit(write, &NEVER));
    assert_eq!(found.reason, ConflictReason::Appeared);
    assert_eq!(fs::read(&path)?, OTHER);
    assert_eq!(room.names()?, ["new.docx"]);
    assert_eq!(Target::new_file(&path).err(), Some(TargetError::Exists));
    Ok(())
}

#[test]
fn a_replaced_directory_is_a_conflict() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let folder = room.file("folder");
    fs::create_dir(&folder)?;
    let write = save(&folder.join("a.docx"))?;
    fs::rename(&folder, room.file("moved"))?;
    fs::create_dir(&folder)?;
    let found = conflict(storage.commit(write, &NEVER));
    assert_eq!(found.reason, ConflictReason::DirectoryChanged);
    assert_eq!(fs::read_dir(&folder)?.count(), 0);
    Ok(())
}

/// A removed disk looks like a missing folder or like the empty one under its mount.
#[cfg(unix)]
#[test]
fn a_temporary_file_stays_on_record_while_its_folder_is_away() -> Outcome {
    for covered in [false, true] {
        let room = Room::new()?;
        let storage = room.storage()?;
        let (folder, away) = (room.file("folder"), room.file("away"));
        fs::create_dir(&folder)?;
        fs::write(folder.join("a.docx"), b"old")?;
        let write = save(&folder.join("a.docx"))?;
        let (from, to) = (folder.clone(), away.clone());
        once(Step::Hold, move || {
            fs::rename(&from, &to)?;
            if covered {
                fs::create_dir(&from)?;
            }
            Ok(())
        });
        assert!(storage.commit(write, &NEVER).is_err());
        for _ in 0..2 {
            assert_eq!(room.records()?, 1);
            assert_eq!(fs::read_dir(&away)?.count(), 2);
            storage.resolve()?;
        }
        if covered {
            fs::remove_dir(&folder)?;
        }
        fs::rename(&away, &folder)?;
        storage.resolve()?;
        assert_eq!(room.records()?, 0);
        assert_eq!(fs::read_dir(&folder)?.count(), 1);
        assert_eq!(fs::read(folder.join("a.docx"))?, b"old");
    }
    Ok(())
}

#[test]
fn cancelling_works_before_the_commit_and_is_ignored_after_it_began() -> Outcome {
    for &step in STEPS {
        let room = Room::new()?;
        let storage = room.storage()?;
        let path = room.file("report.docx");
        fs::write(&path, OLD)?;
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        once(step, move || {
            flag.store(true, Ordering::Release);
            Ok(())
        });
        let result = storage.commit(save(&path)?, &cancel);
        let began = landed(step) || matches!(step, Step::Hold | Step::Replace);
        if began {
            result.map_err(debug)?;
            assert!(fs::read(&path)? == new_bytes());
        } else {
            assert!(matches!(result, Err(CommitError::Cancelled)), "{step:?}");
            assert_eq!(fs::read(&path)?, OLD);
            assert_eq!(room.records()?, 0);
        }
        assert_eq!(room.names()?, ["report.docx"]);
    }
    Ok(())
}

#[test]
fn an_older_revision_cannot_follow_a_newer_commit() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    let document = Document::new(Model::default()).map_err(debug)?;
    let old = document.snapshot().map_err(debug)?;
    let new = document
        .edit(old.version(), |tx| {
            tx.insert(Object::Paragraph("next".into())).map(drop)
        })
        .map_err(debug)?;
    let write = |snapshot: &Snapshot| {
        let target = pin(&path).map_err(debug)?;
        Write::copy(snapshot, new_bytes(), target).map_err(debug)
    };
    storage.commit(write(&new)?, &NEVER).map_err(debug)?;
    let result = storage.commit(write(&old)?, &NEVER);
    assert!(
        matches!(result, Err(CommitError::Superseded { committed }) if committed == new.version()),
        "{result:?}"
    );
    storage.commit(write(&new)?, &NEVER).map_err(debug)?;
    Ok(())
}

#[test]
fn competing_saves_of_one_pinned_version_commit_exactly_once() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    let writes = (0..6)
        .map(|i: u8| {
            let target = pin(&path).map_err(debug)?;
            let snapshot = snapshot().map_err(debug)?;
            Write::export(&snapshot, vec![i; 100_000], target).map_err(debug)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let results: Vec<_> = std::thread::scope(|scope| {
        let running: Vec<_> = writes
            .into_iter()
            .map(|write| scope.spawn(|| storage.commit(write, &NEVER)))
            .collect();
        running.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let mut committed = Vec::new();
    for result in results {
        match result {
            Ok(receipt) => committed.push(receipt.target().target().fingerprint),
            Err(CommitError::Conflict(_)) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    assert_eq!(committed, [Fingerprint::of(&fs::read(&path)?)]);
    assert_eq!(room.names()?, ["report.docx"]);
    Ok(())
}

#[test]
fn hard_links_need_consent_and_then_keep_the_old_version() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let (path, link) = (room.file("report.docx"), room.file("link.docx"));
    fs::write(&path, OLD)?;
    fs::hard_link(&path, &link)?;
    let found = conflict(storage.commit(save(&path)?, &NEVER));
    assert_eq!(found.reason, ConflictReason::HardLinked);
    let target = Target::existing(&path).map_err(debug)?;
    assert_eq!(target.links(), 2);
    let snapshot = snapshot().map_err(debug)?;
    let write = Write::export(&snapshot, new_bytes(), target.detach_hard_links()).map_err(debug)?;
    storage.commit(write, &NEVER).map_err(debug)?;
    assert!(fs::read(&path)? == new_bytes());
    assert_eq!(fs::read(&link)?, OLD);
    Ok(())
}

#[test]
fn a_torn_record_is_dropped_and_a_damaged_one_is_reported() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let records = room.0.join("records");
    let path = room.file("report.docx");
    storage.commit(save(&path)?, &NEVER).map_err(debug)?;
    let record = fs::read_dir(&records)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "eoc-commit"))
        .ok_or("no record")?;
    let mut data = fs::read(&record)?;
    fs::write(records.join("torn.eoc-commit"), &data[..60])?;
    fs::write(records.join("empty.eoc-commit"), b"")?;
    data[30] ^= 1;
    fs::write(&record, &data)?;
    assert_eq!(
        storage.resolve()?,
        [Lookup::Damaged(fs::canonicalize(&record)?)]
    );
    assert_eq!(room.records()?, 1);
    assert!(fs::read(&path)? == new_bytes());
    Ok(())
}

#[test]
fn a_read_only_file_is_not_replaced_through_its_directory() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    let original = fs::metadata(&path)?.permissions();
    let mut locked = original.clone();
    locked.set_readonly(true);
    fs::set_permissions(&path, locked)?;
    let result = storage.commit(save(&path)?, &NEVER);
    fs::set_permissions(&path, original)?;
    assert!(
        matches!(
            result,
            Err(CommitError::Io {
                step: Step::Authorize,
                kind: io::ErrorKind::PermissionDenied
            })
        ),
        "{result:?}"
    );
    assert_eq!(fs::read(&path)?, OLD);
    Ok(())
}

#[cfg(windows)]
#[test]
fn access_rules_attributes_streams_and_creation_time_survive_a_save() -> Outcome {
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .attributes(2)
        .open(&path)?
        .write_all(OLD)?;
    let mut stream = path.clone().into_os_string();
    stream.push(":Zone.Identifier");
    fs::write(&stream, b"[ZoneTransfer]\r\nZoneId=3\r\n")?;
    let grant = Command::new("icacls")
        .arg(&path)
        .args(["/grant", "*S-1-5-32-546:(R)", "/deny", "*S-1-5-32-546:(X)"])
        .output()?;
    assert!(grant.status.success());
    let rules = || Command::new("icacls").arg(&path).output();
    let (before, listed) = (fs::metadata(&path)?, rules()?.stdout);
    std::thread::sleep(Duration::from_millis(20));
    storage.commit(save(&path)?, &NEVER).map_err(debug)?;
    let after = fs::metadata(&path)?;
    assert_eq!(rules()?.stdout, listed);
    assert_eq!(after.file_attributes() & 2, 2);
    assert_eq!(after.created()?, before.created()?);
    assert!(after.modified()? > before.modified()?);
    assert_eq!(fs::read(&stream)?, b"[ZoneTransfer]\r\nZoneId=3\r\n");
    assert!(fs::read(&path)? == new_bytes());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_writer_arriving_after_the_check_undoes_the_exchange() -> Outcome {
    use std::os::unix::fs::OpenOptionsExt;
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    let write = save(&path)?;
    let target = path.clone();
    once(Step::Replace, move || {
        let opened = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&target);
        assert_eq!(opened.unwrap_err().kind(), io::ErrorKind::WouldBlock);
        Ok(())
    });
    let found = conflict(storage.commit(write, &NEVER));
    assert_eq!(found.reason, ConflictReason::Changed);
    assert_eq!(fs::read(&path)?, OLD);
    assert_eq!(room.names()?, ["report.docx"]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_external_version_displaced_before_a_fault_is_kept() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    let write = save(&path)?;
    let operation = write.operation();
    let target = path.clone();
    hook(move |step| match step {
        Step::Replace => {
            let new = target.with_extension("new");
            fs::write(&new, OTHER)?;
            fs::rename(new, &target)
        }
        Step::Displaced => Err(io::Error::other("injected")),
        _ => Ok(()),
    });
    let kept = match storage.commit(write, &NEVER) {
        Err(CommitError::CommitUnknown {
            operation: found,
            kept: Some(kept),
        }) if found == operation => kept,
        other => panic!("{other:?}"),
    };
    assert!(fs::read(&path)? == new_bytes());
    assert_eq!(fs::read(&kept)?, OTHER);
    let found = settled(storage.query(operation)?.unwrap());
    assert_eq!(
        (found.resolution, found.kept),
        (Resolution::Unknown, Some(kept.clone()))
    );
    storage.acknowledge(operation)?;
    assert_eq!(fs::read(&kept)?, OTHER);
    Ok(())
}

#[cfg(unix)]
#[test]
fn the_file_mode_survives_a_save() -> Outcome {
    use std::os::unix::fs::PermissionsExt;
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    fs::write(&path, OLD)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640))?;
    storage.commit(save(&path)?, &NEVER).map_err(debug)?;
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o7777, 0o640);
    assert!(fs::read(&path)? == new_bytes());
    Ok(())
}

#[cfg(windows)]
#[test]
fn a_cloud_placeholder_is_refused() -> Outcome {
    use std::fs::OpenOptions;
    use std::os::windows::fs::OpenOptionsExt;
    const OFFLINE: u32 = 0x1000;
    let room = Room::new()?;
    let path = room.file("cloud.docx");
    drop(
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .attributes(OFFLINE)
            .open(&path)?,
    );
    assert_eq!(
        Target::existing(&path).err(),
        Some(TargetError::CloudPlaceholder)
    );
    Ok(())
}

#[test]
fn unusual_names_and_long_paths_are_saved_in_place() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let mut deep = fs::canonicalize(room.file("."))?;
    for _ in 0..6 {
        deep.push("很长的 目录 名称 ".trim_end().repeat(6));
    }
    fs::create_dir_all(&deep)?;
    assert!(deep.as_os_str().len() > 260);
    for path in [room.file("季度 报告.docx"), deep.join("季度 报告.docx")] {
        storage.commit(save(&path)?, &NEVER).map_err(debug)?;
        fs::write(&path, OLD)?;
        storage.commit(save(&path)?, &NEVER).map_err(debug)?;
        assert!(fs::read(&path)? == new_bytes());
    }
    Ok(())
}

#[cfg(windows)]
#[test]
fn invalid_windows_names_are_refused() -> Outcome {
    let room = Room::new()?;
    for name in ["a:b.docx", "a?.docx", "a*.docx", "NUL"] {
        let mut path = room.file("").into_os_string();
        path.push(name);
        assert_eq!(
            Target::new_file(Path::new(&path)).err(),
            Some(TargetError::InvalidName),
            "{name}"
        );
    }
    Ok(())
}

#[test]
#[ignore = "needs a writable network directory in EOC_NETWORK_DIR"]
fn a_network_volume_creates_new_files_and_refuses_conditional_replacement() -> Outcome {
    let share = PathBuf::from(std::env::var("EOC_NETWORK_DIR")?);
    let room = Room::new()?;
    let storage = room.storage()?;
    let folder = share.join(format!("storage-{}", std::process::id()));
    fs::create_dir(&folder)?;
    let path = folder.join("report.docx");
    let result = (|| {
        assert!(sys::facts(&File::open(std::env::current_exe()?)?).is_ok());
        let receipt = storage.commit(save(&path)?, &NEVER).map_err(debug)?;
        assert_eq!(
            receipt.target().target().fingerprint,
            Fingerprint::of(&new_bytes())
        );
        assert!(fs::read(&path)? == new_bytes());
        fs::write(&path, OLD)?;
        let found = conflict(storage.commit(save(&path)?, &NEVER));
        assert_eq!(found.reason, ConflictReason::ConditionUnavailable);
        assert_eq!(fs::read(&path)?, OLD);
        let target = Target::new_file(&folder.join("ours.docx")).map_err(debug)?;
        let copy = found.write.into_copy(target).map_err(debug)?;
        storage.commit(copy, &NEVER).map_err(debug)?;

        let write = save(&folder.join("late.docx"))?;
        let late = folder.join("late.docx");
        once(Step::Replace, move || fs::write(late, OTHER));
        let found = conflict(storage.commit(write, &NEVER));
        assert_eq!(found.reason, ConflictReason::Appeared);
        once(Step::Published, || Err(io::Error::other("lost reply")));
        storage
            .commit(save(&folder.join("lost.docx"))?, &NEVER)
            .map_err(debug)?;
        assert_eq!(fs::read_dir(&folder)?.count(), 4);
        Ok(())
    })();
    fs::remove_dir_all(&folder)?;
    result
}

mod batch;

/// Commit in a task whose cancellation arrives at `step`, on an engine with one slot.
fn cancelled_at(
    step: Step,
    storage: Storage,
    write: Write,
) -> (Cancellation, Result<Receipt, TaskError<CommitError>>) {
    let engine = Engine::new(Limits {
        parallelism: std::num::NonZeroUsize::MIN,
        ..Limits::default()
    })
    .unwrap();
    let (send, own) = mpsc::channel::<Canceller>();
    let (told, answer) = mpsc::channel();
    let task = engine
        .submit(Queue::Standard, move |context| {
            let canceller = own.recv().unwrap();
            once(step, move || {
                told.send(canceller.cancel()).unwrap();
                Ok(())
            });
            storage
                .commit(write, context.cancel_flag())
                .map_err(|error| match error {
                    CommitError::Cancelled => TaskError::Cancelled,
                    error => TaskError::Failed(error),
                })
        })
        .unwrap();
    send.send(task.canceller()).unwrap();
    let result = task.wait();
    (answer.recv().unwrap(), result)
}

#[test]
fn a_cancelled_task_leaves_the_old_file_or_reports_the_new_one() -> Outcome {
    for step in [
        Step::Create,
        Step::Flush,
        Step::Arm,
        Step::Hold,
        Step::Replace,
    ] {
        let room = Room::new()?;
        let path = room.file("report.docx");
        fs::write(&path, OLD)?;
        let inside = matches!(step, Step::Hold | Step::Replace);
        let (answer, result) = cancelled_at(step, room.storage()?, save(&path)?);
        if inside {
            assert_eq!(answer, Cancellation::Committing, "{step:?}");
            let receipt = result.map_err(debug)?;
            assert_eq!(
                receipt.target().target().fingerprint,
                Fingerprint::of(&new_bytes())
            );
            assert!(fs::read(&path)? == new_bytes());
        } else {
            assert_eq!(answer, Cancellation::Requested, "{step:?}");
            assert!(matches!(result, Err(TaskError::Cancelled)), "{step:?}");
            assert_eq!(fs::read(&path)?, OLD);
            assert!(room.storage()?.resolve()?.is_empty());
        }
        assert_eq!(room.names()?, ["report.docx"]);
    }
    Ok(())
}

#[test]
fn a_commit_gives_the_only_slot_to_other_work_while_it_waits_for_the_disk() -> Outcome {
    let room = Room::new()?;
    let (storage, write) = (room.storage()?, save(&room.file("report.docx"))?);
    let engine = Engine::new(Limits {
        parallelism: std::num::NonZeroUsize::MIN,
        ..Limits::default()
    })
    .map_err(debug)?;
    let (done, seen) = mpsc::channel();
    let commit = engine
        .submit(Queue::Standard, move |context| {
            // Returns only because another task ran on the slot this one gave up.
            once(Step::Flush, move || {
                let wait = seen.recv_timeout(Duration::from_secs(60));
                wait.map_err(|_| io::ErrorKind::TimedOut.into())
            });
            storage
                .commit(write, context.cancel_flag())
                .map_err(TaskError::Failed)
        })
        .map_err(debug)?;
    let other = engine
        .submit::<(), ()>(Queue::Background, move |_| {
            done.send(()).unwrap();
            Ok(())
        })
        .map_err(debug)?;
    commit.wait().map_err(debug)?;
    other.wait().map_err(debug)?;
    assert_eq!(engine.scheduler().stats().peak, 1);
    Ok(())
}

/// Keeps a file in use as the system sees it: an open writer on Linux, a lock on macOS.
#[cfg(unix)]
fn occupy(path: &Path) -> io::Result<File> {
    let file = fs::OpenOptions::new().write(true).open(path)?;
    #[cfg(target_os = "macos")]
    file.lock()?;
    Ok(file)
}

/// A process that is being started holds such a copy of a closed handle for a moment.
#[cfg(unix)]
#[test]
fn a_file_that_is_in_use_for_a_moment_is_saved_and_a_real_writer_still_wins() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let path = room.file("report.docx");
    for (held_ms, text, reason) in [
        (60, None, None),
        (60, Some(OTHER), Some(ConflictReason::Changed)),
        (60_000, None, Some(ConflictReason::Busy)),
    ] {
        fs::write(&path, OLD)?;
        let write = save(&path)?;
        let target = path.clone();
        let (ended, end) = mpsc::channel();
        let (kept, keeper) = mpsc::channel();
        once(Step::Hold, move || {
            let mut file = occupy(&target)?;
            kept.send(std::thread::spawn(move || {
                end.recv_timeout(Duration::from_millis(held_ms)).ok();
                let written = text.map_or(Ok(()), |text| {
                    file.set_len(0)?;
                    io::Write::write_all(&mut file, text)
                });
                drop(file);
                written
            }))
            .unwrap();
            Ok(())
        });
        let began = Instant::now();
        let result = storage.commit(write, &NEVER);
        let took = began.elapsed();
        ended.send(()).ok();
        keeper.recv()?.join().unwrap()?;
        match reason {
            None => {
                result.map_err(debug)?;
                assert!(fs::read(&path)? == new_bytes());
            }
            Some(reason) => {
                assert_eq!(conflict(result).reason, reason, "{held_ms}");
                assert_eq!(fs::read(&path)?, text.unwrap_or(OLD));
            }
        }
        // A user who saves a file that is really in use is not kept waiting.
        assert!(took < Duration::from_secs(20), "{took:?}");
        assert_eq!(room.names()?, ["report.docx"]);
        assert_eq!(room.records()?, usize::from(reason.is_none()));
        for found in storage.resolve()? {
            storage.acknowledge(settled(found).operation)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_result_can_be_acknowledged_while_other_threads_start_processes() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| -> Outcome {
        for _ in 0..4 {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    // A started process holds a copy of every open handle until it runs its program.
                    if let Ok(mut child) = Command::new("true").spawn() {
                        child.wait().ok();
                    }
                }
            });
        }
        let result = (0..300).try_for_each(|n| {
            let path = room.file(&format!("{n}.docx"));
            let target = Target::new_file(&path).map_err(debug)?;
            let write = Write::export(&snapshot().map_err(debug)?, vec![1; 9], target);
            let receipt = storage
                .commit(write.map_err(debug)?, &NEVER)
                .map_err(debug)?;
            storage
                .acknowledge(receipt.operation())
                .map_err(|e| format!("{n}: {e:?}").into())
        });
        done.store(true, Ordering::Relaxed);
        result
    })
}
