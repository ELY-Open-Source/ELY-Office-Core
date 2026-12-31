use std::cell::Cell;
use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eoc::model::Object;
use eoc::recovery::{
    BranchState, Error, FORMAT_VERSION, Fault, Hooks, Limits, PointKind, Schedule, Verdict,
};
use eoc::{Conformance, FileFormat, Session};

use super::common::*;

const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);
const DAY: u64 = 24 * 3600 * 1000;

/// Paragraphs that do not compress away, so sizes on disk follow the content.
fn fill(session: &Session<'_>, id: eoc::model::DocumentId, count: usize) -> Result {
    let document = session.document(id)?;
    let base = document.snapshot()?;
    let mut seed = 99u64;
    document.edit(base.version(), |tx| {
        for _ in 0..count {
            let line: String = (0..120)
                .map(|_| {
                    seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
                    char::from(b'a' + ((seed >> 57) % 26) as u8)
                })
                .collect();
            tx.insert(Object::Paragraph(line))?;
        }
        Ok(())
    })?;
    Ok(())
}

#[test]
fn one_edit_adds_little_and_every_time_and_byte_is_measured() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    fill(&session, id, 6000)?;
    let log = start(&session, id, &store)?;
    let base = point(&session, &log)?;
    assert_eq!(base.kind, PointKind::Base);
    let before: u64 = files(&folder.branch(log.branch()))
        .iter()
        .map(|path| fs::metadata(path).unwrap().len())
        .sum();

    set_text(&session, id, "a single line")?;
    let snapshot = session.document(id)?.snapshot()?;
    let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
    let schedule = Schedule {
        first_edit_ms: 5_000,
        due_ms: 15_000,
        queued_ms: 15_040,
    };
    let now = Cell::new(15_100);
    let tick = || now.replace(now.get() + 250);
    let hooks = Hooks {
        progress: &|_| {},
        monotonic_ms: &tick,
        wall_ms: &|| 1,
    };
    let next = log.write(&capture, schedule, hooks, &NEVER)?;
    assert_eq!(next.kind, PointKind::Increment);
    assert_eq!(next.schedule, schedule);
    assert_eq!((next.started_ms, next.durable_ms), (15_100, 15_350));
    assert_eq!((next.lateness_ms(), next.exposure_ms()), (350, 10_350));
    assert_eq!(next.version, snapshot.version());
    let after: u64 = files(&folder.branch(log.branch()))
        .iter()
        .map(|path| fs::metadata(path).unwrap().len())
        .sum();
    assert_eq!(next.new_bytes, after - before);
    assert!(next.new_bytes * 4 < base.new_bytes, "{base:?} {next:?}");
    assert!(next.stored_bytes <= after && next.peak_bytes >= next.stored_bytes);
    assert!(matches!(
        log.write(&capture, schedule, hooks, &NEVER),
        Err(Error::Superseded { .. })
    ));
    log.release()?;
    assert_eq!(rebuilt(&store, log.branch())?, "a single line");
    Ok(())
}

#[test]
fn twenty_points_remain_and_the_newest_never_depends_on_a_deleted_one() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    let branch = folder.branch(log.branch());
    for round in 1..=25 {
        set_text(&session, id, &format!("round {round}"))?;
        let written = point(&session, &log)?;
        assert_eq!(written.retention.failure, None);
        assert_eq!(parts(&branch, "point").len(), round.min(20));
    }
    log.release()?;
    // Remove every older generation by hand as well.
    let points = parts(&branch, "point");
    for old in &points[..19] {
        fs::remove_file(old).unwrap();
    }
    assert_eq!(rebuilt(&store, log.branch())?, "round 25");
    Ok(())
}

#[test]
fn expired_points_go_but_the_last_valid_one_stays() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    let branch = folder.branch(log.branch());
    let write = |text: &str, wall| {
        let snapshot = set_text(&session, id, text)?;
        let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
        write_at(&log, &capture, wall)
    };
    write("day 0", 0)?;
    write("day 6", 6 * DAY)?;
    assert_eq!(write("day 7", 7 * DAY)?.retention.removed_points, 0);
    assert_eq!(write("day 8", 8 * DAY)?.retention.removed_points, 1);
    log.release()?;

    // The newest point is broken, so the one before it is the last valid one.
    let points = parts(&branch, "point");
    truncate(points.last().unwrap());
    let cleaned = store.clean(&Limits::default(), 100 * DAY).unwrap();
    assert_eq!((cleaned.points, cleaned.branches), (1, 0));
    assert!(cleaned.failures.is_empty());
    assert_eq!(rebuilt(&store, log.branch())?, "day 7");
    Ok(())
}

