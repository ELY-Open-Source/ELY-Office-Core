use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use eoc_model::memory::{self, Category, Charge, Ledger};
use eoc_model::tasks::{
    Cancellation, Error, Handle, Queue, Reservation, Scheduler, Shares, SpreadError, Task,
    TaskError, TaskSpec, TaskState, blocking, charge, checkpoint, commit, lock,
    mark_interface_thread, spread,
};
use eoc_model::{Document, DocumentId, Model, ModelError};

type Plain<T> = Task<T, ModelError>;

fn slots(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

fn asked() -> TaskSpec {
    TaskSpec::new(Queue::Standard)
}

fn document() -> DocumentId {
    let doc = Document::new(Model::default()).unwrap();
    doc.snapshot().unwrap().version().document
}

/// Occupies one slot until the returned sender is used.
fn plug(scheduler: &Scheduler) -> (Plain<()>, Sender<()>) {
    let (open, gate) = channel::<()>();
    let (entered, running) = channel();
    let task = scheduler
        .submit(TaskSpec::new(Queue::Interactive), &[], move |_| {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            Ok(())
        })
        .unwrap();
    running.recv().unwrap();
    (task, open)
}

fn note(
    scheduler: &Scheduler,
    log: &Arc<Mutex<Vec<&'static str>>>,
    spec: TaskSpec,
    name: &'static str,
) -> Plain<()> {
    let log = log.clone();
    scheduler
        .submit(spec, &[], move |_| {
            log.lock().unwrap().push(name);
            Ok(())
        })
        .unwrap()
}

fn ended<T: Clone + Send + 'static>(task: &Plain<T>) -> Result<T, TaskError<ModelError>> {
    task.wait_finished().unwrap();
    task.result().unwrap()
}

fn done<T: Clone + Send + 'static>(task: &Plain<T>) -> T {
    ended(task).unwrap()
}

#[test]
fn one_slot_runs_nested_waits_without_waiting_on_the_parent_slot() {
    let scheduler = Scheduler::new(slots(1));
    let inner = scheduler.clone();
    let parent: Plain<u32> = scheduler
        .submit(asked(), &[], move |_| {
            let nested = inner.clone();
            let child: Plain<u32> = inner
                .submit(TaskSpec::new(Queue::Background), &[], move |_| {
                    let leaf: Plain<u32> = nested.submit(asked(), &[], |_| Ok(5)).unwrap();
                    Ok(done(&leaf) * 2)
                })
                .unwrap();
            let value = done(&child);
            // A nested synchronous call reuses the held slot.
            inner.enter(asked(), || Ok(value + 1)).unwrap()
        })
        .unwrap();
    assert_eq!(done(&parent), 11);
    let line = parent.timeline();
    assert!(line.blocked >= line.started && line.resumed >= line.blocked);
    let stats = scheduler.stats();
    assert_eq!((stats.peak, stats.running, stats.queued), (1, 0, 0));
}

#[test]
fn waits_that_could_never_end_are_refused() {
    let scheduler = Scheduler::new(slots(2));
    let (send, receive) = channel::<Plain<()>>();
    let (report, seen) = channel();
    let first: Plain<()> = scheduler
        .submit(asked(), &[], move |context| {
            for _ in 0..2 {
                let other = receive.recv().unwrap();
                report
                    .send((context.id(), other.id(), other.wait_finished().err()))
                    .unwrap();
            }
            Ok(())
        })
        .unwrap();
    let user: Plain<()> = scheduler.submit(asked(), &[&first], |_| Ok(())).unwrap();
    assert_eq!(user.status().state, TaskState::Blocked);
    send.send(first.clone()).unwrap();
    send.send(user.clone()).unwrap();
    for target in [first.id(), user.id()] {
        assert_eq!(
            seen.recv().unwrap(),
            (first.id(), target, Some(Error::Deadlock(target)))
        );
    }
    done(&user);
    let other = Scheduler::new(slots(1));
    let foreign = other.submit::<(), ModelError, _>(asked(), &[&first], |_| Ok(()));
    assert_eq!(foreign.err(), Some(Error::Foreign));
    let inner = scheduler.clone();
    let inside: Plain<Option<Error>> = scheduler
        .submit(asked(), &[], move |_| Ok(inner.close().err()))
        .unwrap();
    assert_eq!(done(&inside), Some(Error::HoldsSlot));
}

