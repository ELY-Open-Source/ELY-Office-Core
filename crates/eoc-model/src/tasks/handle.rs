use std::fmt;
use std::io::ErrorKind;
use std::ops::Deref;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use super::record::{Record, TaskStatus, Timeline};
use super::state::{End, Shared};
use super::{Cancellation, Error, TaskId, hold};
use crate::memory::MemoryError;

const ACTIVE: u8 = 0;
/// This handle asked for the cancellation the task then received.
const WITHDRAWN: u8 = 1;
/// The task went on for other consumers.
const LEFT: u8 = 2;

/// One consumer's untyped view of a task. Clones are separate consumers.
/// Unless it is detached, a task is cancelled once its last consumer is gone.
pub struct Handle {
    pub(super) shared: Arc<Shared>,
    pub(super) record: Arc<Record>,
    interest: AtomicU8,
}

impl Handle {
    pub(super) fn new(shared: Arc<Shared>, record: Arc<Record>) -> Self {
        Self {
            shared,
            record,
            interest: AtomicU8::new(ACTIVE),
        }
    }

    pub fn id(&self) -> TaskId {
        self.record.id
    }

    pub fn status(&self) -> TaskStatus {
        self.record.status()
    }

    pub fn timeline(&self) -> Timeline {
        self.record.timeline()
    }

    /// Whether a commit section of this task ended successfully.
    pub fn committed(&self) -> bool {
        self.shared.lock().tasks[&self.id()].committed
    }

    /// Cancels for every consumer and may be used inside the task.
    pub fn canceller(&self) -> Canceller {
        Canceller {
            shared: self.shared.clone(),
            id: self.id(),
        }
    }

    /// Dropping the subscription ends it. Intermediate progress is merged, the final state is kept.
    pub fn subscribe(&self) -> Subscription {
        Subscription {
            record: self.record.clone(),
            seen: None,
        }
    }

    /// Give up this handle's interest. Never waits.
    pub fn cancel(&self) -> Cancellation {
        self.shared.change(|state| {
            match self.interest.load(Ordering::Relaxed) {
                LEFT => return Cancellation::StillNeeded,
                WITHDRAWN => return state.cancel(self.id()),
                _ => {}
            }
            let outcome = state.withdraw(self.id(), true);
            let interest = match outcome {
                Cancellation::StillNeeded => LEFT,
                Cancellation::Requested | Cancellation::Committing => WITHDRAWN,
                Cancellation::Finished => ACTIVE,
            };
            self.interest.store(interest, Ordering::Relaxed);
            outcome
        })
    }

    /// Wait for the end of the task. The caller's slot serves other work meanwhile.
    pub fn wait_finished(&self) -> Result<(), Error> {
        hold::wait(&self.shared, self.id())
    }

    fn end(&self) -> Option<End> {
        let end = self.shared.lock().tasks[&self.id()].end?;
        if self.interest.load(Ordering::Relaxed) == LEFT {
            return Some(End::Cancelled);
        }
        if end == End::Completed {
            self.record.deliver();
        }
        Some(end)
    }
}

impl Clone for Handle {
    fn clone(&self) -> Self {
        let interest = self.shared.change(|state| {
            let item = state.tasks.get_mut(&self.id()).expect("held task");
            item.handles += 1;
            let interest = self.interest.load(Ordering::Relaxed);
            if interest == ACTIVE {
                item.consumers += 1;
            }
            interest
        });
        Self {
            shared: self.shared.clone(),
            record: self.record.clone(),
            interest: AtomicU8::new(interest),
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let id = self.id();
        self.shared.change(|state| {
            if *self.interest.get_mut() == ACTIVE {
                state.withdraw(id, false);
            }
            let item = state.tasks.get_mut(&id).expect("held task");
            item.handles -= 1;
            if item.handles == 0 && item.end.is_some() {
                state.tasks.remove(&id);
            }
        });
    }
}

impl fmt::Debug for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.status().fmt(f)
    }
}

/// Requests cancellation from any thread, including from inside the task.
#[derive(Clone)]
pub struct Canceller {
    shared: Arc<Shared>,
    id: TaskId,
}

impl Canceller {
    pub fn cancel(&self) -> Cancellation {
        self.shared.change(|state| state.cancel(self.id))
    }
}

pub struct Subscription {
    record: Arc<Record>,
    seen: Option<u64>,
}