#[test]
fn a_size_limit_removes_old_points_and_refuses_rather_than_losing_the_last() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let limit = 300_000;
    let limits = Limits {
        bytes: Some(limit),
        ..Limits::default()
    };
    let log = session.start_recovery(id, &store, None, None, limits)?;
    fill(&session, id, 1500)?;
    let base = point(&session, &log)?;
    assert!(base.stored_bytes < limit, "{base:?}");
    let mut removed = 0;
    for round in 0..12 {
        set_text(&session, id, &format!("round {round}"))?;
        let written = point(&session, &log)?;
        removed += written.retention.removed_points;
        assert!(written.stored_bytes <= limit, "{written:?}");
    }
    assert!(removed > 0);
    fill(&session, id, 6000)?;
    let refused = point(&session, &log);
    assert!(
        matches!(refused, Err(Error::Capacity { needed, limit: l }) if needed > l && l == limit)
    );
    assert!(parts(&folder.branch(log.branch()), "tmp").is_empty());
    log.release()?;
    assert_eq!(rebuilt(&store, log.branch())?, "round 11");
    Ok(())
}

#[test]
fn damage_in_the_newest_write_falls_back_to_the_point_before() -> Result {
    type Damage = fn(&std::path::Path);
    let cases: [(&str, Damage); 5] = [
        ("point truncated", |b| {
            truncate(parts(b, "point").last().unwrap())
        }),
        ("pack truncated", |b| {
            truncate(parts(b, "pack").last().unwrap())
        }),
        ("pack missing", |b| {
            fs::remove_file(parts(b, "pack").last().unwrap()).unwrap();
        }),
        ("block changed", |b| {
            flip(parts(b, "pack").last().unwrap(), 9)
        }),
        ("point empty", |b| {
            fs::write(parts(b, "point").last().unwrap(), []).unwrap();
        }),
    ];
    for (name, damage) in cases {
        let folder = Folder::new();
        let store = folder.store();
        let mut session = Session::default();
        let id = session.create(DOCX)?;
        let log = start(&session, id, &store)?;
        set_text(&session, id, "valid")?;
        point(&session, &log)?;
        set_text(&session, id, "newest")?;
        point(&session, &log)?;
        log.release()?;
        damage(&folder.branch(log.branch()));
        let found = finding(&store, log.branch())?;
        assert_eq!(found.verdict, Verdict::Recover, "{name}");
        assert_eq!(found.damaged.len(), 1, "{name}");
        assert_eq!(found.point.unwrap().revision, 1, "{name}");
        assert_eq!(rebuilt(&store, log.branch())?, "valid", "{name}");
    }
    Ok(())
}

#[test]
fn the_writer_replaces_blocks_that_vanished_while_it_was_running() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    set_text(&session, id, "one")?;
    point(&session, &log)?;
    for pack in parts(&folder.branch(log.branch()), "pack") {
        fs::remove_file(pack).unwrap();
    }
    set_text(&session, id, "two")?;
    point(&session, &log)?;
    log.release()?;
    assert_eq!(rebuilt(&store, log.branch())?, "two");
    Ok(())
}

#[test]
fn files_of_a_later_release_are_reported_and_left_untouched() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    set_text(&session, id, "later")?;
    point(&session, &log)?;
    log.release()?;
    let directory = folder.branch(log.branch());
    let version = FORMAT_VERSION + 1;
    for path in files(&directory) {
        let mut bytes = fs::read(&path).unwrap();
        if bytes.len() > 10 {
            bytes[8..10].copy_from_slice(&version.to_le_bytes());
            fs::write(&path, bytes).unwrap();
        }
    }
    let before: Vec<_> = files(&directory)
        .iter()
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
    let fault = Fault::Unsupported { version };
    let listed = store.branches().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, BranchState::Faulty(fault));
    assert_eq!(finding(&store, log.branch()), Err(Error::Fault(fault)));
    assert_eq!(store.discard_faulty(log.branch()), Err(Error::Fault(fault)));
    let limits = Limits {
        points: 1,
        age: Duration::ZERO,
        bytes: Some(1),
    };
    store.clean(&limits, u64::MAX).unwrap();
    for (path, bytes) in before {
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    Ok(())
}