#[test]
fn a_lower_limit_takes_effect_at_the_next_block() {
    let scheduler = Scheduler::new(slots(3));
    let start = Arc::new(Barrier::new(4));
    let lowered = Arc::new(Barrier::new(4));
    let active = Arc::new(AtomicUsize::new(0));
    let tasks: Vec<Plain<usize>> = (0..3)
        .map(|_| {
            let (start, lowered, active) = (start.clone(), lowered.clone(), active.clone());
            scheduler
                .submit(asked(), &[], move |_| {
                    start.wait();
                    lowered.wait();
                    let mut most = 0;
                    for _ in 0..200 {
                        checkpoint()?;
                        most = most.max(active.fetch_add(1, SeqCst) + 1);
                        thread::yield_now();
                        active.fetch_sub(1, SeqCst);
                    }
                    Ok(most)
                })
                .unwrap()
        })
        .collect();
    start.wait();
    assert_eq!(scheduler.stats().running, 3);
    scheduler.set_limit(1);
    assert_eq!(scheduler.stats().running, 3);
    lowered.wait();
    scheduler.wait_within_limit().unwrap();
    assert!(scheduler.stats().running <= 1);
    for task in &tasks {
        assert_eq!(done(task), 1);
    }
    scheduler.set_limit(0);
    let paused: Plain<()> = scheduler.submit(asked(), &[], |_| Ok(())).unwrap();
    assert_eq!(paused.status().state, TaskState::Queued);
    scheduler.set_limit(2);
    done(&paused);
}

#[test]
fn blocking_calls_leave_the_only_compute_slot_and_stay_bounded() {
    let scheduler = Scheduler::new(slots(1));
    scheduler.set_io_limit(slots(1));
    let (send, receive) = channel::<u32>();
    let reader: Plain<u32> = scheduler
        .submit(asked(), &[], move |_| {
            let value = blocking(|| receive.recv().unwrap()).map_err(ModelError::from)?;
            Ok(value + 1)
        })
        .unwrap();
    // The writer can only run because the reader gave up its slot.
    let writer: Plain<()> = scheduler
        .submit(TaskSpec::new(Queue::Background), &[], move |_| {
            send.send(41).unwrap();
            Ok(())
        })
        .unwrap();
    done(&writer);
    assert_eq!(done(&reader), 42);
    let active = Arc::new(AtomicUsize::new(0));
    let reads: Vec<Plain<usize>> = (0..6)
        .map(|i| {
            let active = active.clone();
            let count = move || {
                let now = active.fetch_add(1, SeqCst) + 1;
                thread::yield_now();
                active.fetch_sub(1, SeqCst);
                now
            };
            let spec = if i % 2 == 0 { asked() } else { asked().io() };
            scheduler
                .submit(spec, &[], move |_| {
                    Ok(blocking(count).map_err(ModelError::from)?)
                })
                .unwrap()
        })
        .collect();
    assert!(reads.iter().all(|task| done(task) == 1));
    assert_eq!((scheduler.stats().io_peak, scheduler.stats().peak), (1, 1));
}

#[test]
fn threads_of_a_library_count_against_the_limit_until_its_call_ends() {
    let scheduler = Scheduler::new(slots(2));
    let running = scheduler.clone();
    let queued = scheduler
        .enter(asked(), || {
            charge(slots(4), || {
                let task: Plain<()> = running.submit(asked(), &[], |_| Ok(())).unwrap();
                let stats = running.stats();
                assert_eq!((stats.running, stats.queued), (4, 1));
                task
            })
        })
        .unwrap();
    done(&queued);
    scheduler.wait_within_limit().unwrap();
    let outside = charge(slots(4), || scheduler.stats().running);
    assert_eq!(outside, 0);
}

#[test]
fn documents_take_turns_whatever_the_queue_lengths() {
    let scheduler = Scheduler::new(slots(1));
    let log = Arc::default();
    let (_plug, open) = plug(&scheduler);
    let (a, b) = (asked().document(document()), asked().document(document()));
    let mut tasks: Vec<_> = (0..5).map(|_| note(&scheduler, &log, a, "a")).collect();
    tasks.extend((0..2).map(|_| note(&scheduler, &log, b, "b")));
    open.send(()).unwrap();
    tasks.iter().for_each(done);
    assert_eq!(*log.lock().unwrap(), ["a", "b", "a", "b", "a", "a", "a"]);
}

