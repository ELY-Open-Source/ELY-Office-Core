mod common;

use std::collections::{HashMap, HashSet};
use std::path::Path;

use common::stop_own_child;
use eoc_worker::{
    BATCH_ATOMS, BATCH_REVISIONS,
    Command::{self, InsertAtom, Inspect, Redo, Undo},
    DocumentApp::Doc,
    DocumentState, Error, IdlePool, Instance, QUEUE_LIMIT, Reclaim, SessionKey, Start, Ticket,
    Worker, local_handshake,
};

fn program() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_eoc-worker"))
}

fn state(revision: u64, count: usize, last: &str) -> DocumentState {
    DocumentState {
        revision,
        count,
        last: Some(last.to_owned()),
    }
}

fn complete(instance: &mut Instance<'_>, ticket: Ticket) -> Result<DocumentState, Error> {
    let completion = instance.run_next().unwrap().unwrap();
    assert_eq!(completion.ticket, ticket);
    completion.result
}

fn execute(
    instance: &mut Instance<'_>,
    session: SessionKey,
    revision: u64,
    command: Command,
) -> Result<DocumentState, Error> {
    let ticket = instance.enqueue(session, revision, command).unwrap();
    complete(instance, ticket)
}

#[test]
fn adopted_worker_recovers_100_documents_without_replaying_pending_edits() -> Result<(), Error> {
    let pool = IdlePool::new(program(), 9 << 30, &[Doc], None)?;
    let idle = pool.login(Doc, local_handshake())?.unwrap().run()?.unwrap();
    let mut active = Instance::start(&pool, Doc)?;
    assert_eq!(active.pid(), Some(idle));
    let mut records = Vec::new();
    for n in 0..100 {
        let key = active.open()?;
        let text = n.to_string();
        let ticket = active.enqueue(key, 0, InsertAtom(text.clone()))?;
        assert_eq!(ticket.session(), key);
        assert_eq!(active.last_commit(key)?, None);
        assert_eq!(complete(&mut active, ticket)?, state(1, 1, &text));
        assert!(active.is_current(ticket)?);
        assert_eq!(active.pid(), Some(idle));
        records.push((key, ticket, text, Vec::new()));
    }
    let next = active.first_screen()?.unwrap().run()?.unwrap();
    assert!(active.first_screen()?.is_none());
    let mut peer = Instance::start(&pool, Doc)?;
    assert_eq!(peer.pid(), Some(next));
    assert_ne!(idle, next);
    let other = peer.open()?;
    let peer_ticket = peer.enqueue(other, 0, InsertAtom("100".into()))?;
    assert_eq!(complete(&mut peer, peer_ticket)?, state(1, 1, "100"));
    assert!(!active.is_current(peer_ticket)?);
    assert!(matches!(
        active.enqueue(other, 1, Inspect),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(active.close(other), Err(Error::InvalidHandle)));
    assert!(matches!(
        active.checkpoint(other),
        Err(Error::InvalidHandle)
    ));
    for (n, (key, _, _, pending)) in records.iter_mut().enumerate() {
        for _ in 0..n % 3 {
            pending.push(active.enqueue(*key, 1, InsertAtom("101".into()))?);
        }
    }
    stop_own_child(idle)?;
    let affected = active.take_affected()?;
    assert_eq!(affected.len(), 100);
    assert!(active.take_affected()?.is_empty());
    assert_eq!(active.pid(), None);
    let mut reports: HashMap<_, _> = affected.into_iter().map(|a| (a.session, a)).collect();
    assert_eq!(reports.len(), 100);
    for (key, ticket, text, pending) in &records {
        let report = reports.remove(key).unwrap();
        assert_eq!(report.revision, 1);
        assert!(!report.isolated);
        assert_eq!(report.unknown, None);
        assert_eq!(&report.cancelled, pending);
        assert_eq!(active.last_commit(*key)?, Some(*ticket));
        assert!(!active.is_current(*ticket)?);
        for ticket in pending {
            assert!(!active.is_current(*ticket)?);
        }
        let saved = active.checkpoint(*key)?;
        assert_eq!((saved.revision, saved.cursor), (1, 1));
        assert_eq!(saved.atoms.as_slice(), std::slice::from_ref(text));
    }
    assert_eq!(peer.pid(), Some(next));
    assert!(peer.is_current(peer_ticket)?);
    assert!(peer.take_affected()?.is_empty());
    assert_eq!(
        execute(&mut peer, other, 1, InsertAtom("102".into()))?,
        state(2, 2, "102")
    );

    let mut replacement = None;
    for (key, ticket, text, pending) in records {
        assert_eq!(active.begin_recovery()?, Some(key));
        let pid = active.pid().unwrap();
        assert_eq!(*replacement.get_or_insert(pid), pid);
        assert_ne!(pid, next);
        let expected = state(1, 1, &text);
        assert_eq!(active.finish_recovery()?, expected);
        assert!(!active.is_current(ticket)?);
        for ticket in pending {
            assert!(!active.is_current(ticket)?);
        }
        assert!(active.run_next()?.is_none());
        let inspect = active.enqueue(key, 1, Inspect)?;
        assert!(active.is_current(inspect)?);
        assert_eq!(complete(&mut active, inspect)?, expected);
        assert_eq!(active.last_commit(key)?, Some(ticket));
    }
    assert_eq!(active.begin_recovery()?, None);
    assert!(active.take_affected()?.is_empty());
    assert_eq!(execute(&mut peer, other, 2, Undo)?, state(3, 1, "100"));
    active.shutdown()?;
    peer.shutdown()?;
    pool.reclaim(Reclaim::Logout)
}

#[test]
fn queues_are_bounded_per_document_and_rotate_after_errors() -> Result<(), Error> {
    let pool = IdlePool::new(program(), 3 << 30, &[Doc], None)?;
    let mut instance = Instance::start(&pool, Doc)?;
    let a = instance.open()?;
    let b = instance.open()?;
    assert_eq!(QUEUE_LIMIT, 32);
    let first = instance.enqueue(a, 0, InsertAtom("1".into()))?;
    let stale = instance.enqueue(a, 0, InsertAtom("2".into()))?;
    let mut reads = Vec::new();
    for _ in 2..QUEUE_LIMIT {
        reads.push(instance.enqueue(a, 1, Inspect)?);
    }
    assert!(matches!(
        instance.enqueue(a, 1, Undo),
        Err(Error::ResourceLimit)
    ));
    let empty = instance.enqueue(b, 0, Undo)?;
    let peer = instance.enqueue(b, 0, InsertAtom("3".into()))?;
    assert_eq!(complete(&mut instance, first)?, state(1, 1, "1"));
    let last = instance.enqueue(a, 1, Undo)?;
    assert!(matches!(
        instance.enqueue(a, 1, Inspect),
        Err(Error::ResourceLimit)
    ));
    assert!(matches!(
        complete(&mut instance, empty),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        complete(&mut instance, stale),
        Err(Error::StaleRevision)
    ));
    assert_eq!(complete(&mut instance, peer)?, state(1, 1, "3"));
    for ticket in reads {
        assert_eq!(complete(&mut instance, ticket)?, state(1, 1, "1"));
    }
    assert_eq!(instance.last_commit(a)?, Some(first));
    let undone = complete(&mut instance, last)?;
    assert_eq!((undone.revision, undone.count, undone.last), (2, 0, None));
    assert!(instance.run_next()?.is_none());
    assert_eq!(instance.checkpoint(a)?.atoms, ["1"]);
    assert_eq!(instance.checkpoint(a)?.cursor, 0);
    assert_eq!(instance.checkpoint(b)?.atoms, ["3"]);
    assert_eq!(instance.last_commit(a)?, Some(last));
    let redo = instance.enqueue(a, 2, Redo)?;
    let read = instance.enqueue(a, 2, Inspect)?;
    let unaffected = instance.enqueue(b, 1, Inspect)?;
    assert_eq!(instance.close(a)?, [redo, read]);
    assert!(!instance.is_current(redo)?);
    assert!(!instance.is_current(read)?);
    assert_eq!(complete(&mut instance, unaffected)?, state(1, 1, "3"));
    assert!(instance.run_next()?.is_none());
    assert!(!instance.is_current(last)?);
    assert!(instance.is_current(peer)?);
    assert!(matches!(instance.close(a), Err(Error::InvalidHandle)));
    assert!(matches!(
        instance.enqueue(a, 2, Inspect),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(instance.checkpoint(a), Err(Error::InvalidHandle)));
    assert!(matches!(instance.last_commit(a), Err(Error::InvalidHandle)));
    let replacement = instance.open()?;
    assert_ne!(a, replacement);
    assert!(matches!(
        execute(&mut instance, replacement, 0, Redo),
        Err(Error::Conflict)
    ));
    assert_eq!(execute(&mut instance, b, 1, Inspect)?, state(1, 1, "3"));
    instance.shutdown()
}

#[test]
fn two_failed_restores_isolate_only_the_offending_document_and_keep_history() -> Result<(), Error> {
    let pool = IdlePool::new(program(), 3 << 30, &[Doc], None)?;
    let mut instance = Instance::start(&pool, Doc)?;
    let branch = instance.open()?;
    let fault = instance.open()?;
    let other = instance.open()?;
    for session in [branch, fault] {
        execute(&mut instance, session, 0, InsertAtom("1".into()))?;
        execute(&mut instance, session, 1, InsertAtom("2".into()))?;
        assert_eq!(execute(&mut instance, session, 2, Undo)?, state(3, 1, "1"));
    }
    execute(&mut instance, branch, 3, InsertAtom("3".into()))?;
    execute(&mut instance, other, 0, InsertAtom("4".into()))?;
    assert_eq!(instance.checkpoint(branch)?.atoms, ["1", "3"]);
    assert_eq!(instance.checkpoint(fault)?.atoms, ["1", "2"]);
    stop_own_child(instance.pid().unwrap())?;
    assert_eq!(instance.take_affected()?.len(), 3);
    assert_eq!(instance.begin_recovery()?, Some(branch));
    assert!(matches!(instance.begin_recovery(), Err(Error::Conflict)));
    assert_eq!(instance.finish_recovery()?, state(4, 2, "3"));
    assert!(matches!(
        execute(&mut instance, branch, 4, Redo),
        Err(Error::Conflict)
    ));
    assert_eq!(instance.begin_recovery()?, Some(fault));
    stop_own_child(instance.pid().unwrap())?;
    let interrupted = instance.take_affected()?;
    assert_eq!(interrupted.len(), 2);
    assert!(interrupted.iter().all(|report| !report.isolated));
    assert_eq!(
        interrupted
            .iter()
            .map(|report| report.session)
            .collect::<HashSet<_>>(),
        HashSet::from([branch, fault])
    );
    assert!(!instance.is_isolated(fault)?);
    assert_eq!(instance.begin_recovery()?, Some(other));
    assert_eq!(instance.finish_recovery()?, state(1, 1, "4"));
    assert_eq!(
        execute(&mut instance, other, 1, InsertAtom("5".into()))?,
        state(2, 2, "5")
    );
    assert_eq!(instance.begin_recovery()?, Some(branch));
    assert_eq!(instance.finish_recovery()?, state(4, 2, "3"));
    assert_eq!(instance.begin_recovery()?, Some(fault));
    stop_own_child(instance.pid().unwrap())?;
    let interrupted = instance.take_affected()?;
    assert_eq!(interrupted.len(), 3);
    assert_eq!(
        interrupted
            .iter()
            .filter(|report| report.isolated)
            .map(|report| report.session)
            .collect::<Vec<_>>(),
        [fault]
    );
    assert!(instance.is_isolated(fault)?);
    assert!(!instance.is_isolated(branch)?);
    assert!(!instance.is_isolated(other)?);
    let mut remaining = HashSet::from([branch, other]);
    while let Some(key) = instance.begin_recovery()? {
        assert!(remaining.remove(&key));
        let expected = if key == branch {
            state(4, 2, "3")
        } else {
            state(2, 2, "5")
        };
        assert_eq!(instance.finish_recovery()?, expected);
    }
    assert!(remaining.is_empty());
    assert!(matches!(
        instance.enqueue(fault, 3, Redo),
        Err(Error::InvalidHandle)
    ));
    assert_eq!(execute(&mut instance, branch, 4, Undo)?, state(5, 1, "1"));
    assert_eq!(execute(&mut instance, other, 2, Undo)?, state(3, 1, "4"));
    let checkpoint = instance.checkpoint(fault)?;
    assert_eq!((checkpoint.revision, checkpoint.cursor), (3, 1));
    assert_eq!(checkpoint.atoms, ["1", "2"]);
    instance.retry(fault)?;
    assert!(matches!(instance.retry(fault), Err(Error::Conflict)));
    assert_eq!(instance.begin_recovery()?, Some(fault));
    assert_eq!(instance.finish_recovery()?, state(3, 1, "1"));
    assert!(!instance.is_isolated(fault)?);
    assert_eq!(execute(&mut instance, fault, 3, Redo)?, state(4, 2, "2"));
    assert_eq!(execute(&mut instance, branch, 5, Redo)?, state(6, 2, "3"));
    assert_eq!(instance.begin_recovery()?, None);
    instance.shutdown()
}

#[test]
fn a_successful_rebuild_breaks_a_series_of_recovery_exits() -> Result<(), Error> {
    let pool = IdlePool::new(program(), 0, &[Doc], None)?;
    let mut instance = Instance::start(&pool, Doc)?;
    let key = instance.open()?;
    let initial = execute(&mut instance, key, 0, InsertAtom("1".into()))?;
    for _ in 0..2 {
        stop_own_child(instance.pid().unwrap())?;
        assert_eq!(instance.take_affected()?.len(), 1);
        assert_eq!(instance.begin_recovery()?, Some(key));
        stop_own_child(instance.pid().unwrap())?;
        assert!(matches!(
            instance.finish_recovery(),
            Err(Error::InvalidHandle)
        ));
        let interrupted = instance.take_affected()?;
        assert_eq!(interrupted.len(), 1);
        assert_eq!(interrupted[0].session, key);
        assert!(!interrupted[0].isolated);
        assert_eq!(interrupted[0].unknown, None);
        assert_eq!(instance.begin_recovery()?, Some(key));
        assert_eq!(instance.finish_recovery()?, initial);
    }
    instance.shutdown()
}

#[test]
fn invalid_atom_at_capacity_keeps_the_checkpoint_and_the_last_commit() -> Result<(), Error> {
    use eoc_worker::{MAX_ATOM_BYTES, MAX_ATOMS};

    let pool = IdlePool::new(program(), 0, &[Doc], None)?;
    let mut instance = Instance::start(&pool, Doc)?;
    let full = instance.open()?;
    let other = instance.open()?;
    for index in 0..MAX_ATOMS {
        let result = execute(
            &mut instance,
            full,
            index as u64,
            InsertAtom(index.to_string()),
        )?;
        assert_eq!(result.count, index + 1);
    }
    let last = instance.last_commit(full)?;
    let snapshot = instance.checkpoint(full)?.clone();
    assert!(matches!(
        execute(
            &mut instance,
            full,
            snapshot.revision,
            InsertAtom(String::new())
        ),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        execute(
            &mut instance,
            full,
            snapshot.revision,
            InsertAtom("5".into())
        ),
        Err(Error::ResourceLimit)
    ));
    assert!(matches!(
        instance.enqueue(other, 0, InsertAtom("6".repeat(MAX_ATOM_BYTES + 1))),
        Err(Error::ResourceLimit)
    ));
    assert_eq!(
        execute(&mut instance, other, 0, InsertAtom("6".into()))?,
        state(1, 1, "6")
    );
    assert_eq!(instance.last_commit(full)?, last);
    assert_eq!(instance.checkpoint(full)?, &snapshot);
    instance.shutdown()
}

#[test]
fn closing_an_interrupted_or_pending_recovery_preserves_the_other_sessions() -> Result<(), Error> {
    let pool = IdlePool::new(program(), 0, &[Doc], None)?;
    let mut instance = Instance::start(&pool, Doc)?;
    let first = instance.open()?;
    let peer = instance.open()?;
    let last = instance.open()?;
    let empty = execute(&mut instance, peer, 0, Inspect)?;
    stop_own_child(instance.pid().unwrap())?;
    assert_eq!(instance.begin_recovery()?, Some(first));
    assert_eq!(instance.take_affected()?.len(), 3);
    assert!(instance.close(first)?.is_empty());
    assert!(instance.close(last)?.is_empty());
    assert!(matches!(
        instance.finish_recovery(),
        Err(Error::InvalidHandle)
    ));
    assert_eq!(instance.begin_recovery()?, Some(peer));
    assert_eq!(instance.finish_recovery()?, empty);
    assert!(instance.begin_recovery()?.is_none());
    assert_eq!(
        execute(&mut instance, peer, 0, InsertAtom("6".into()))?,
        state(1, 1, "6")
    );
    assert!(matches!(instance.retry(first), Err(Error::InvalidHandle)));
    assert!(matches!(instance.retry(last), Err(Error::InvalidHandle)));
    instance.shutdown()
}

#[test]
fn batch_quota_cannot_be_reset_by_closing_a_document_or_session() -> Result<(), Error> {
    let offer = local_handshake();
    let mut batch = Worker::start(program(), Start::Batch, offer)?;
    let mut active = Worker::start(program(), Start::OnDemand, offer)?;
    assert_ne!(batch.pid(), active.pid());
    assert!(matches!(batch.takeover(), Err(Error::Conflict)));
    let session = batch.open_session()?;
    assert!(matches!(batch.open_session(), Err(Error::ResourceLimit)));
    let doc = batch.new_document(session)?;
    assert!(matches!(
        batch.new_document(session),
        Err(Error::ResourceLimit)
    ));
    let peer = active.open_session()?;
    let external = active.new_document(peer)?;
    assert!(matches!(
        batch.execute(peer, doc, 0, &Inspect),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        batch.execute(session, external, 0, &Inspect),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        active.execute(peer, doc, 0, &Inspect),
        Err(Error::InvalidHandle)
    ));
    assert_eq!(BATCH_ATOMS, 16);
    for revision in 0..BATCH_ATOMS as u64 {
        let value = (revision + 1).to_string();
        let command = InsertAtom(value.clone());
        let expected = state(revision + 1, revision as usize + 1, &value);
        assert_eq!(batch.execute(session, doc, revision, &command)?, expected);
        assert_eq!(
            active.execute(peer, external, revision, &command)?,
            expected
        );
    }
    let full = BATCH_ATOMS as u64;
    let extra = InsertAtom("17".into());
    assert!(matches!(
        batch.execute(session, doc, full, &extra),
        Err(Error::ResourceLimit)
    ));
    assert_eq!(
        batch.execute(session, doc, full, &Inspect)?,
        state(16, 16, "16")
    );
    assert_eq!(
        active.execute(peer, external, full, &extra)?,
        state(17, 17, "17")
    );
    assert_eq!(BATCH_REVISIONS, 64);
    for revision in full..BATCH_REVISIONS {
        let command = if revision.is_multiple_of(2) {
            Undo
        } else {
            Redo
        };
        let current = batch.execute(session, doc, revision, &command)?;
        assert_eq!(current.revision, revision + 1);
    }
    assert!(matches!(
        batch.execute(session, doc, BATCH_REVISIONS, &Undo),
        Err(Error::ResourceLimit)
    ));
    assert_eq!(
        batch.execute(session, doc, BATCH_REVISIONS, &Inspect)?,
        state(64, 16, "16")
    );
    batch.close_document(session, doc)?;
    assert!(matches!(
        batch.new_document(session),
        Err(Error::ResourceLimit)
    ));
    batch.close_session(session)?;
    assert!(matches!(batch.open_session(), Err(Error::ResourceLimit)));
    batch.shutdown()?;
    assert_eq!(
        active.execute(peer, external, 17, &Undo)?,
        state(18, 16, "16")
    );
    active.shutdown()
}
