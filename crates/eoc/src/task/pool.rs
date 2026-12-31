use std::cell::RefCell;
use std::collections::VecDeque;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};

use super::{Outcome, Queue, Record, Task, TaskContext, TaskError, TaskId, TaskState};
use crate::EngineError;
use crate::model::memory::{Ledger, Priority};

const FAIR_TURN: u64 = 4;

thread_local! {
    static RUNNING: RefCell<Vec<TaskId>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn is_running(id: TaskId) -> bool {
    RUNNING.with_borrow(|ids| ids.contains(&id))
}

struct Entry {
    record: Arc<Record>,
    run: Box<dyn FnOnce(&TaskContext) -> TaskState + Send>,
}

#[derive(Default)]
struct Queues {
    waiting: [VecDeque<Entry>; 3],
    turn: u64,
    idle: usize,
    running: Vec<Arc<Record>>,
    threads: Vec<JoinHandle<()>>,
    closed: bool,
}

impl Queues {
    fn queued(&self) -> usize {
        self.waiting.iter().map(VecDeque::len).sum()
    }

    fn next(&mut self) -> Option<Entry> {
        let mut ready = self.waiting.iter_mut().filter(|queue| !queue.is_empty());
        // The turn only advances with a dispatch, so idle wakeups cannot change the order.
        let turn = self.turn + 1;
        let queue = if turn.is_multiple_of(FAIR_TURN) {
            ready.min_by_key(|queue| queue[0].record.id)
        } else {
            ready.next()
        };
        let entry = queue?.pop_front();
        self.turn = turn;
        entry
    }

    fn remove(&mut self, id: TaskId) -> Option<Entry> {
        self.waiting.iter_mut().find_map(|queue| {
            let at = queue.iter().position(|entry| entry.record.id == id)?;
            queue.remove(at)
        })
    }
}

pub(crate) struct Pool {
    parallelism: NonZeroUsize,
    capacity: usize,
    pub(crate) ledger: Ledger,
    queues: Mutex<Queues>,
    ready: Condvar,
}

pub(crate) struct Load {
    pub queued: usize,
    pub running: usize,
    pub threads: usize,
}

impl Pool {
    pub fn new(parallelism: NonZeroUsize, capacity: usize, ledger: Ledger) -> Self {
        Self {
            parallelism,
            capacity,
            ledger,
            queues: Mutex::default(),
            ready: Condvar::new(),
        }
    }

    // Tasks run outside this lock, so no panic can leave the queues half updated.
    fn queues(&self) -> MutexGuard<'_, Queues> {
        self.queues.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn load(&self) -> Load {
        let queues = self.queues();
        Load {
            queued: queues.queued(),
            running: queues.running.len(),
            threads: queues.threads.len(),
        }
    }

    pub fn is_closed(&self) -> bool {
        self.queues().closed
    }

    pub fn submit<T: Send + 'static, E: Send + 'static>(
        self: &Arc<Self>,
        queue: Queue,
        work: impl FnOnce(&TaskContext) -> Result<T, TaskError<E>> + Send + 'static,
    ) -> Result<Task<T, E>, EngineError> {
        let record =
            Arc::new(Record::new(queue, self.ledger.task(None)).ok_or(EngineError::ResourceLimit)?);
        let outcome: Outcome<T, E> = Arc::default();
        let slot = Arc::clone(&outcome);
        let entry = Entry {
            record: Arc::clone(&record),
            run: Box::new(move |context| {
                let result = catch_unwind(AssertUnwindSafe(|| work(context)))
                    .unwrap_or(Err(TaskError::InternalError));
                let state = match &result {
                    Ok(_) => TaskState::Completed,
                    Err(TaskError::Cancelled) => TaskState::Cancelled,
                    Err(_) => TaskState::Failed,
                };
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(result);
                state
            }),
        };
        let mut queues = self.queues();
        if queues.closed {
            return Err(EngineError::Closed);
        }
        if queues.queued() >= self.capacity {
            return Err(EngineError::ResourceLimit);
        }
        if queues.threads.len() < self.parallelism.get() && queues.idle <= queues.queued() {
            let pool = Arc::clone(self);
            match thread::Builder::new()
                .name("eoc-task".into())
                .spawn(move || pool.work())
            {
                Ok(handle) => queues.threads.push(handle),
                Err(error) if queues.threads.is_empty() => {
                    return Err(EngineError::Thread(error.kind()));
                }
                Err(error) => eprintln!(
                    "stage=task_thread running={} code={:?}",
                    queues.threads.len(),
                    error.kind()
                ),
            }
        }
        queues.waiting[queue as usize].push_back(entry);
        drop(queues);
        self.ready.notify_one();
        Ok(Task {
            record,
            pool: Arc::downgrade(self),
            outcome,
        })
    }

    fn work(&self) {
        let mut queues = self.queues();
        loop {
            if let Some(entry) = queues.next() {
                queues.running.push(Arc::clone(&entry.record));
                drop(queues);
                self.run(entry);
                queues = self.queues();
            } else if queues.closed {
                return;
            } else {
                queues.idle += 1;
                queues = self
                    .ready
                    .wait(queues)
                    .unwrap_or_else(PoisonError::into_inner);
                queues.idle -= 1;
            }
        }
    }

    fn run(&self, entry: Entry) {
        let Entry { record, run } = entry;
        let context = TaskContext {
            record: Arc::clone(&record),
        };
        record.start();
        RUNNING.with_borrow_mut(|ids| ids.push(record.id));
        let state = record
            .account
            .scope(Priority::Ordinary)
            .enter(|| run(&context));
        RUNNING.with_borrow_mut(Vec::pop);
        self.queues().running.retain(|r| r.id != record.id);
        record.finish(state);
    }

    pub(super) fn run_in_place(&self, id: TaskId) {
        if RUNNING.with_borrow(Vec::is_empty) {
            return;
        }
        let mut queues = self.queues();
        let Some(entry) = queues.remove(id) else {
            return;
        };
        queues.running.push(Arc::clone(&entry.record));
        drop(queues);
        self.run(entry);
    }

    pub(super) fn withdraw(&self, id: TaskId) {
        let entry = self.queues().remove(id);
        if let Some(Entry { record, run }) = entry {
            drop(run);
            record.finish(TaskState::Cancelled);
        }
    }

    /// Cancel everything. Wait for the threads unless one of them is closing the pool.
    pub fn close(&self) {
        let mut queues = self.queues();
        queues.closed = true;
        let dropped = std::mem::take(&mut queues.waiting);
        for record in &queues.running {
            record.cancel.store(true, Ordering::Release);
        }
        let threads = if RUNNING.with_borrow(Vec::is_empty) {
            std::mem::take(&mut queues.threads)
        } else {
            Vec::new()
        };
        drop(queues);
        self.ready.notify_all();
        for Entry { record, run } in dropped.into_iter().flatten() {
            drop(run);
            record.cancel.store(true, Ordering::Release);
            record.finish(TaskState::Cancelled);
        }
        for handle in threads {
            if handle.join().is_err() {
                eprintln!("stage=task_close code=ThreadPanicked");
            }
        }
    }
}
