use std::path::Path;

use eoc_worker::{
    BATCH_ATOMS, Checkpoint, Command, DocumentApp::Doc, DocumentState, Error, IdlePool, Instance,
    QUEUE_LIMIT, SessionKey, Start, Ticket, Worker, local_handshake,
};
use serde_json::json;

use super::common::stop_own_child;
use super::{Case, Failure, Outcome, check, invalid};

fn pid(app: &Instance<'_>) -> Result<u32, Failure> {
    app.pid()
        .ok_or_else(|| Failure::assertion("instance", "no_pid"))
}

fn complete(app: &mut Instance<'_>, expected: Ticket) -> Result<DocumentState, Failure> {
    let completed = app
        .run_next()?
        .ok_or_else(|| Failure::assertion("queue", "missing"))?;
    check(
        completed.ticket == expected && app.is_current(expected)?,
        "queue",
        "ticket",
    )?;
    Ok(completed.result?)
}

fn execute(
    app: &mut Instance<'_>,
    key: SessionKey,
    revision: u64,
    command: Command,
) -> Result<DocumentState, Failure> {
    let ticket = app.enqueue(key, revision, command)?;
    complete(app, ticket)
}

fn insert(value: usize) -> Command {
    Command::InsertAtom(value.to_string())
}

fn recovered(app: &mut Instance<'_>, key: SessionKey) -> Result<DocumentState, Failure> {
    check(app.begin_recovery()? == Some(key), "restore", "order")?;
    Ok(app.finish_recovery()?)
}

pub fn queues(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"sessions":2,"worker":"shared"})
        || case.input != json!({"queue_limit":QUEUE_LIMIT,"atoms":[12,18],"close":1})
        || case.observe
            != json!({"order":[1,2,1],"revisions":[1,1,2],"cancelled":QUEUE_LIMIT-2,"peer_atom":18})
        || case.failure
            != json!({"input":["full_queue","stale_edit","closed_session"],"reject":["ResourceLimit","StaleRevision","InvalidHandle"],"keep":"peer"})
    {
        return Err(invalid());
    }
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = Instance::start(&pool, Doc)?;
    let initial = pid(&app)?;
    let a = app.open()?;
    let b = app.open()?;
    let first = app.enqueue(a, 0, insert(12))?;
    let undo = app.enqueue(a, 1, Command::Undo)?;
    let waiting = (2..QUEUE_LIMIT)
        .map(|_| app.enqueue(a, 2, Command::Inspect))
        .collect::<Result<Vec<_>, _>>()?;
    check(
        matches!(
            app.enqueue(a, 2, Command::Inspect),
            Err(Error::ResourceLimit)
        ),
        "queue",
        "limit",
    )?;
    let peer = app.enqueue(b, 0, insert(18))?;
    let one = complete(&mut app, first)?;
    let two = complete(&mut app, peer)?;
    let three = complete(&mut app, undo)?;
    check(
        [one.revision, two.revision, three.revision] == [1, 1, 2]
            && one.last.as_deref() == Some("12")
            && two.last.as_deref() == Some("18")
            && three.count == 0
            && three.last.is_none(),
        "queue",
        "history",
    )?;
    check(
        app.close(a)? == waiting
            && !app.is_current(first)?
            && matches!(
                app.enqueue(a, 2, Command::Inspect),
                Err(Error::InvalidHandle)
            ),
        "close",
        "cancelled",
    )?;
    let stale = app.enqueue(b, 0, insert(12))?;
    let rejected = app
        .run_next()?
        .ok_or_else(|| Failure::assertion("queue", "lost"))?;
    check(
        rejected.ticket == stale && matches!(rejected.result, Err(Error::StaleRevision)),
        "queue",
        "stale",
    )?;
    let value = execute(&mut app, b, 1, Command::Inspect)?;
    check(
        value == two
            && app.last_commit(b)? == Some(peer)
            && app.run_next()?.is_none()
            && pid(&app)? == initial,
        "queue",
        "peer",
    )?;
    app.shutdown()?;
    Ok(())
}