#[test]
fn urgent_work_goes_first_but_every_class_gets_a_turn() {
    let scheduler = Scheduler::new(slots(1));
    let log = Arc::default();
    let (_plug, open) = plug(&scheduler);
    let mut tasks = vec![
        note(&scheduler, &log, TaskSpec::new(Queue::Background), "later"),
        note(&scheduler, &log, asked(), "save"),
    ];
    let input = TaskSpec::new(Queue::Interactive);
    tasks.extend((0..20).map(|_| note(&scheduler, &log, input, "input")));
    open.send(()).unwrap();
    tasks.iter().for_each(done);
    let order = std::mem::take(&mut *log.lock().unwrap());
    assert_eq!(order.iter().position(|&n| n == "save"), Some(8));
    assert_eq!(order.iter().position(|&n| n == "later"), Some(9));

    let (_plug, open) = plug(&scheduler);
    let late = asked().deadline(Instant::now());
    let mut tasks = vec![
        note(&scheduler, &log, asked(), "export"),
        note(&scheduler, &log, late, "overdue"),
    ];
    tasks.extend((0..4).map(|_| note(&scheduler, &log, input, "input")));
    open.send(()).unwrap();
    tasks.iter().for_each(done);
    assert_eq!(
        *log.lock().unwrap(),
        ["input", "overdue", "input", "input", "input", "export"]
    );
}

#[test]
fn a_long_task_makes_room_for_input_and_for_other_documents() {
    let scheduler = Scheduler::new(slots(1));
    let long = asked().document(document());
    for guest in [
        TaskSpec::new(Queue::Interactive).document(document()),
        asked().document(document()),
    ] {
        let served = Arc::new(AtomicBool::new(false));
        let (entered, running) = channel();
        let flag = served.clone();
        let task: Plain<()> = scheduler
            .submit(long, &[], move |_| {
                entered.send(()).unwrap();
                // Ends only if the guest is served in the middle of this task.
                while !flag.load(SeqCst) {
                    checkpoint()?;
                }
                Ok(())
            })
            .unwrap();
        running.recv().unwrap();
        let visitor: Plain<()> = scheduler
            .submit(guest, &[], move |_| {
                served.store(true, SeqCst);
                Ok(())
            })
            .unwrap();
        done(&visitor);
        done(&task);
        assert!(task.timeline().resumed.is_some());
    }
    assert_eq!(scheduler.stats().peak, 1);
}

#[test]
fn awaited_work_inherits_urgency_through_its_dependencies() {
    let scheduler = Scheduler::new(slots(1));
    let (_plug, open) = plug(&scheduler);
    let low = TaskSpec::new(Queue::Background);
    let base: Plain<()> = scheduler.submit(low, &[], |_| Ok(())).unwrap();
    let middle: Plain<()> = scheduler.submit(low, &[&base], |_| Ok(())).unwrap();
    assert_eq!(base.status().queue, Queue::Background);
    let top: Plain<()> = scheduler
        .submit(TaskSpec::new(Queue::Interactive), &[&middle], |_| Ok(()))
        .unwrap();
    assert_eq!(base.status().queue, Queue::Interactive);
    assert_eq!(middle.status().queue, Queue::Interactive);
    open.send(()).unwrap();
    done(&top);
}

#[test]
fn cancelled_work_publishes_nothing_and_shared_work_survives_one_consumer() {
    let scheduler = Scheduler::new(slots(1));
    let (blocker, open) = plug(&scheduler);
    let ran = Arc::new(AtomicBool::new(false));
    let flag = ran.clone();
    let queued: Plain<()> = scheduler
        .submit(asked(), &[], move |_| {
            flag.store(true, SeqCst);
            Ok(())
        })
        .unwrap();
    let user: Plain<()> = scheduler.submit(asked(), &[&queued], |_| Ok(())).unwrap();
    assert_eq!(queued.cancel(), Cancellation::StillNeeded);
    assert_eq!(user.cancel(), Cancellation::Requested);
    // The last consumer left, so the dependency goes as well.
    assert_eq!(queued.status().state, TaskState::Cancelled);
    assert_eq!(user.result(), Some(Err(TaskError::Cancelled)));

    let shared: Plain<u32> = scheduler.submit(asked(), &[], |_| Ok(3)).unwrap();
    let other = shared.clone();
    assert_eq!(shared.cancel(), Cancellation::StillNeeded);

    // The running body ignores the request and still returns a value.
    assert_eq!(blocker.cancel(), Cancellation::Requested);
    open.send(()).unwrap();
    assert_eq!(ended(&blocker), Err(TaskError::Cancelled));
    assert_eq!(done(&other), 3);
    assert_eq!(shared.result(), Some(Err(TaskError::Cancelled)));
    assert!(!ran.load(SeqCst));
}

