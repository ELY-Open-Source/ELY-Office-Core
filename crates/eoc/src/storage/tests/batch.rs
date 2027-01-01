use std::io::Write as _;

use super::*;
use crate::export::batch::{File as Page, Part, Sink as _};

fn nth(step: Step, count: usize, run: impl FnOnce() -> io::Result<()> + 'static) {
    let (mut seen, mut run) = (0, Some(run));
    hook(move |now| {
        if now == step {
            seen += 1;
            if seen == count
                && let Some(run) = run.take()
            {
                return run();
            }
        }
        Ok(())
    });
}

type Named = (Target, Version);

fn sink<'a>(
    storage: &'a Storage,
    room: &Room,
) -> Result<BatchSink<'a, impl FnMut(Page) -> Result<Named, TargetError> + use<>>, ModelError> {
    let (folder, version) = (room.file("."), snapshot()?.version());
    Ok(BatchSink::new(storage, move |file: Page| {
        let Part::Page(page) = file.part else {
            return Err(TargetError::InvalidName);
        };
        let path = folder.join(format!("{}-{page}.png", file.item));
        Ok((Target::new_file(&path)?, version))
    }))
}

fn put<N>(sink: &mut BatchSink<'_, N>, item: usize, page: u32) -> Result<(), BatchError>
where
    N: FnMut(Page) -> Result<Named, TargetError>,
{
    let mut stream = sink.open(Page {
        item,
        part: Part::Page(page),
    })?;
    let written = stream.write_all(&bytes(page));
    if let Err(error) = written {
        return Err(BatchError::Io {
            step: Step::Write,
            kind: error.kind(),
        });
    }
    sink.close(stream)
}

fn bytes(page: u32) -> Vec<u8> {
    vec![page as u8; 70_000]
}

fn held(room: &Room) -> io::Result<Vec<String>> {
    let mut names: Vec<_> = fs::read_dir(room.0.join("records"))?
        .map(|e| Ok(e?.file_name().to_string_lossy().into_owned()))
        .collect::<io::Result<_>>()?;
    names.retain(|name| name != "eoc-records.lock");
    Ok(names)
}

#[test]
fn a_fault_in_the_second_file_publishes_none_of_the_item() -> Outcome {
    for step in [
        Step::Record,
        Step::Create,
        Step::Write,
        Step::Flush,
        Step::Verify,
        Step::Arm,
        Step::Replace,
        Step::Published,
    ] {
        let room = Room::new()?;
        let storage = room.storage()?;
        let mut sink = sink(&storage, &room).map_err(debug)?;
        put(&mut sink, 0, 1).map_err(debug)?;
        sink.commit(0).map_err(debug)?;

        nth(step, 2, || Err(io::ErrorKind::StorageFull.into()));
        let staged = (1..=3).try_for_each(|page| put(&mut sink, 1, page));
        let result = match staged {
            Ok(()) => sink.commit(1),
            Err(error) => {
                sink.discard(1).map_err(debug)?;
                Err(error)
            }
        };
        HOOK.set(None);
        if step == Step::Published {
            result.map_err(debug)?;
            assert_eq!(room.names()?, ["0-1.png", "1-1.png", "1-2.png", "1-3.png"]);
            assert_eq!(fs::read(room.file("1-2.png"))?, bytes(2));
        } else {
            assert!(
                matches!(result, Err(BatchError::Io { step: s, kind: io::ErrorKind::StorageFull }) if s == step),
                "{step:?} {result:?}"
            );
            assert_eq!(room.names()?, ["0-1.png"], "{step:?}");
        }
        assert!(held(&room)?.is_empty(), "{step:?}");
        put(&mut sink, 2, 1).map_err(debug)?;
        sink.commit(2).map_err(debug)?;
        assert_eq!(fs::read(room.file("2-1.png"))?, bytes(1));
    }
    Ok(())
}

#[test]
fn a_late_conflict_takes_back_published_files_but_never_a_changed_one() -> Outcome {
    for changed in [false, true] {
        let room = Room::new()?;
        let storage = room.storage()?;
        let mut sink = sink(&storage, &room).map_err(debug)?;
        for page in 1..=4 {
            put(&mut sink, 0, page).map_err(debug)?;
        }
        let (first, third) = (room.file("0-1.png"), room.file("0-3.png"));
        nth(Step::Replace, 3, move || {
            if changed {
                fs::write(first, OTHER)?;
            }
            fs::write(third, OTHER)
        });
        let result = sink.commit(0);
        HOOK.set(None);
        let appeared = |error: &BatchError| {
            matches!(error, BatchError::Conflict { reason: ConflictReason::Appeared, path }
                if path.ends_with("0-3.png"))
        };
        if changed {
            let operations = match result {
                Err(BatchError::CommitUnknown { operations, cause }) if appeared(&cause) => {
                    operations
                }
                other => panic!("{other:?}"),
            };
            assert_eq!(operations.len(), 1);
            let found = settled(storage.query(operations[0])?.ok_or("record")?);
            assert_eq!(found.resolution, Resolution::Unknown);
            assert_eq!(found.path, fs::canonicalize(room.file("0-1.png"))?);
            assert_eq!(fs::read(&found.path)?, OTHER);
            assert_eq!(room.names()?, ["0-1.png", "0-3.png"]);
            storage.acknowledge(operations[0])?;
        } else {
            assert!(
                matches!(&result, Err(error) if appeared(error)),
                "{result:?}"
            );
            assert_eq!(room.names()?, ["0-3.png"]);
        }
        assert_eq!(fs::read(room.file("0-3.png"))?, OTHER);
        assert!(held(&room)?.is_empty());
    }
    Ok(())
}

#[test]
fn an_abandoned_sink_removes_its_unpublished_files() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let mut sink = sink(&storage, &room).map_err(debug)?;
    put(&mut sink, 0, 1).map_err(debug)?;
    assert_eq!(storage.resolve()?, [Lookup::InProgress]);
    assert_eq!(room.names()?.len(), 1);
    assert!(!room.file("0-1.png").exists());
    drop(sink);
    assert!(room.names()?.is_empty());
    assert!(held(&room)?.is_empty());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_long_item_does_not_keep_a_handle_for_each_file() -> Outcome {
    let room = Room::new()?;
    let storage = room.storage()?;
    let mut sink = sink(&storage, &room).map_err(debug)?;
    for page in 1..=60 {
        put(&mut sink, 0, page).map_err(debug)?;
    }
    let mut ours = 0;
    for entry in fs::read_dir("/proc/self/fd")? {
        let target = fs::read_link(entry?.path()).unwrap_or_default();
        ours += usize::from(target.starts_with(fs::canonicalize(&room.0)?));
    }
    assert_eq!(ours, 1);
    sink.commit(0).map_err(debug)?;
    assert_eq!(room.names()?.len(), 60);
    Ok(())
}

#[test]
#[ignore = "started and killed by a_batch_killed_halfway_is_settled_file_by_file"]
fn killed_batch() -> Outcome {
    let room = std::mem::ManuallyDrop::new(Room(std::env::var("EOC_STORAGE_ROOM")?.into()));
    let wanted = std::env::var("EOC_STORAGE_STEP")?;
    let marker = room.0.join("reached");
    let mut seen = 0;
    hook(move |step| {
        seen += usize::from(format!("{step:?}") == wanted);
        if seen == 2 {
            fs::write(&marker, b"")?;
            loop {
                std::thread::park();
            }
        }
        Ok(())
    });
    let storage = room.storage()?;
    let mut sink = sink(&storage, &room).map_err(debug)?;
    for page in 1..=3 {
        put(&mut sink, 0, page).map_err(debug)?;
    }
    sink.commit(0).map_err(debug)?;
    Err("the step was never reached".into())
}

/// Start a batch of three files that waits for its end at the second pass through a step.
fn stopped_at(room: &Room, step: Step) -> io::Result<std::process::Child> {
    let mut child = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "storage::tests::batch::killed_batch",
            "--ignored",
        ])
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
    Ok(child)
}