pub fn recovery(path: &Path, case: &Case) -> Outcome {
    const DOCUMENTS: usize = 100;
    if case.before != json!({"documents":DOCUMENTS,"instances":2})
        || case.input != json!({"insert":"ordinal","stop":"active","pending":"undo"})
        || case.observe
            != json!({"affected":DOCUMENTS,"cancelled":DOCUMENTS,"restored":DOCUMENTS,"workers_per_instance":1,"peer":"editable"})
        || case.failure
            != json!({"input":["expired_ticket","unbound_session"],"reject":["not_current","InvalidHandle"],"keep":"confirmed_only"})
    {
        return Err(invalid());
    }
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = Instance::start(&pool, Doc)?;
    let mut peer = Instance::start(&pool, Doc)?;
    let other = peer.open()?;
    let initial = pid(&app)?;
    let peer_pid = pid(&peer)?;
    check(initial != peer_pid, "instance", "shared_process")?;
    let mut committed = Vec::new();
    for index in 1..=DOCUMENTS {
        let key = app.open()?;
        let edit = app.enqueue(key, 0, insert(index))?;
        committed.push(edit);
        check(pid(&app)? == initial, "instance", "extra_process")?;
    }
    let mut queued = Vec::new();
    for (index, &ticket) in committed.iter().enumerate() {
        let state = complete(&mut app, ticket)?;
        check(
            state.revision == 1 && state.count == 1 && state.last == Some((index + 1).to_string()),
            "instance",
            "content",
        )?;
        queued.push(app.enqueue(ticket.session(), 1, Command::Undo)?);
    }
    stop_own_child(initial)?;
    let affected = app.take_affected()?;
    check(
        affected.len() == DOCUMENTS && app.pid().is_none() && app.run_next()?.is_none(),
        "exit",
        "count",
    )?;
    for ((row, &write), &pending) in affected.iter().zip(&committed).zip(&queued) {
        check(
            row.session == write.session()
                && !row.isolated
                && row.cancelled == [pending]
                && row.revision == 1
                && app.last_commit(row.session)? == Some(write)
                && !app.is_current(write)?
                && !app.is_current(pending)?
                && matches!(
                    app.enqueue(row.session, 1, Command::Undo),
                    Err(Error::InvalidHandle)
                ),
            "exit",
            "index",
        )?;
    }
    let current = execute(&mut peer, other, 0, insert(42))?;
    check(
        current.last.as_deref() == Some("42") && pid(&peer)? == peer_pid,
        "exit",
        "peer",
    )?;
    let mut restored = 0;
    let mut replacement = None;
    for (index, &ticket) in committed.iter().enumerate() {
        let state = recovered(&mut app, ticket.session())?;
        let active = pid(&app)?;
        check(
            *replacement.get_or_insert(active) == active
                && active != peer_pid
                && !app.is_current(ticket)?
                && state.revision == 1
                && state.count == 1
                && state.last == Some((index + 1).to_string())
                && state == execute(&mut app, ticket.session(), 1, Command::Inspect)?,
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
    app.shutdown()?;
    check(
        execute(&mut peer, other, 1, Command::Undo)?.count == 0,
        "restore",
        "peer_history",
    )?;
    peer.shutdown()?;
    eprintln!(
        "case={} stage=restore affected={} cancelled={} restored={restored}",
        case.id,
        affected.len(),
        queued.len()
    );
    Ok(())
}

fn reject_corrupt(path: &Path, snapshot: &Checkpoint) -> Outcome {
    let mut worker = Worker::start(path, Start::OnDemand, local_handshake())?;
    let first = worker.open_session()?;
    let second = worker.open_session()?;
    let a = worker.new_document(first)?;
    let b = worker.new_document(second)?;
    let damaged = Checkpoint {
        revision: snapshot.revision + 1,
        ..snapshot.clone()
    };
    check(
        matches!(worker.restore(first, a, &damaged), Err(Error::Corrupt)),
        "restore",
        "accepted_damage",
    )?;
    check(
        worker.execute(first, a, 0, &Command::Inspect)?.count == 0,
        "restore",
        "partial_publish",
    )?;
    let peer = worker.restore(second, b, snapshot)?;
    check(
        peer.count == 1
            && peer.last.as_deref() == Some("12")
            && peer.revision == 3
            && worker
                .execute(second, b, 3, &Command::Redo)?
                .last
                .as_deref()
                == Some("18"),
        "restore",
        "blocked_peer",
    )?;
    worker.shutdown()?;
    Ok(())
}

pub fn isolation(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"documents":2,"revisions":[3,1]})
        || case.input != json!({"stop_during_restore":[1,1],"manual_retry":1})
        || case.observe != json!({"isolated":[1],"peer":"editable","redo":18})
        || case.failure != json!({"input":"bad_revision","reject":"Corrupt","keep":"other_restore"})
    {
        return Err(invalid());
    }
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = Instance::start(&pool, Doc)?;
    let a = app.open()?;
    let b = app.open()?;
    execute(&mut app, a, 0, insert(12))?;
    execute(&mut app, a, 1, insert(18))?;
    let before = execute(&mut app, a, 2, Command::Undo)?;
    let other = execute(&mut app, b, 0, insert(24))?;
    reject_corrupt(path, app.checkpoint(a)?)?;
    stop_own_child(pid(&app)?)?;
    check(app.take_affected()?.len() == 2, "exit", "count")?;
    for attempt in 1..=2 {
        check(app.begin_recovery()? == Some(a), "isolate", "next")?;
        stop_own_child(pid(&app)?)?;
        let affected = app.take_affected()?;
        check(
            affected.len() == attempt
                && affected
                    .iter()
                    .any(|s| s.session == a && s.isolated == (attempt == 2))
                && app.is_isolated(a)? == (attempt == 2)
                && !app.is_isolated(b)?,
            "isolate",
            "attribution",
        )?;
        check(recovered(&mut app, b)? == other, "isolate", "blocked_peer")?;
    }
    check(
        app.begin_recovery()?.is_none()
            && matches!(app.enqueue(a, 3, Command::Redo), Err(Error::InvalidHandle)),
        "isolate",
        "automatic",
    )?;
    check(
        execute(&mut app, b, 1, insert(36))?.count == 2,
        "isolate",
        "peer_edit",
    )?;
    app.retry(a)?;
    check(
        recovered(&mut app, a)? == before && !app.is_isolated(a)?,
        "isolate",
        "retry",
    )?;
    let state = execute(&mut app, a, 3, Command::Redo)?;
    check(
        state.last.as_deref() == Some("18") && state.count == 2 && state.revision == 4,
        "isolate",
        "history",
    )?;
    app.shutdown()?;
    Ok(())
}