#[test]
fn a_commit_section_finishes_once_entered_and_is_closed_to_cancelled_tasks() {
    let scheduler = Scheduler::new(slots(2));
    let value = Arc::new(AtomicUsize::new(0));
    for inside in [true, false] {
        value.store(0, SeqCst);
        let (entered, running) = channel();
        let (open, gate): (Sender<()>, Receiver<()>) = channel();
        let target = value.clone();
        let task: Plain<()> = scheduler
            .submit(asked(), &[], move |_| {
                let pause = || {
                    entered.send(()).unwrap();
                    gate.recv().unwrap();
                };
                if !inside {
                    pause();
                }
                commit(|| {
                    if inside {
                        pause();
                    }
                    checkpoint()?;
                    target.store(7, SeqCst);
                    Ok(())
                })
            })
            .unwrap();
        running.recv().unwrap();
        let answer = task.cancel();
        open.send(()).unwrap();
        let result = ended(&task);
        if inside {
            assert_eq!(answer, Cancellation::Committing);
            assert!(result.is_ok() && task.committed());
            assert!(task.timeline().published <= task.timeline().finished);
        } else {
            assert_eq!(answer, Cancellation::Requested);
            assert_eq!(result, Err(TaskError::Cancelled));
        }
        assert_eq!(value.load(SeqCst), if inside { 7 } else { 0 });
    }
}

#[test]
fn failures_and_panics_reach_dependents_and_return_the_slot() {
    let scheduler = Scheduler::new(slots(1));
    let failed: Plain<()> = scheduler
        .submit(asked(), &[], |_| Err(ModelError::ReadOnly.into()))
        .unwrap();
    let broken: Plain<()> = scheduler
        .submit(asked(), &[], |_| panic!("expected by the test"))
        .unwrap();
    for (task, reason) in [
        (&failed, TaskError::Failed(ModelError::ReadOnly)),
        (&broken, TaskError::InternalError),
    ] {
        assert_eq!(ended(task), Err(reason));
        let user: Plain<()> = scheduler.submit(asked(), &[task], |_| Ok(())).unwrap();
        assert_eq!(ended(&user), Err(TaskError::Dependency(task.id())));
    }
    let after: Plain<u8> = scheduler.submit(asked(), &[], |_| Ok(1)).unwrap();
    assert_eq!(done(&after), 1);
}

struct Traced(Sender<ThreadId>);

impl Drop for Traced {
    fn drop(&mut self) {
        self.0.send(thread::current().id()).unwrap();
    }
}

#[test]
fn the_interface_thread_never_waits_or_releases_large_results() {
    thread::spawn(|| {
        mark_interface_thread();
        let me = thread::current().id();
        let scheduler = Scheduler::new(slots(1));
        let (dropped, seen) = channel();
        let (open, gate) = channel::<()>();
        let sender = dropped.clone();
        let task: Plain<Traced> = scheduler
            .submit(asked(), &[], move |_| {
                gate.recv().unwrap();
                Ok(Traced(sender))
            })
            .unwrap();
        assert_eq!(task.wait_finished().err(), Some(Error::InterfaceThread));
        assert_eq!(scheduler.enter(asked(), || ()), Err(Error::InterfaceThread));
        assert_eq!(blocking(|| ()), Err(Error::InterfaceThread));
        assert_eq!(scheduler.wait_within_limit(), Err(Error::InterfaceThread));
        assert!(!task.status().state.is_final());
        open.send(()).unwrap();
        while !task.status().state.is_final() {
            thread::yield_now();
        }
        drop(task);
        assert_ne!(seen.recv().unwrap(), me);

        let (_plug, open) = plug(&scheduler);
        let body = Traced(dropped.clone());
        let queued: Plain<()> = scheduler
            .submit(asked(), &[], move |_| {
                drop(body);
                Ok(())
            })
            .unwrap();
        queued.cancel();
        scheduler.discard(Traced(dropped));
        open.send(()).unwrap();
        assert_ne!(seen.recv().unwrap(), me);
        assert_ne!(seen.recv().unwrap(), me);

        // Closing cancels everything but does not wait here.
        let (busy, open) = plug(&scheduler);
        assert_eq!(scheduler.close(), Err(Error::InterfaceThread));
        assert!(busy.status().cancel_requested && scheduler.is_closed());
        assert!(!busy.status().state.is_final());
        open.send(()).unwrap();
    })
    .join()
    .unwrap();
}