#[test]
fn cancelling_leaves_nothing_behind_and_a_closed_log_takes_no_more() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    set_text(&session, id, "kept")?;
    point(&session, &log)?;
    let before = files(&folder.0);

    let snapshot = set_text(&session, id, "cancelled")?;
    let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
    // The first clock reading falls after the write has started.
    let cancel = AtomicBool::new(false);
    let trip = || {
        cancel.store(true, Ordering::Release);
        0
    };
    let hooks = Hooks {
        progress: &|_| {},
        monotonic_ms: &trip,
        wall_ms: &|| 0,
    };
    assert_eq!(
        log.write(&capture, DUE, hooks, &cancel),
        Err(Error::Cancelled)
    );
    assert_eq!(files(&folder.0), before);

    let other = session.create(DOCX)?;
    let foreign = set_text(&session, other, "other")?;
    assert_eq!(
        session.capture_recovery(&log, &foreign, None).err(),
        Some(Error::WrongDocument)
    );
    let second = start(&session, id, &store)?;
    assert_eq!(write_at(&second, &capture, 0), Err(Error::WrongDocument));

    session.close(id)?;
    log.release()?;
    assert_eq!(write_at(&log, &capture, 0), Err(Error::Closed));
    assert_eq!(log.release(), Err(Error::Closed));
    assert_eq!(files(&folder.0), before);
    // A handle of the closed document reaches neither the recovered copy nor a new document.
    let restored = inspect(&store, log.branch())?.restore(&mut session, None)?;
    assert_ne!(restored.document, id);
    assert!(session.document(id).is_err());
    assert!(session.capture_recovery(&log, &snapshot, None).is_err());
    assert_eq!(text(&session, restored.document)?, "kept");
    Ok(())
}

#[test]
fn closing_stops_a_write_that_has_not_reached_its_commit() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    set_text(&session, id, "kept")?;
    point(&session, &log)?;
    let snapshot = set_text(&session, id, "late")?;
    let capture = session.capture_recovery(&log, &snapshot, None)?.unwrap();
    let running = std::sync::Barrier::new(2);
    let (written, released) = std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let wait = || {
                running.wait();
                std::thread::sleep(Duration::from_millis(300));
                0
            };
            let hooks = Hooks {
                progress: &|_| {},
                monotonic_ms: &wait,
                wall_ms: &|| 0,
            };
            log.write(&capture, DUE, hooks, &NEVER)
        });
        running.wait();
        let released = log.release();
        (writer.join().unwrap(), released)
    });
    assert_eq!(written, Err(Error::Closed));
    released?;
    assert!(parts(&folder.branch(log.branch()), "tmp").is_empty());
    assert_eq!(rebuilt(&store, log.branch())?, "kept");
    Ok(())
}

#[test]
fn the_last_reader_removes_a_decided_branch() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let log = start(&session, id, &store)?;
    let directory = folder.branch(log.branch());
    for text in ["one", "two", "three"] {
        set_text(&session, id, text)?;
        point(&session, &log)?;
    }
    let first = inspect(&store, log.branch())?;
    let second = inspect(&store, log.branch())?;
    assert!(matches!(
        inspect(&store, log.branch())?.discard(),
        Err(Error::InUse)
    ));
    log.discard()?;
    assert!(directory.exists());
    assert_eq!(finding(&store, log.branch()), Err(Error::NothingToRecover));
    assert!(store.branches().unwrap().is_empty());
    drop(first);
    assert!(directory.exists());
    let mut session = Session::default();
    let restored = second.restore(&mut session, None)?;
    assert_eq!(text(&session, restored.document)?, "three");
    drop(second);
    assert!(!directory.exists());
    Ok(())
}

#[test]
fn a_reader_postpones_the_removal_of_older_points() -> Result {
    let folder = Folder::new();
    let store = folder.store();
    let mut session = Session::default();
    let id = session.create(DOCX)?;
    let limits = Limits {
        points: 1,
        ..Limits::default()
    };
    let log = session.start_recovery(id, &store, None, None, limits)?;
    set_text(&session, id, "one")?;
    point(&session, &log)?;
    let reader = inspect(&store, log.branch())?;
    set_text(&session, id, "two")?;
    assert!(point(&session, &log)?.retention.postponed);
    let mut other = Session::default();
    let old = reader.restore(&mut other, None)?;
    assert_eq!(text(&other, old.document)?, "one");
    drop(reader);
    set_text(&session, id, "three")?;
    let written = point(&session, &log)?;
    assert_eq!(written.retention.removed_points, 2);
    assert_eq!(parts(&folder.branch(log.branch()), "point").len(), 1);
    log.release()
}
