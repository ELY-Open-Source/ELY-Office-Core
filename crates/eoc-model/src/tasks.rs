//! One scheduler per host session: compute slots, bounded I/O, dependencies, fairness,
//! cancellation and publication.

mod handle;
mod hold;
mod queue;
mod record;
mod reservation;
mod shares;
mod spread;
mod state;
mod watch;

use std::io::ErrorKind;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use handle::Outcome;
pub use handle::{Canceller, Handle, Subscription, Task, TaskError};
pub use hold::{
    blocking, charge, checkpoint, commit, compute, lock, mark_interface_thread, read,
    require_background, slot_limit,
};
use record::Record;
pub use record::{TaskProgress, TaskState, TaskStatus, TaskUsage, Timeline};
pub use reservation::Reservation;
pub use shares::{ShareId, Shares};
pub use spread::{Spread, SpreadError, spread};
use state::{End, Job, Shared};
pub use watch::Watch;

use crate::memory::{Category, Charge, Ledger, Priority, Scope};
use crate::{DocumentId, ModelError};

/// Blocking calls that may run at once unless the caller sets another limit.
const IO_LIMIT: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskId(u64);

impl TaskId {
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Service classes, most urgent first. A waiting class gets a turn after eight dispatches of
/// others, or right after the next one once its deadline has passed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Queue {
    /// Input, hit tests, due show frames and media control.
    Interactive,
    /// Content of a visible area.
    Visible,
    /// Save, recovery, export and recalculation the user asked for.
    #[default]
    Standard,
    /// Off-screen content and releases.
    Background,
}

