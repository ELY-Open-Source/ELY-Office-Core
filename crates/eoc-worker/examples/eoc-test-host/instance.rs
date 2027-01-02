use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eoc::desk::{Answer, Command, Query, Question, Request};
use eoc::model::ObjectId;
use eoc::recovery::Limits;
use eoc::{Autosave, EditTarget, SaveTarget, Session};
use eoc_worker::{
    BATCH_REVISIONS, Clocks, Custody, DocumentApp::Doc, Error, ErrorCode, IdlePool, Instance,
    KeptEvent, SessionKey, Start, Worker, local_handshake,
};
use serde_json::json;

use super::common::stop_own_child;
use super::paper::{self, DOCX, objects, request, run, write};
use super::{Case, Failure, Outcome, check, invalid};

/// The private directories of one case, removed again at its end.
struct Room {
    root: PathBuf,
    clock: Cell<u64>,
}

impl Room {
    fn new(name: &str) -> Result<Self, Failure> {
        // The replay starts this program without any environment that could name a folder.
        let room = format!("room-{name}-{}", std::process::id());
        let root = std::env::current_exe()?.with_file_name(room);
        fs::create_dir(&root)?;
        Ok(Self {
            root,
            clock: Cell::new(0),
        })
    }

    fn start<'a>(&self, pool: &'a IdlePool, name: &str) -> Result<Instance<'a>, Failure> {
        let (records, points) = (self.root.join(name), self.root.join("points"));
        let custody = Custody::open(&records, &points, Limits::default())?;
        Ok(Instance::start(pool, Doc, custody)?)
    }

    /// Writes a recovery point of every document that changed and returns how many there were.
    fn points(&self, app: &mut Instance<'_>) -> Result<usize, Failure> {
        let mut written = 0;
        for step in [0, Autosave::RECOVERY_INTERVAL_MS] {
            self.clock.set(self.clock.get() + step);
            let clock = self.clock.get();
            let clocks = Clocks {
                monotonic_ms: Arc::new(move || clock),
                wall_ms: Arc::new(move || clock),
            };
            let mut events = app.poll(&clocks)?;
            events.extend(app.finish_work(&clocks)?);
            for (_, event) in events {
                check(
                    matches!(event, KeptEvent::Point(Ok(_))),
                    "point",
                    "not_written",
                )?;
                written += 1;
            }
        }
        Ok(written)
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.root) {
            eprintln!("stage=cleanup os={:?}", error.raw_os_error());
        }
    }
}

fn blank() -> Result<Vec<u8>, Failure> {
    let mut session = Session::default();
    let encoded = session.create(DOCX).and_then(|id| {
        let snapshot = session.document(id)?.snapshot()?;
        session.encode(&snapshot, SaveTarget::NewFile)
    });
    encoded.map_err(|error| Failure {
        stage: "blank",
        code: format!("{error:?}"),
    })
}

fn pid(app: &Instance<'_>) -> Result<u32, Failure> {
    app.pid()
        .ok_or_else(|| Failure::assertion("instance", "no_pid"))
}

fn edit(app: &mut Instance<'_>, key: SessionKey, command: Command) -> Result<u64, Failure> {
    let request = request(app.revision(key)?, command);
    Ok(app.apply(key, &request)?.version.revision)
}

fn insert(app: &mut Instance<'_>, key: SessionKey, value: usize) -> Result<u64, Failure> {
    let request: Request = write(app.revision(key)?, &value.to_string());
    Ok(app.apply(key, &request)?.version.revision)
}

/// The added lines of a document, which starts with one empty paragraph.
fn lines(app: &mut Instance<'_>, key: SessionKey) -> Result<Vec<String>, Failure> {
    let mut ask = |query| -> Result<Answer, Failure> {
        let basis = eoc::desk::Basis::revision(app.revision(key)?);
        Ok(app.ask(key, &Question { basis, query })?)
    };
    let all = Query::Objects {
        first: 1,
        count: usize::MAX,
    };
    let Answer::Objects(found) = ask(all)? else {
        return Err(Failure::assertion("content", "answer"));
    };
    let ids: Vec<ObjectId> = found.into_iter().map(|object| object.id).collect();
    let texts = ids
        .into_iter()
        .map(|id| match ask(Query::Text(EditTarget::Object(id)))? {
            Answer::Text(text) => Ok(text),
            _ => Err(Failure::assertion("content", "answer")),
        });
    texts.collect()
}