#[test]
fn an_item_killed_while_it_is_published_names_exactly_the_files_in_place() -> Outcome {
    for (step, landed) in [
        (Step::Arm, None),
        (Step::Replace, Some(1)),
        (Step::Published, Some(2)),
        // Every file is in place here and the first record is already gone.
        (Step::Finish, Some(3)),
    ] {
        for asked_first in [true, false] {
            let room = Room::new()?;
            let mut child = stopped_at(&room, step)?;
            let storage = room.storage()?;
            assert!(storage.interrupted_items()?.is_empty(), "{step:?}");
            child.kill()?;
            child.wait()?;
            if !asked_first {
                storage.resolve()?;
            }
            let found = storage.interrupted_items()?;
            let Some(landed) = landed else {
                assert!(found.is_empty());
                storage.resolve()?;
                assert!(room.names()?.is_empty());
                continue;
            };
            let folder = fs::canonicalize(room.file("."))?;
            let files = |pages: std::ops::RangeInclusive<u32>| -> Vec<_> {
                pages
                    .map(|page| folder.join(format!("0-{page}.png")))
                    .collect()
            };
            let expected = InterruptedItem {
                published: files(1..=landed),
                missing: files(landed + 1..=3),
                unknown: Vec::new(),
            };
            let [(group, item)] = &found[..] else {
                panic!("{step:?} {found:?}");
            };
            assert_eq!(*item, expected, "{step:?}");
            assert_eq!(storage.interrupted_items()?, found, "{step:?}");
            storage.acknowledge_item(*group)?;
            assert!(storage.interrupted_items()?.is_empty());
            assert!(held(&room)?.is_empty(), "{step:?}");
            assert_eq!(room.names()?.len(), landed as usize);
        }
    }
    Ok(())
}

#[test]
fn a_batch_killed_halfway_is_settled_file_by_file() -> Outcome {
    for (step, recorded, landed) in [
        (Step::Write, 2, 0),
        (Step::Arm, 2, 0),
        (Step::Replace, 3, 1),
        (Step::Published, 3, 2),
    ] {
        let room = Room::new()?;
        let mut child = stopped_at(&room, step)?;
        let storage = room.storage()?;
        let alive = storage.resolve()?;
        assert_eq!(alive.len(), recorded, "{step:?}");
        assert!(alive.iter().all(|found| *found == Lookup::InProgress));
        child.kill()?;
        child.wait()?;

        let found: Vec<_> = storage.resolve()?.into_iter().map(settled).collect();
        assert_eq!(found.len(), recorded, "{step:?}");
        let mut committed: Vec<_> = found
            .iter()
            .filter(|f| f.resolution == Resolution::Committed)
            .filter_map(|f| Some(f.path.file_name()?.to_string_lossy().into_owned()))
            .collect();
        committed.sort();
        let expected: Vec<_> = (1..=landed).map(|page| format!("0-{page}.png")).collect();
        assert_eq!(committed, expected, "{step:?}");
        assert!(found.iter().all(|f| f.resolution != Resolution::Unknown));
        assert_eq!(room.names()?, expected, "{step:?}");
        for f in &found {
            storage.acknowledge(f.operation)?;
        }
        assert!(held(&room)?.is_empty(), "{step:?}");
    }
    Ok(())
}