pub fn batch(path: &Path, case: &Case) -> Outcome {
    if case.before != json!({"instances":1,"batch":1})
        || case.input != json!({"atoms":BATCH_ATOMS,"close":"batch"})
        || case.observe != json!({"separate_pid":true,"batch_documents":1,"peer":"editable"})
        || case.failure
            != json!({"input":["extra_document","restore","overflow"],"reject":["ResourceLimit","Unsupported","ResourceLimit"],"keep":"batch_content"})
    {
        return Err(invalid());
    }
    let pool = IdlePool::new(path, 0, &[Doc], None)?;
    let mut app = Instance::start(&pool, Doc)?;
    let a = app.open()?;
    let mut batch = Worker::start(path, Start::Batch, local_handshake())?;
    check(batch.pid() != pid(&app)?, "batch", "process")?;
    let session = batch.open_session()?;
    let document = batch.new_document(session)?;
    check(
        matches!(batch.new_document(session), Err(Error::ResourceLimit))
            && matches!(
                batch.restore(session, document, app.checkpoint(a)?),
                Err(Error::Unsupported)
            ),
        "batch",
        "scope",
    )?;
    for n in 0..BATCH_ATOMS {
        let value = batch.execute(session, document, n as u64, &insert(n))?;
        check(
            value.count == n + 1 && value.last == Some(n.to_string()),
            "batch",
            "content",
        )?;
    }
    let revision = BATCH_ATOMS as u64;
    check(
        matches!(
            batch.execute(session, document, revision, &insert(42)),
            Err(Error::ResourceLimit)
        ),
        "batch",
        "overflow",
    )?;
    let state = batch.execute(session, document, revision, &Command::Inspect)?;
    check(
        state.count == BATCH_ATOMS
            && state.revision == revision
            && state.last == Some((BATCH_ATOMS - 1).to_string()),
        "batch",
        "limit",
    )?;
    batch.shutdown()?;
    check(
        execute(&mut app, a, 0, insert(24))?.last.as_deref() == Some("24"),
        "batch",
        "peer",
    )?;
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