fn recovered(app: &mut Instance<'_>, key: SessionKey) -> Result<u64, Failure> {
    check(app.begin_recovery()? == Some(key), "restore", "order")?;
    Ok(app.finish_recovery()?)
}

/// Recovers the document and ends the worker after a while. Returns how long a finished recovery took.
fn stop_during_restore(
    app: &mut Instance<'_>,
    key: SessionKey,
    after: Duration,
) -> Result<Option<Duration>, Failure> {
    while let Some(next) = app.begin_recovery()?
        && next != key
    {
        app.finish_recovery()?;
    }
    let pid = pid(app)?;
    Ok(std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(after);
            stop_own_child(pid)
        });
        let begun = Instant::now();
        app.finish_recovery().ok().map(|_| begun.elapsed())
    }))
}

pub fn queues(path: &Path, case: &Case) -> Outcome {
    const LIMIT: usize = 64;
    if case.before != json!({"sessions":2,"worker":"shared"})
        || case.input != json!({"queue_limit":LIMIT,"lines":[12,18],"close":1})
        || case.observe != json!({"order":[1,2,1],"revisions":[1,1,2],"peer_line":18})
        || case.failure
            != json!({"input":["full_queue","stale_edit","closed_session"],"reject":["ResourceLimit","StaleRevision","InvalidHandle"],"keep":"peer"})
    {
        return Err(invalid());
    }
    let mut worker = Worker::start(path, Start::OnDemand, local_handshake())?;
    let initial = worker.pid();
    let (a, b) = (worker.open_session()?, worker.open_session()?);
    let one = paper::create(&mut worker, a)?;
    let two = paper::create(&mut worker, b)?;
    let empty = objects(&mut worker, b, two, 0)?;
    let first = worker.submit(a, one, &write(0, "12"))?;
    let peer = worker.submit(b, two, &write(0, "18"))?;
    let undo = worker.submit(a, one, &request(1, Command::Undo))?;
    let revisions = [&first, &peer, &undo].map(|ticket| worker.wait(ticket));
    let revisions: Vec<_> = revisions
        .into_iter()
        .map(|update| update.map(|update| update.version.revision))
        .collect::<Result<_, _>>()?;
    check(revisions == [1, 1, 2], "queue", "history")?;
    // Refused requests also wait for their confirmation.
    for _ in 2..LIMIT {
        let old = worker.submit(a, one, &request(0, Command::Redo))?;
        let refused = worker.wait(&old);
        check(
            refused.is_err_and(|failure| failure.code == ErrorCode::StaleRevision),
            "queue",
            "waiting",
        )?;
    }
    let full = worker.submit(a, one, &request(2, Command::Redo));
    check(
        full.is_err_and(|failure| failure.code == ErrorCode::ResourceLimit),
        "queue",
        "limit",
    )?;
    worker.close_session(a)?;
    let closed = worker.submit(a, one, &request(2, Command::Redo));
    check(
        closed.is_err_and(|failure| failure.code == ErrorCode::InvalidHandle),
        "close",
        "accepted",
    )?;
    let stale = worker.submit(b, two, &write(0, "12"))?;
    let stale = worker.wait(&stale);
    check(
        stale.is_err_and(|failure| failure.code == ErrorCode::StaleRevision),
        "queue",
        "stale",
    )?;
    check(
        objects(&mut worker, b, two, 1)? == empty + 1 && worker.pid() == initial,
        "queue",
        "peer",
    )?;
    worker.shutdown()?;
    Ok(())
}

