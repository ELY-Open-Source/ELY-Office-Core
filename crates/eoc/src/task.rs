mod pool;

pub(crate) use pool::Pool;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use crate::Reservation;
use crate::model::memory::{self, Category, Charge, MemoryError, Priority, Scope};

static NEXT_TASK: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaskId(u64);

/// Service class. Lower classes still get every fourth dispatch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Queue {
    Interactive,
    #[default]
    Standard,
    Background,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskProgress {
    pub done: u64,
    /// `None` while the amount of work is unknown.
    pub total: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskUsage {
    /// Includes results that the caller has not released yet.
    pub held_bytes: u64,
    pub peak_bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskStatus {
    pub id: TaskId,
    pub queue: Queue,
    pub state: TaskState,
    pub cancel_requested: bool,
    pub progress: TaskProgress,
    pub waited: Duration,
    pub ran: Duration,
    pub usage: TaskUsage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskError<E> {
    Failed(E),
    Cancelled,
    ResourceLimit,
    /// Names the quota, the category and the sizes around the refused request.
    Memory(MemoryError),
    /// The task panicked. Nothing it had left uncommitted was published.
    InternalError,
    /// A task cannot wait for itself.
    WouldBlock,
}

struct Progressing {
    state: TaskState,
    progress: TaskProgress,
    started: Option<Instant>,
    finished: Option<Instant>,
    changes: u64,
}

pub(crate) struct Record {
    id: TaskId,
    queue: Queue,
    submitted: Instant,
    cancel: Arc<AtomicBool>,
    account: memory::Task,
    live: Mutex<Progressing>,
    changed: Condvar,
}

impl Record {
    fn new(queue: Queue, account: memory::Task) -> Option<Self> {
        let id = NEXT_TASK
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        Some(Self {
            id: TaskId(id),
            queue,
            submitted: Instant::now(),
            cancel: Arc::default(),
            account,
            live: Mutex::new(Progressing {
                state: TaskState::Queued,
                progress: TaskProgress::default(),
                started: None,
                finished: None,
                changes: 0,
            }),
            changed: Condvar::new(),
        })
    }

    // Every critical section only assigns plain fields, so a poisoned guard is still consistent.
    fn live(&self) -> MutexGuard<'_, Progressing> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update(&self, change: impl FnOnce(&mut Progressing)) {
        let mut live = self.live();
        change(&mut live);
        live.changes += 1;
        drop(live);
        self.changed.notify_all();
    }

    fn start(&self) {
        self.update(|live| {
            live.state = TaskState::Running;
            live.started = Some(Instant::now());
        });
    }

    fn finish(&self, state: TaskState) {
        self.account.release_scratch();
        if state == TaskState::Cancelled {
            self.account.cancel();
        }
        self.update(|live| {
            live.state = state;
            live.finished = Some(Instant::now());
        });
        let status = self.status();
        eprintln!(
            "stage=task id={} queue={:?} state={state:?} waited_us={} ran_us={} peak_bytes={}",
            self.id.0,
            self.queue,
            status.waited.as_micros(),
            status.ran.as_micros(),
            status.usage.peak_bytes
        );
    }

    /// Report that the task's memory use changed.
    pub(crate) fn touch(&self) {
        self.update(|_| {});
    }

    fn describe(&self, live: &Progressing) -> TaskStatus {
        let end = live.finished.unwrap_or_else(Instant::now);
        TaskStatus {
            id: self.id,
            queue: self.queue,
            state: live.state,
            cancel_requested: self.cancel.load(Ordering::Acquire),
            progress: live.progress,
            waited: live.started.unwrap_or(end) - self.submitted,
            ran: live.started.map_or(Duration::ZERO, |start| end - start),
            usage: self
                .account
                .usage()
                .map_or_else(TaskUsage::default, |usage| TaskUsage {
                    held_bytes: usage.bytes,
                    peak_bytes: usage.peak,
                }),
        }
    }

    fn status(&self) -> TaskStatus {
        self.describe(&self.live())
    }
}

/// What a running task sees of its own handle.
pub struct TaskContext {
    record: Arc<Record>,
}

impl TaskContext {
    pub fn id(&self) -> TaskId {
        self.record.id
    }

    pub fn cancelled(&self) -> bool {
        self.record.cancel.load(Ordering::Acquire)
    }

    pub(crate) fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.record.cancel
    }

    pub fn check<E>(&self) -> Result<(), TaskError<E>> {
        if self.cancelled() {
            return Err(TaskError::Cancelled);
        }
        Ok(())
    }

    pub fn progress(&self, done: u64, total: Option<u64>) {
        self.record
            .update(|live| live.progress = TaskProgress { done, total });
    }

    /// Count bytes against the engine's ledger until the reservation is dropped.
    pub fn reserve<E>(&self, bytes: u64) -> Result<Reservation, TaskError<E>> {
        let scope = self.record.account.scope(Priority::Ordinary);
        let charge = scope
            .reserve(Category::Scratch, bytes)
            .map_err(TaskError::Memory)?;
        Ok(self.hold(charge))
    }

    /// Report the release of a charge as a change of this task.
    pub(crate) fn hold(&self, charge: Charge) -> Reservation {
        self.record.touch();
        Reservation::new(charge, &self.record)
    }

    /// Charge work to this task, and to its document when both use the same ledger.
    pub(crate) fn scope_on(&self, document: Option<&Scope>, priority: Priority) -> Scope {
        self.record.account.scope_on(document, priority)
    }
}

type Outcome<T, E> = Arc<Mutex<Option<Result<T, TaskError<E>>>>>;

/// A submitted task. Dropping the handle lets the task finish without a consumer.
pub struct Task<T, E> {
    record: Arc<Record>,
    pool: Weak<Pool>,
    outcome: Outcome<T, E>,
}

impl<T, E> Task<T, E> {
    pub fn id(&self) -> TaskId {
        self.record.id
    }

    pub fn status(&self) -> TaskStatus {
        self.record.status()
    }

    pub fn canceller(&self) -> Canceller {
        Canceller {
            record: Arc::clone(&self.record),
            pool: self.pool.clone(),
        }
    }

    pub fn cancel(&self) {
        self.canceller().cancel();
    }

    /// Dropping the subscription ends it. Intermediate progress is merged, the final state is kept.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            record: Arc::clone(&self.record),
            seen: None,
        }
    }

    /// Block until the task ends. A worker thread runs a queued task in place instead of waiting.
    pub fn wait(self) -> Result<T, TaskError<E>> {
        if let Some(pool) = self.pool.upgrade() {
            if pool::is_running(self.record.id) {
                return Err(TaskError::WouldBlock);
            }
            pool.run_in_place(self.record.id);
        }
        let mut live = self.record.live();
        while !live.state.is_final() {
            live = self
                .record
                .changed
                .wait(live)
                .unwrap_or_else(PoisonError::into_inner);
        }
        drop(live);
        self.outcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or(Err(TaskError::Cancelled))
    }
}

/// Requests cancellation from any thread, including from inside the task.
#[derive(Clone)]
pub struct Canceller {
    record: Arc<Record>,
    pool: Weak<Pool>,
}

impl Canceller {
    pub fn cancel(&self) {
        self.record.cancel.store(true, Ordering::Release);
        if let Some(pool) = self.pool.upgrade() {
            pool.withdraw(self.record.id);
        }
    }
}

pub struct Subscription {
    record: Arc<Record>,
    seen: Option<u64>,
}

impl Subscription {
    /// Wait for a status this subscription has not reported. `None` means the time ran out
    /// or nothing changed since the final status. Releasing a result updates its usage.
    pub fn next(&mut self, timeout: Duration) -> Option<TaskStatus> {
        let record = &self.record;
        let seen = self.seen;
        let (live, _) = record
            .changed
            .wait_timeout_while(record.live(), timeout, |live| {
                seen == Some(live.changes) && !live.state.is_final()
            })
            .unwrap_or_else(PoisonError::into_inner);
        if seen == Some(live.changes) {
            return None;
        }
        self.seen = Some(live.changes);
        Some(record.describe(&live))
    }
}