impl Subscription {
    /// Wait for a status this subscription has not reported. `None` means the time ran out
    /// or nothing changed since the final status. Releasing a result updates its usage.
    /// The interface thread and blocks of a spread get the current answer without waiting.
    pub fn next(&mut self, timeout: Duration) -> Option<TaskStatus> {
        if !timeout.is_zero() && !self.record.has_news(self.seen) {
            // A refused wait leaves the answer as it is now.
            let _ = hold::park(|| self.record.wait_news(self.seen, timeout));
        }
        self.record.unseen(&mut self.seen)
    }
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
    /// The wait was refused: it could never end, or this thread must not block.
    /// [`Handle::wait_finished`] gives the reason.
    WouldBlock,
    /// A task this one depended on did not complete.
    Dependency(TaskId),
    Thread(ErrorKind),
}

impl<E> From<E> for TaskError<E> {
    fn from(error: E) -> Self {
        Self::Failed(error)
    }
}

type Finished<T, E> = Result<T, TaskError<E>>;
type Copier<T, E> = fn(&Finished<T, E>) -> Finished<T, E>;

pub(super) struct Outcome<T, E> {
    value: Mutex<Option<Finished<T, E>>>,
    /// Set once a second consumer exists. From then on every consumer receives a copy.
    copy: OnceLock<Copier<T, E>>,
}

impl<T, E> Outcome<T, E> {
    pub fn new() -> Self {
        Self {
            value: Mutex::new(None),
            copy: OnceLock::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Finished<T, E>>> {
        self.value.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn store(&self, result: Finished<T, E>) {
        *self.lock() = Some(result);
    }

    fn take(&self) -> Option<Finished<T, E>> {
        let mut value = self.lock();
        match self.copy.get() {
            Some(copy) => value.as_ref().map(copy),
            None => value.take(),
        }
    }
}

/// Typed handle. Dereferences to [`Handle`] for status, subscription and cancellation.
#[must_use = "dropping the last handle cancels a task that is not detached"]
pub struct Task<T: Send + 'static, E: Send + 'static> {
    handle: Handle,
    outcome: Arc<Outcome<T, E>>,
}

impl<T: Send + 'static, E: Send + 'static> Task<T, E> {
    pub(super) fn new(handle: Handle, outcome: Arc<Outcome<T, E>>) -> Self {
        Self { handle, outcome }
    }

    fn finish(&self, end: End, value: impl FnOnce() -> Option<Finished<T, E>>) -> Finished<T, E> {
        match end {
            End::Completed | End::Failed => value().expect("published result"),
            End::Cancelled => Err(TaskError::Cancelled),
            End::Panicked => Err(TaskError::InternalError),
            End::Dependency(id) => Err(TaskError::Dependency(id)),
            End::Thread(kind) => Err(TaskError::Thread(kind)),
        }
    }

    /// Wait for the result. A waiting task gives its slot to other work, also at a limit of one.
    pub fn wait(self) -> Result<T, TaskError<E>> {
        match self.handle.wait_finished() {
            Ok(()) => {}
            Err(Error::Cancelled) => return Err(TaskError::Cancelled),
            Err(_) => return Err(TaskError::WouldBlock),
        }
        let end = self.handle.end().expect("finished task");
        self.finish(end, || self.outcome.take())
    }
}

impl<T: Clone + Send + 'static, E: Clone + Send + 'static> Task<T, E> {
    /// A copy of the published result, or `None` while the task is unfinished. Never waits.
    pub fn result(&self) -> Option<Result<T, TaskError<E>>> {
        let end = self.handle.end()?;
        Some(self.finish(end, || self.outcome.lock().clone()))
    }
}

impl<T: Clone + Send + 'static, E: Clone + Send + 'static> Clone for Task<T, E> {
    fn clone(&self) -> Self {
        self.outcome.copy.get_or_init(|| Clone::clone);
        Self {
            handle: self.handle.clone(),
            outcome: self.outcome.clone(),
        }
    }
}

impl<T: Send + 'static, E: Send + 'static> Deref for Task<T, E> {
    type Target = Handle;

    fn deref(&self) -> &Handle {
        &self.handle
    }
}

impl<T: Send + 'static, E: Send + 'static> Drop for Task<T, E> {
    fn drop(&mut self) {
        if hold::interface_thread() && self.outcome.lock().is_some() {
            let outcome = std::mem::replace(&mut self.outcome, Arc::new(Outcome::new()));
            self.handle
                .shared
                .change(|state| state.trash.push(Box::new(outcome)));
        }
    }
}