pub fn recovery(path: &Path, case: &Case) -> Outcome {
    const DOCUMENTS: usize = 100;
    if case.before != json!({"documents":DOCUMENTS,"instances":2})
        || case.input != json!({"insert":"ordinal","stop":"active"})
        || case.observe
            != json!({"affected":DOCUMENTS,"restored":DOCUMENTS,"workers_per_instance":1,"peer":"editable"})
        || case.failure
            != json!({"input":["lost_document","closed_document"],"reject":["InvalidHandle","InvalidHandle"],"keep":"newest_point"})
    {
        return Err(invalid());
    }
    let room = Room::new("recovery")?;
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = room.start(&pool, "active")?;
    let mut peer = room.start(&pool, "peer")?;
    let data = blank()?;
    let other = peer.open_untitled(&data, 0)?;
    let initial = pid(&app)?;
    let peer_pid = pid(&peer)?;
    check(initial != peer_pid, "instance", "shared_process")?;
    let mut keys = Vec::new();
    for index in 1..=DOCUMENTS {
        let key = app.open_untitled(&data, 0)?;
        insert(&mut app, key, index)?;
        keys.push(key);
        check(pid(&app)? == initial, "instance", "extra_process")?;
    }
    check(room.points(&mut app)? == DOCUMENTS, "point", "count")?;
    stop_own_child(initial)?;
    let affected = app.take_affected()?;
    check(
        affected.len() == DOCUMENTS && app.pid().is_none(),
        "exit",
        "count",
    )?;
    for (row, &key) in affected.iter().zip(&keys) {
        let refused = app.apply(key, &write(1, "late")).map_err(Error::from);
        check(
            row.session == key
                && !row.isolated
                && !row.unknown
                && row.revision == 1
                && matches!(refused, Err(Error::InvalidHandle)),
            "exit",
            "index",
        )?;
    }
    insert(&mut peer, other, 42)?;
    check(
        lines(&mut peer, other)? == ["42"] && pid(&peer)? == peer_pid,
        "exit",
        "peer",
    )?;
    let mut restored = 0;
    let mut replacement = None;
    for (index, &key) in keys.iter().enumerate() {
        recovered(&mut app, key)?;
        let active = pid(&app)?;
        check(
            *replacement.get_or_insert(active) == active
                && active != peer_pid
                && lines(&mut app, key)? == [(index + 1).to_string()],
            "restore",
            "content",
        )?;
        restored += 1;
    }
    check(
        app.begin_recovery()?.is_none() && app.take_affected()?.is_empty(),
        "restore",
        "remaining",
    )?;
    app.discard(keys[0])?;
    check(
        matches!(app.revision(keys[0]), Err(Error::InvalidHandle)),
        "close",
        "accepted",
    )?;
    app.shutdown()?;
    edit(&mut peer, other, Command::Undo)?;
    check(
        lines(&mut peer, other)?.is_empty(),
        "restore",
        "peer_history",
    )?;
    peer.shutdown()?;
    eprintln!(
        "case={} stage=restore affected={} restored={restored}",
        case.id,
        affected.len()
    );
    Ok(())
}