fn squares(limit: usize, width: usize) -> (Vec<u64>, usize) {
    let scheduler = Scheduler::new(slots(limit));
    let mut out = vec![0; 1000];
    let threads = scheduler
        .enter(asked(), || {
            spread(
                slots(width),
                out.chunks_mut(7).enumerate(),
                &mut (),
                |(), (i, part)| {
                    for (j, value) in part.iter_mut().enumerate() {
                        *value = ((i * 7 + j) as u64).pow(2);
                    }
                    Ok::<_, ModelError>(())
                },
            )
            .unwrap()
            .threads
        })
        .unwrap();
    assert!(scheduler.stats().peak <= limit);
    (out, threads)
}

#[test]
fn spread_blocks_match_for_every_limit_and_report_the_first_failure() {
    let expected: Vec<u64> = (0..1000u64).map(|n| n * n).collect();
    for limit in [1, 2, 3, 8] {
        let (values, threads) = squares(limit, 8);
        assert_eq!(values, expected);
        assert_eq!(threads, limit);
        let both = Barrier::new(limit.min(2));
        let failure = Scheduler::new(slots(limit)).enter(asked(), || {
            spread(slots(limit), 0..64, &mut (), |(), i| {
                if i < both_width(limit) {
                    both.wait();
                }
                if i >= 1 { Err(i) } else { Ok(()) }
            })
        });
        assert_eq!(failure.unwrap().unwrap_err(), SpreadError::Step(1));
    }
}

#[test]
fn spread_never_starts_more_threads_than_blocks() {
    for blocks in 1..6 {
        let scheduler = Scheduler::new(slots(8));
        let first = Barrier::new(blocks);
        let done = scheduler.enter(asked(), || {
            spread(slots(8), 0..blocks, &mut (), |(), _| {
                // Every block waits here, so each needs its own thread.
                first.wait();
                Ok::<_, ModelError>(())
            })
        });
        assert_eq!(done.unwrap().unwrap().threads, blocks);
        assert_eq!(scheduler.stats().peak, blocks);
    }
}

fn both_width(limit: usize) -> usize {
    if limit == 1 { 0 } else { 2 }
}

#[test]
fn helpers_join_a_raised_limit_leave_a_lowered_one_and_may_not_wait() {
    let scheduler = Scheduler::new(slots(1));
    let pair = Barrier::new(2);
    let control = scheduler.clone();
    let ready: Plain<()> = scheduler.submit(asked(), &[], |_| Ok(())).unwrap();
    done(&ready);
    let result = scheduler
        .enter(asked(), || {
            spread(slots(4), 0..200, &mut (), |(), i| {
                match i {
                    0 => control.set_limit(2),
                    // Two threads must meet here, so the raised limit was used.
                    1 | 2 => drop(pair.wait()),
                    3 => control.set_limit(1),
                    4 => assert_eq!(blocking(|| ()), Err(Error::HoldsSlot)),
                    _ => {}
                }
                checkpoint()
            })
        })
        .unwrap()
        .unwrap();
    assert_eq!(result.threads, 2);
    assert_eq!((scheduler.stats().running, scheduler.stats().peak), (0, 2));
}

#[test]
fn a_dependency_graph_gives_the_same_values_for_every_limit() {
    let run = |limit| {
        let scheduler = Scheduler::new(slots(limit));
        let mut tasks: Vec<Plain<u64>> = Vec::new();
        for i in 0..120u64 {
            let inputs: Vec<Plain<u64>> = [i / 2, i / 3, i.saturating_sub(1)]
                .into_iter()
                .filter(|&j| j < i)
                .map(|j| tasks[j as usize].clone())
                .collect();
            let after: Vec<&Handle> = inputs.iter().map(|task| &**task).collect();
            let values = inputs.clone();
            let task = scheduler
                .submit(asked(), &after, move |_| {
                    values.iter().try_fold(i, |sum, task| {
                        checkpoint()?;
                        let value = task.result().expect("finished input").unwrap();
                        Ok(sum.wrapping_mul(31).wrapping_add(value))
                    })
                })
                .unwrap();
            tasks.push(task);
        }
        let values: Vec<u64> = tasks.iter().map(done).collect();
        assert!(scheduler.stats().peak <= limit);
        scheduler.close().unwrap();
        assert_eq!(scheduler.stats().threads, 0);
        values
    };
    let serial = run(1);
    for limit in [2, 3, 8] {
        assert_eq!(run(limit), serial);
    }
}