impl Queue {
    const ALL: [Self; 4] = [
        Self::Interactive,
        Self::Visible,
        Self::Standard,
        Self::Background,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Work {
    Compute,
    /// Mostly waiting on files, processes or devices.
    Io,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TaskSpec {
    pub work: Work,
    pub queue: Queue,
    pub document: Option<DocumentId>,
    pub deadline: Option<Instant>,
    /// Keep running when the last handle is dropped or the document is closed.
    pub detached: bool,
}

impl TaskSpec {
    pub fn new(queue: Queue) -> Self {
        Self {
            work: Work::Compute,
            queue,
            document: None,
            deadline: None,
            detached: false,
        }
    }

    pub fn io(self) -> Self {
        Self {
            work: Work::Io,
            ..self
        }
    }

    pub fn document(self, document: DocumentId) -> Self {
        Self {
            document: Some(document),
            ..self
        }
    }

    pub fn deadline(self, deadline: Instant) -> Self {
        Self {
            deadline: Some(deadline),
            ..self
        }
    }

    pub fn detached(self) -> Self {
        Self {
            detached: true,
            ..self
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cancellation {
    /// The task publishes nothing. A running body stops at its next checkpoint.
    Requested,
    /// Other consumers keep the task. This handle receives no result.
    StillNeeded,
    /// Inside a commit section. The task reports what actually happened.
    Committing,
    Finished,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InterfaceThread,
    /// The awaited task depends on the waiting one.
    Deadlock(TaskId),
    /// The task belongs to another scheduler.
    Foreign,
    /// The caller occupies a slot or a block of a spread this call would wait for.
    HoldsSlot,
    Cancelled,
    Closed,
    /// The limit of waiting tasks is reached.
    QueueFull,
    Thread(ErrorKind),
}

impl From<Error> for ModelError {
    fn from(error: Error) -> Self {
        match error {
            Error::Cancelled => Self::Cancelled,
            other => Self::Task(other),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub limit: usize,
    pub running: usize,
    pub peak: usize,
    pub queued: usize,
    pub io_limit: usize,
    pub io_running: usize,
    pub io_peak: usize,
    pub io_queued: usize,
    pub threads: usize,
    /// Tasks that have not started, including those waiting for dependencies.
    pub waiting_tasks: usize,
    /// Tasks that started and have not ended, including blocked ones.
    pub started_tasks: usize,
}

/// What a running task sees of itself.
pub struct TaskContext {
    record: Arc<Record>,
}

impl TaskContext {
    pub fn id(&self) -> TaskId {
        self.record.id
    }

    pub fn cancelled(&self) -> bool {
        self.record.cancelled()
    }

    /// The flag to pass to calculations and stream observers.
    pub fn cancel_flag(&self) -> &Arc<AtomicBool> {
        &self.record.cancel
    }

    /// Stop when cancelled, and let more urgent work use the slot. See [`checkpoint`].
    pub fn check<E>(&self) -> Result<(), TaskError<E>> {
        if self.cancelled() || checkpoint().is_err() {
            return Err(TaskError::Cancelled);
        }
        Ok(())
    }

    pub fn progress(&self, done: u64, total: Option<u64>) {
        self.record
            .update(|live| live.status.progress = TaskProgress { done, total });
    }

    /// Count bytes against the scheduler's ledger until the reservation is dropped.
    pub fn reserve<E>(&self, bytes: u64) -> Result<Reservation, TaskError<E>> {
        let scope = self.record.account.scope(Priority::Ordinary);
        let charge = scope
            .reserve(Category::Scratch, bytes)
            .map_err(TaskError::Memory)?;
        Ok(self.hold(charge))
    }

    /// Report the release of a charge as a change of this task.
    pub fn hold(&self, charge: Charge) -> Reservation {
        Reservation::new(charge, &self.record)
    }

    /// Charge work to this task, and to its document when both use the same ledger.
    pub fn scope_on(&self, document: Option<&Scope>, priority: Priority) -> Scope {
        self.record.account.scope_on(document, priority)
    }
}

/// Initial value for a limit. Hosts pass their own share instead.
pub fn available_compute() -> Result<NonZeroUsize, Error> {
    std::thread::available_parallelism().map_err(|error| Error::Thread(error.kind()))
}

struct Owner(Arc<Shared>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.0.change(|state| state.close(None));
    }
}

/// Clones share one set of slots. Dropping the last clone cancels all remaining tasks.
#[derive(Clone)]
pub struct Scheduler(Arc<Owner>);

impl Scheduler {
    pub fn new(limit: NonZeroUsize) -> Self {
        Self::with_ledger(limit, Ledger::default())
    }

    /// Tasks are charged to this ledger.
    pub fn with_ledger(limit: NonZeroUsize, ledger: Ledger) -> Self {
        Self(Arc::new(Owner(Shared::new(limit.get(), IO_LIMIT, ledger))))
    }

    pub fn ledger(&self) -> &Ledger {
        &self.shared().ledger
    }

    fn shared(&self) -> &Arc<Shared> {
        &self.0.0
    }

    /// Change the compute limit. Running work gives slots back at its next checkpoint.
    /// Zero pauses compute work while another process uses the share.
    pub fn set_limit(&self, limit: usize) {
        self.shared().change(|state| {
            state.lanes[Work::Compute as usize].limit = limit;
            state.resized = true;
        });
    }

    pub fn set_io_limit(&self, limit: NonZeroUsize) {
        self.shared().change(|state| {
            state.lanes[Work::Io as usize].limit = limit.get();
            state.resized = true;
        });
    }

    /// Refuse new tasks while this many wait for their start.
    pub fn set_queue_limit(&self, tasks: NonZeroUsize) {
        self.shared()
            .change(|state| state.capacity = Some(tasks.get()));
    }

    /// Wait until no more than the current limit is in use, so the difference can be lent out.
    pub fn wait_within_limit(&self) -> Result<(), Error> {
        self.refuse_waiting()?;
        let mut state = self.shared().lock();
        while state.lanes[Work::Compute as usize].running
            > state.lanes[Work::Compute as usize].limit
        {
            state = self.shared().sleep(state);
        }
        Ok(())
    }

    fn refuse_waiting(&self) -> Result<(), Error> {
        if hold::interface_thread() {
            return Err(Error::InterfaceThread);
        }
        if hold::top().is_some() {
            return Err(Error::HoldsSlot);
        }
        Ok(())
    }

    pub fn stats(&self) -> Stats {
        self.shared().lock().stats()
    }

    pub fn is_closed(&self) -> bool {
        self.shared().lock().closed
    }

    /// Queue a task that starts once every task in `after` has completed. Never waits.
    pub fn submit<T, E, F>(
        &self,
        spec: TaskSpec,
        after: &[&Handle],
        body: F,
    ) -> Result<Task<T, E>, Error>
    where
        T: Send + 'static,
        E: Send + 'static,
        F: FnOnce(&TaskContext) -> Result<T, TaskError<E>> + Send + 'static,
    {
        if after
            .iter()
            .any(|handle| !Arc::ptr_eq(&handle.shared, self.shared()))
        {
            return Err(Error::Foreign);
        }
        let after: Vec<_> = after.iter().map(|handle| handle.id()).collect();
        let record = Record::new(spec.queue, self.ledger());
        let id = record.id;
        let outcome = Arc::new(Outcome::<T, E>::new());
        let context = TaskContext {
            record: record.clone(),
        };
        let target = outcome.clone();
        let job: Job = Box::new(move |shared| {
            if context.cancelled() {
                drop(body);
                return shared.conclude(id, End::Cancelled, || {});
            }
            let account = &context.record.account;
            let scope = account.scope(Priority::Ordinary);
            let result = catch_unwind(AssertUnwindSafe(|| scope.enter(|| body(&context))));
            account.release_scratch();
            let result = match result {
                Ok(result) => result,
                Err(_) => return shared.conclude(id, End::Panicked, || {}),
            };
            let end = match &result {
                Ok(_) => End::Completed,
                Err(TaskError::Cancelled) => End::Cancelled,
                Err(_) => End::Failed,
            };
            shared.conclude(id, end, move || target.store(result));
        });
        self.shared().change(|state| {
            let refused = if state.closed {
                Error::Closed
            } else if state.is_full() {
                Error::QueueFull
            } else {
                state.insert(record.clone(), spec, &after, job);
                return Ok(());
            };
            state.trash.push(Box::new(job));
            Err(refused)
        })?;
        let handle = Handle::new(self.shared().clone(), record);
        Ok(Task::new(handle, outcome))
    }

    /// Run a synchronous call on a compute slot. Nested calls reuse the slot already held.
    pub fn enter<R>(&self, spec: TaskSpec, work: impl FnOnce() -> R) -> Result<R, Error> {
        hold::enter(self.shared(), spec, work)
    }

    /// Cancel the tasks of a closed document, whoever still consumes them. Detached ones go on.
    pub fn cancel_document(&self, document: DocumentId) {
        self.shared()
            .change(|state| state.cancel_document(document));
    }

    /// Release a large value on a compute slot instead of the calling thread.
    pub fn discard<T: Send + 'static>(&self, value: T) {
        self.shared()
            .change(|state| state.dispose(vec![Box::new(value)], self.ledger()));
    }

    /// Cancel all tasks and wait until every thread has left. A thread that may not wait gets the
    /// reason after the cancellation. A task that closes its own scheduler is not cancelled itself.
    pub fn close(&self) -> Result<(), Error> {
        let caller = hold::top().and_then(|hold| hold.task);
        self.shared().change(|state| state.close(caller));
        self.refuse_waiting()?;
        let mut state = self.shared().lock();
        while state.threads > 0 {
            state = self.shared().sleep(state);
        }
        drop(state);
        self.shared().join();
        Ok(())
    }
}
