mod common;
#[allow(dead_code)]
#[path = "../../eoc/tests/robust/rng.rs"]
mod rng;

use std::path::Path;

use common::stop_own_child;
use eoc_worker::{
    Checkpoint, Command, DocumentApp::Doc, DocumentState, Error, IdlePool, Instance, SessionKey,
    Ticket,
};
use rng::Rng;

struct Paper {
    key: SessionKey,
    state: Checkpoint,
    queued: Vec<(Ticket, u64, Command)>,
}

fn visible(state: &Checkpoint) -> DocumentState {
    DocumentState {
        revision: state.revision,
        count: state.cursor,
        last: state.atoms[..state.cursor].last().cloned(),
    }
}

// Expected outcome of one request on one thread, or None when it must be refused.
fn apply(state: &Checkpoint, revision: u64, command: &Command) -> Option<Checkpoint> {
    let mut next = state.clone();
    if revision != next.revision {
        return None;
    }
    match command {
        Command::Inspect => return Some(next),
        Command::InsertAtom(atom) => {
            next.atoms.truncate(next.cursor);
            next.atoms.push(atom.clone());
            next.cursor += 1;
        }
        Command::Undo => next.cursor = next.cursor.checked_sub(1)?,
        Command::Redo if next.cursor < next.atoms.len() => next.cursor += 1,
        Command::Redo => return None,
    }
    next.revision += 1;
    Some(next)
}

fn enqueue(rng: &mut Rng, instance: &mut Instance<'_>, papers: &mut [Paper]) -> Result<(), Error> {
    let index = rng.below(papers.len());
    let paper = &mut papers[index];
    if paper.queued.len() == eoc_worker::QUEUE_LIMIT {
        return Ok(());
    }
    let command = match rng.below(6) {
        0 => Command::Undo,
        1 => Command::Redo,
        2 => Command::Inspect,
        _ => Command::InsertAtom(rng.text()),
    };
    // Guess the revision after the queue ahead, and sometimes guess wrong.
    let revision = paper.state.revision + rng.below(paper.queued.len() + 2) as u64;
    let ticket = instance.enqueue(paper.key, revision, command.clone())?;
    paper.queued.push((ticket, revision, command));
    Ok(())
}

fn run(rng: &mut Rng, instance: &mut Instance<'_>, papers: &mut [Paper]) -> Result<bool, Error> {
    let Some(done) = instance.run_next()? else {
        assert!(papers.iter().all(|paper| paper.queued.is_empty()));
        return Ok(false);
    };
    let paper = papers
        .iter_mut()
        .find(|paper| paper.key == done.ticket.session())
        .unwrap();
    let (ticket, revision, command) = paper.queued.remove(0);
    assert_eq!(
        ticket, done.ticket,
        "one document runs its requests in order"
    );
    match apply(&paper.state, revision, &command) {
        Some(next) => {
            assert_eq!(done.result.unwrap(), visible(&next));
            paper.state = next;
        }
        None => assert!(matches!(
            done.result,
            Err(Error::StaleRevision | Error::Conflict)
        )),
    }
    assert_eq!(*instance.checkpoint(paper.key)?, paper.state);
    assert!(rng.one_in(2) || instance.is_current(ticket)?);
    Ok(true)
}

fn reconnect(
    rng: &mut Rng,
    instance: &mut Instance<'_>,
    papers: &mut [Paper],
) -> Result<(), Error> {
    stop_own_child(instance.pid().unwrap())?;
    let affected = instance.take_affected()?;
    assert_eq!(affected.len(), papers.len());
    for paper in papers.iter_mut() {
        let report = affected
            .iter()
            .find(|item| item.session == paper.key)
            .unwrap();
        let queued: Vec<_> = paper
            .queued
            .drain(..)
            .map(|(ticket, _, _)| ticket)
            .collect();
        assert_eq!(report.cancelled, queued);
        assert_eq!(report.revision, paper.state.revision);
        assert_eq!(report.unknown, None);
    }
    assert!(
        instance.run_next()?.is_none(),
        "a cancelled request was replayed"
    );
    let mut left = papers.len();
    while let Some(key) = instance.begin_recovery()? {
        if rng.one_in(6) {
            stop_own_child(instance.pid().unwrap())?;
            assert!(matches!(
                instance.finish_recovery(),
                Err(Error::InvalidHandle)
            ));
            let interrupted = instance.take_affected()?;
            if interrupted.iter().any(|report| report.isolated) {
                instance.retry(key)?;
            }
            left = papers.len();
            continue;
        }
        let paper = papers.iter().find(|paper| paper.key == key).unwrap();
        assert_eq!(instance.finish_recovery()?, visible(&paper.state));
        left -= 1;
        assert_eq!(*instance.checkpoint(key)?, paper.state);
    }
    assert!(left < papers.len());
    for paper in papers.iter_mut() {
        let ticket = instance.enqueue(paper.key, paper.state.revision, Command::Inspect)?;
        let done = instance.run_next()?.unwrap();
        assert_eq!((done.ticket, done.result?), (ticket, visible(&paper.state)));
    }
    Ok(())
}

#[test]
fn generated_orders_of_commit_cancel_exit_and_reconnect_match_one_thread() -> Result<(), Error> {
    let rounds = std::env::var("EOC_ORDER_ROUNDS").map_or(6, |value| value.parse().unwrap());
    let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
    for seed in 0..rounds {
        eprintln!("seed={seed}");
        let mut rng = Rng::new(seed);
        let pool = IdlePool::new(program, 3 << 30, &[Doc], None)?;
        let mut instance = Instance::start(&pool, Doc)?;
        let mut papers = Vec::new();
        for _ in 0..3 {
            papers.push(Paper {
                key: instance.open()?,
                state: Checkpoint::default(),
                queued: Vec::new(),
            });
        }
        for _ in 0..80 {
            match rng.below(24) {
                0 => reconnect(&mut rng, &mut instance, &mut papers)?,
                1 if papers.len() > 1 => {
                    let paper = papers.swap_remove(rng.below(papers.len()));
                    let queued: Vec<_> = paper.queued.iter().map(|item| item.0).collect();
                    assert_eq!(instance.close(paper.key)?, queued);
                }
                2..=11 => drop(run(&mut rng, &mut instance, &mut papers)?),
                _ => enqueue(&mut rng, &mut instance, &mut papers)?,
            }
        }
        while run(&mut rng, &mut instance, &mut papers)? {}
        instance.shutdown()?;
    }
    Ok(())
}