#[test]
fn closing_stops_queued_and_running_work_and_refuses_new_tasks() {
    let scheduler = Scheduler::new(slots(1));
    let (entered, running) = channel();
    let doc = document();
    let endless = |entered: Sender<()>| {
        move |_: &eoc_model::tasks::TaskContext| -> Result<(), TaskError<ModelError>> {
            entered.send(()).unwrap();
            loop {
                checkpoint()?;
            }
        }
    };
    let own: Plain<()> = scheduler
        .submit(asked().document(doc), &[], endless(entered.clone()))
        .unwrap();
    running.recv().unwrap();
    scheduler.cancel_document(doc);
    assert_eq!(ended(&own), Err(TaskError::Cancelled));
    let task: Plain<()> = scheduler.submit(asked(), &[], endless(entered)).unwrap();
    running.recv().unwrap();
    let queued: Plain<()> = scheduler.submit(asked(), &[], |_| Ok(())).unwrap();
    scheduler.close().unwrap();
    for task in [&task, &queued] {
        assert_eq!(task.result(), Some(Err(TaskError::Cancelled)));
    }
    let late = scheduler.submit::<(), ModelError, _>(asked(), &[], |_| Ok(()));
    assert_eq!(late.err(), Some(Error::Closed));
}

#[test]
fn process_shares_are_lent_and_returned_without_exceeding_the_total() {
    let mut shares = Shares::new(slots(4));
    let (a, b) = (shares.join(), shares.join());
    assert_eq!(shares.set_demand(a, 9), [(a, 4)]);
    // B gets nothing until A confirms that its slots are free.
    assert_eq!(shares.set_demand(b, 9), [(a, 2)]);
    assert_eq!((shares.held(), shares.limit(b)), (4, Some(0)));
    assert_eq!(shares.confirm(a, 3), [(b, 1)]);
    assert_eq!(shares.confirm(a, 2), [(b, 2)]);
    assert_eq!(shares.set_demand(b, 1), [(b, 1)]);
    assert_eq!(shares.confirm(b, 1), [(a, 3)]);
    assert_eq!(shares.leave(a), []);
    assert_eq!(shares.set_demand(b, 9), [(b, 4)]);

    let mut single = Shares::new(slots(1));
    let (a, b) = (single.join(), single.join());
    assert_eq!(single.set_demand(a, 1), [(a, 1)]);
    assert_eq!(single.set_demand(b, 1), []);
    assert_eq!(single.rotate(), [(a, 0)]);
    assert_eq!(single.confirm(a, 0), [(b, 1)]);
    assert_eq!(single.held(), 1);
}

#[test]
fn waiting_for_a_lock_or_for_news_gives_up_the_only_slot() {
    let scheduler = Scheduler::new(slots(1));
    let shared = Arc::new(Mutex::new(Vec::new()));
    let (entered, running) = channel();
    let (open, gate) = channel::<()>();
    let value = shared.clone();
    let holder: Plain<()> = scheduler
        .submit(asked(), &[], move |_| {
            let mut value = lock(&value).map_err(ModelError::from)?.unwrap();
            entered.send(()).unwrap();
            // Gives the slot away while the lock is held.
            blocking(|| gate.recv().unwrap()).map_err(ModelError::from)?;
            value.push("holder");
            Ok(())
        })
        .unwrap();
    running.recv().unwrap();
    let value = shared.clone();
    let user: Plain<()> = scheduler
        .submit(asked(), &[], move |_| {
            lock(&value)
                .map_err(ModelError::from)?
                .unwrap()
                .push("user");
            Ok(())
        })
        .unwrap();
    while user.timeline().blocked.is_none() {
        thread::yield_now();
    }
    let watched = holder.clone();
    let watcher: Plain<TaskState> = scheduler
        .submit(asked(), &[], move |_| {
            let mut watch = watched.subscribe();
            open.send(()).unwrap();
            loop {
                let status = watch.next(Duration::from_secs(60)).expect("an end");
                if status.state.is_final() {
                    return Ok(status.state);
                }
            }
        })
        .unwrap();
    assert_eq!(done(&watcher), TaskState::Completed);
    done(&user);
    assert_eq!(*shared.lock().unwrap(), ["holder", "user"]);
    assert_eq!(scheduler.stats().peak, 1);
}