pub fn isolation(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"documents":2,"lines":[2,1]})
        || case.input != json!({"stop_during_restore":[1,1],"manual_retry":1})
        || case.observe != json!({"isolated":[1],"peer":"editable","lines":[3,2]})
        || case.failure
            != json!({"input":"isolated_document","reject":"InvalidHandle","keep":"other_restore"})
    {
        return Err(invalid());
    }
    let room = Room::new("isolation")?;
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = room.start(&pool, "active")?;
    let data = blank()?;
    let a = app.open_untitled(&data, 0)?;
    let b = app.open_untitled(&data, 0)?;
    insert(&mut app, a, 12)?;
    insert(&mut app, a, 18)?;
    insert(&mut app, b, 24)?;
    let begun = Instant::now();
    check(room.points(&mut app)? == 2, "point", "count")?;
    let mut takes = begun.elapsed();
    stop_own_child(pid(&app)?)?;
    check(app.take_affected()?.len() == 2, "exit", "count")?;
    // Only losses within the request of the document count, two in a row, so each moment gets three tries.
    let (mut losses, mut isolated) = (0, Vec::new());
    while !app.is_isolated(a)? {
        losses += 1;
        check(losses <= 1_200, "isolate", "never_within_restore")?;
        let done = stop_during_restore(&mut app, a, takes * (losses / 3 % 20) / 20)?;
        takes = done.unwrap_or(takes).min(takes);
        while let Some(pid) = app.pid() {
            stop_own_child(pid).ok();
            isolated.append(&mut app.take_affected()?);
        }
        isolated.append(&mut app.take_affected()?);
        isolated.retain(|lost| lost.isolated);
        check(!app.is_isolated(b)?, "isolate", "attribution")?;
    }
    check(losses >= 2, "isolate", "first_loss")?;
    check(
        isolated.len() == 1 && isolated[0].session == a,
        "isolate",
        "reported",
    )?;
    eprintln!("case={} stage=isolated losses={losses}", case.id);
    recovered(&mut app, b)?;
    check(lines(&mut app, b)? == ["24"], "isolate", "blocked_peer")?;
    let refused = app.apply(a, &write(2, "late")).map_err(Error::from);
    check(
        app.begin_recovery()?.is_none() && matches!(refused, Err(Error::InvalidHandle)),
        "isolate",
        "automatic",
    )?;
    insert(&mut app, b, 36)?;
    check(lines(&mut app, b)? == ["24", "36"], "isolate", "peer_edit")?;
    app.retry(a)?;
    recovered(&mut app, a)?;
    insert(&mut app, a, 20)?;
    check(
        lines(&mut app, a)? == ["12", "18", "20"] && !app.is_isolated(a)?,
        "isolate",
        "retry",
    )?;
    app.shutdown()?;
    Ok(())
}

pub fn batch(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"instances":1,"batch":1})
        || case.input != json!({"edits":BATCH_REVISIONS,"close":"batch"})
        || case.observe != json!({"separate_pid":true,"batch_documents":1,"peer":"editable"})
        || case.failure
            != json!({"input":["extra_document","overflow"],"reject":["ResourceLimit","ResourceLimit"],"keep":"batch_content"})
    {
        return Err(invalid());
    }
    let room = Room::new("batch")?;
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = room.start(&pool, "active")?;
    let a = app.open_untitled(&blank()?, 0)?;
    let mut batch = Worker::start(path, Start::Batch, local_handshake())?;
    check(batch.pid() != pid(&app)?, "batch", "process")?;
    let session = batch.open_session()?;
    let document = paper::create(&mut batch, session)?;
    check(
        matches!(
            paper::create(&mut batch, session),
            Err(Error::ResourceLimit)
        ),
        "batch",
        "scope",
    )?;
    let empty = objects(&mut batch, session, document, 0)?;
    for n in 0..BATCH_REVISIONS {
        let next = run(&mut batch, session, document, &write(n, "line"))?;
        check(next == n + 1, "batch", "content")?;
    }
    let extra = write(BATCH_REVISIONS, "extra");
    let full = run(&mut batch, session, document, &extra);
    check(
        full.is_err_and(|failure| failure.code == ErrorCode::ResourceLimit),
        "batch",
        "overflow",
    )?;
    let count = objects(&mut batch, session, document, BATCH_REVISIONS)?;
    check(count == empty + BATCH_REVISIONS, "batch", "limit")?;
    batch.shutdown()?;
    insert(&mut app, a, 24)?;
    check(lines(&mut app, a)? == ["24"], "batch", "peer")?;
    app.shutdown()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_cases_reject_changed_observations_before_startup() {
        let catalog = super::super::catalog(super::super::ACTIVE, &[]).unwrap();
        let mut count = 0;
        for mut case in catalog
            .into_iter()
            .filter(|case| case.id.starts_with("process.instance_"))
        {
            case.observe = json!({"restored":0});
            assert!(matches!(
                case.run.unwrap()(Path::new(""), &case),
                Err(Failure {
                    stage: "manifest",
                    ..
                })
            ));
            count += 1;
        }
        assert_eq!(count, 4);
    }
}