#[test]
fn detached_tasks_outlive_handles_and_documents_but_not_a_canceller() {
    let scheduler = Scheduler::new(slots(1));
    scheduler.set_queue_limit(slots(2));
    let (_plug, open) = plug(&scheduler);
    let doc = document();
    let (ran, seen) = channel();
    let start = |name: &'static str| {
        let ran = ran.clone();
        let spec = asked().document(doc).detached();
        scheduler.submit::<(), ModelError, _>(spec, &[], move |_| {
            ran.send(name).unwrap();
            Ok(())
        })
    };
    drop(start("kept").unwrap());
    let stopped = start("stopped").unwrap();
    assert_eq!(start("refused").err(), Some(Error::QueueFull));
    scheduler.cancel_document(doc);
    assert_eq!(stopped.canceller().cancel(), Cancellation::Requested);
    assert_eq!(stopped.wait(), Err(TaskError::Cancelled));
    let asked_to_stop = start("asked").unwrap();
    assert_eq!(asked_to_stop.cancel(), Cancellation::Requested);
    open.send(()).unwrap();
    assert_eq!(seen.recv().unwrap(), "kept");
    scheduler.close().unwrap();
    drop(ran);
    assert!(seen.recv().is_err());
}

#[test]
fn every_thread_of_a_task_charges_that_task_until_its_result_is_released() {
    let ledger = Ledger::default();
    let scheduler = Scheduler::with_ledger(slots(3), ledger.clone());
    let task: Task<Reservation, ModelError> = scheduler
        .submit(asked(), &[], |context| {
            let all = Barrier::new(3);
            let mut own = Vec::new();
            let done = spread(slots(3), 0..3, &mut own, |held: &mut Vec<Charge>, _| {
                held.push(memory::reserve(Category::Scratch, 100)?);
                all.wait();
                Ok::<_, ModelError>(())
            });
            assert_eq!(done.unwrap().threads, 3);
            context.reserve(7)
        })
        .unwrap();
    task.wait_finished().unwrap();
    let usage = task.status().usage;
    assert_eq!((usage.held_bytes, usage.peak_bytes), (7, 300));
    let held = task.wait().unwrap();
    assert_eq!((held.bytes(), ledger.usage().bytes), (7, 7));
    drop(held);
    assert_eq!(ledger.usage().bytes, 0);
}

#[test]
fn a_cancellation_inside_a_commit_section_never_hides_how_it_failed() {
    let scheduler = Scheduler::new(slots(1));
    let (entered, running) = channel();
    let (open, gate) = channel::<()>();
    let task: Plain<()> = scheduler
        .submit(asked(), &[], move |_| {
            commit(|| {
                entered.send(()).unwrap();
                gate.recv().unwrap();
                Err::<(), _>(ModelError::InternalError)
            })?;
            Ok(())
        })
        .unwrap();
    running.recv().unwrap();
    assert_eq!(task.cancel(), Cancellation::Committing);
    open.send(()).unwrap();
    let failure = TaskError::Failed(ModelError::InternalError);
    assert_eq!(ended(&task), Err(failure));
    assert!(!task.committed());
}

#[test]
fn waiting_for_a_shared_lock_hands_the_only_slot_to_other_work() {
    let scheduler = Scheduler::new(slots(1));
    let value = Arc::new(std::sync::RwLock::new(1));
    let writer = value.write().unwrap();
    let (entered, running) = channel();
    let reader: Plain<i32> = {
        let value = value.clone();
        scheduler
            .submit(asked(), &[], move |_| {
                entered.send(()).unwrap();
                let guard = eoc_model::tasks::read(&value).map_err(ModelError::from)?;
                Ok(*guard.unwrap())
            })
            .unwrap()
    };
    running.recv().unwrap();
    // Runs only because the reader gave its slot back.
    let other: Plain<()> = scheduler.submit(asked(), &[], |_| Ok(())).unwrap();
    done(&other);
    drop(writer);
    assert_eq!(done(&reader), 1);
    assert_eq!(scheduler.stats().peak, 1);
}
