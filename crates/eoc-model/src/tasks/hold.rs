use std::cell::{Cell, RefCell};
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LockResult, Mutex, MutexGuard, RwLock, RwLockReadGuard, TryLockError};
use std::time::Instant;

use super::record::TaskState;
use super::state::{Job, Shared, State};
use super::{Error, Queue, Scheduler, TaskId, TaskSpec, Work, available_compute};
use crate::ModelError;

/// One slot held by the current thread.
#[derive(Clone)]
pub(super) struct Hold {
    pub shared: Arc<Shared>,
    pub lane: Work,
    pub task: Option<TaskId>,
    pub cancel: Option<Arc<AtomicBool>>,
    pub spec: TaskSpec,
    pub steps: u32,
    pub helper: bool,
    /// Inside a block of a spread, whose other threads may be joined while holding slots.
    pub block: bool,
}

impl Hold {
    fn cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }
}

thread_local! {
    // An I/O slot is always below a compute slot, so the two never wait for each other in a ring.
    static HOLDS: RefCell<Vec<Hold>> = const { RefCell::new(Vec::new()) };
    static INTERFACE: Cell<bool> = const { Cell::new(false) };
}

/// Mark the calling thread as the host's interface thread for the rest of its life.
/// Every blocking or heavy entry point then refuses to run on it.
pub fn mark_interface_thread() {
    INTERFACE.set(true);
}

pub(super) fn interface_thread() -> bool {
    INTERFACE.get()
}

/// Guard for operations that read files, parse, lay out, calculate or wait.
pub fn require_background() -> Result<(), ModelError> {
    if interface_thread() {
        Err(ModelError::Task(Error::InterfaceThread))
    } else {
        Ok(())
    }
}

pub(super) fn top() -> Option<Hold> {
    HOLDS.with_borrow(|holds| holds.last().cloned())
}

pub(super) fn set_block(value: bool) -> bool {
    HOLDS.with_borrow_mut(|holds| {
        holds
            .last_mut()
            .is_some_and(|hold| std::mem::replace(&mut hold.block, value))
    })
}

fn push(hold: Hold) {
    HOLDS.with_borrow_mut(|holds| holds.push(hold));
}

fn pop() -> Option<Hold> {
    HOLDS.with_borrow_mut(Vec::pop)
}

/// Keeps a slot on this thread's stack until dropped.
pub(super) struct Pushed;

impl Pushed {
    pub fn new(hold: Hold) -> Self {
        push(hold);
        Self
    }
}

impl Drop for Pushed {
    fn drop(&mut self) {
        pop();
    }
}

pub(super) fn run(shared: &Arc<Shared>, lane: Work, id: TaskId, job: Job) {
    let (spec, cancel) = {
        let state = shared.lock();
        let item = &state.tasks[&id];
        (item.spec, item.record.cancel.clone())
    };
    let _hold = Pushed::new(Hold {
        shared: shared.clone(),
        lane,
        task: Some(id),
        cancel: Some(cancel),
        spec,
        steps: 0,
        helper: false,
        block: false,
    });
    job(shared);
}

fn check_cancelled() -> Result<(), ModelError> {
    HOLDS.with_borrow(|holds| match holds.last() {
        Some(hold) if hold.cancelled() => Err(ModelError::Cancelled),
        _ => Ok(()),
    })
}

/// Block boundary of a long task: stop when cancelled, and give the slot to more urgent work,
/// to another document whose turn it is, or back to a lowered limit.
/// Outside a slot it only refuses the interface thread.
/// Never call it while holding a lock another task may need.
pub fn checkpoint() -> Result<(), ModelError> {
    require_background()?;
    let hold = HOLDS.with_borrow_mut(|holds| {
        let Some(hold) = holds.last_mut() else {
            return Ok(None);
        };
        if hold.cancelled() {
            return Err(ModelError::Cancelled);
        }
        hold.steps = hold.steps.saturating_add(1);
        Ok((!hold.helper && hold.shared.pressed(hold.lane)).then(|| hold.clone()))
    })?;
    let Some(hold) = hold else {
        return Ok(());
    };
    let mut state = hold.shared.lock();
    if !state.must_yield(&hold) {
        return Ok(());
    }
    state.release(hold.lane);
    let ticket = state.request(hold.lane, hold.task, hold.spec);
    hold.shared.await_grant(state, ticket);
    HOLDS.with_borrow_mut(|holds| {
        if let Some(hold) = holds.last_mut() {
            hold.steps = 0;
        }
    });
    check_cancelled()
}

struct Committing {
    shared: Arc<Shared>,
    task: TaskId,
    done: bool,
}

impl Drop for Committing {
    fn drop(&mut self) {
        self.shared.change(|state| {
            let item = state.tasks.get_mut(&self.task).expect("running task");
            item.commits -= 1;
            if self.done {
                item.committed = true;
                item.record
                    .update(|live| live.timeline.published = Some(Instant::now()));
            }
            if item.commits == 0 && item.requested {
                item.record.cancel.store(true, Ordering::Release);
                state.woken = true;
            }
        });
    }
}

/// Run a commit section. A task cancelled before it starts never enters it,
/// and a cancellation that arrives inside takes effect only after it ends.
pub fn commit<R, E: From<ModelError>>(publish: impl FnOnce() -> Result<R, E>) -> Result<R, E> {
    let Some((shared, task)) = top().and_then(|hold| Some((hold.shared, hold.task?))) else {
        return publish();
    };
    shared.change(|state| {
        let item = state.tasks.get_mut(&task).expect("running task");
        if item.requested && item.commits == 0 {
            return Err(ModelError::Cancelled);
        }
        item.commits += 1;
        Ok(())
    })?;
    let mut section = Committing {
        shared,
        task,
        done: false,
    };
    let result = publish();
    section.done = result.is_ok();
    result
}

struct Entered {
    hold: Option<Pushed>,
    shared: Arc<Shared>,
    lane: Work,
}

impl Drop for Entered {
    fn drop(&mut self) {
        self.hold.take();
        self.shared.change(|state| state.release(self.lane));
    }
}

fn hold_slot<R>(hold: Hold, task: Option<TaskId>, work: impl FnOnce() -> R) -> R {
    let (shared, lane) = (hold.shared.clone(), hold.lane);
    shared.acquire(lane, task, hold.spec);
    let _entered = Entered {
        hold: Some(Pushed::new(hold)),
        shared,
        lane,
    };
    work()
}

pub(super) fn enter<R>(
    shared: &Arc<Shared>,
    spec: TaskSpec,
    work: impl FnOnce() -> R,
) -> Result<R, Error> {
    if interface_thread() {
        return Err(Error::InterfaceThread);
    }
    let hold = match top() {
        Some(hold) if hold.lane == Work::Compute => return Ok(work()),
        Some(hold) => Hold {
            lane: Work::Compute,
            steps: 0,
            ..hold
        },
        None => Hold {
            shared: shared.clone(),
            lane: Work::Compute,
            task: None,
            cancel: None,
            spec,
            steps: 0,
            helper: false,
            block: false,
        },
    };
    let task = hold.task;
    Ok(hold_slot(hold, task, work))
}

/// Compute threads that may run at once around the calling thread. One outside a slot.
pub fn slot_limit() -> NonZeroUsize {
    let limit = top().map_or(1, |hold| {
        hold.shared.lock().lanes[Work::Compute as usize].limit
    });
    NonZeroUsize::new(limit).unwrap_or(NonZeroUsize::MIN)
}

/// Run `work` on a compute slot. Inside a task or an entered scheduler this reuses its limit.
/// Otherwise the call is its own instance, limited to `limit` or the available processors.
pub fn compute<R>(limit: Option<NonZeroUsize>, work: impl FnOnce() -> R) -> Result<R, Error> {
    if interface_thread() {
        return Err(Error::InterfaceThread);
    }
    let spec = TaskSpec::new(Queue::Standard);
    if let Some(hold) = top() {
        return enter(&hold.shared, spec, work);
    }
    let limit = match limit {
        Some(limit) => limit,
        None => available_compute()?,
    };
    Scheduler::new(limit).enter(spec, work)
}

struct LibraryThreads {
    shared: Arc<Shared>,
    extra: usize,
}

impl Drop for LibraryThreads {
    fn drop(&mut self) {
        self.shared.change(|state| {
            state.lanes[Work::Compute as usize].running -= self.extra;
            state.woken = true;
        });
    }
}

/// Run a library call that starts `threads` compute threads of its own.
/// They count against the limit at once, so other tasks give up slots until the call ends.
pub fn charge<R>(threads: NonZeroUsize, work: impl FnOnce() -> R) -> R {
    let extra = threads.get() - 1;
    let hold = top().filter(|hold| extra > 0 && hold.lane == Work::Compute);
    let _threads = hold.map(|hold| {
        hold.shared.change(|state| {
            let lane = &mut state.lanes[Work::Compute as usize];
            lane.running += extra;
            lane.peak = lane.peak.max(lane.running);
        });
        LibraryThreads {
            shared: hold.shared,
            extra,
        }
    });
    work()
}

fn set_blocked(state: &mut State, task: Option<TaskId>) {
    if let Some(item) = task.and_then(|id| state.tasks.get_mut(&id)) {
        item.record.switch(TaskState::Blocked, Instant::now());
    }
}

/// Run a blocking call on an I/O slot while other work uses the compute slot.
/// Outside the scheduler it runs directly.
pub fn blocking<R>(work: impl FnOnce() -> R) -> Result<R, Error> {
    if interface_thread() {
        return Err(Error::InterfaceThread);
    }
    if top().is_some_and(|hold| hold.block) {
        return Err(Error::HoldsSlot);
    }
    let compute = HOLDS.with_borrow_mut(|holds| holds.pop_if(|hold| hold.lane == Work::Compute));
    let Some(compute) = compute else {
        return Ok(work());
    };
    let has_io = top().is_some();
    let shared = compute.shared.clone();
    let spec = shared.change(|state| {
        set_blocked(state, compute.task);
        state.release(Work::Compute);
        compute
            .task
            .and_then(|id| state.tasks.get(&id))
            .map_or(compute.spec, |item| item.spec)
    });
    let result = catch_unwind(AssertUnwindSafe(|| {
        if has_io {
            return work();
        }
        let hold = Hold {
            lane: Work::Io,
            spec,
            ..compute.clone()
        };
        hold_slot(hold, compute.task, work)
    }));
    shared.acquire(Work::Compute, compute.task, compute.spec);
    push(compute);
    match result {
        Ok(value) => Ok(value),
        Err(panic) => resume_unwind(panic),
    }
}

/// Let `work` wait while the slots of this thread serve other tasks.
pub(super) fn park<R>(work: impl FnOnce() -> R) -> Result<R, Error> {
    if interface_thread() {
        return Err(Error::InterfaceThread);
    }
    let holds = HOLDS.take();
    if holds.iter().any(|hold| hold.block) {
        HOLDS.set(holds);
        return Err(Error::HoldsSlot);
    }
    let Some(first) = holds.first() else {
        return Ok(work());
    };
    let (shared, task) = (first.shared.clone(), first.task);
    shared.change(|state| {
        set_blocked(state, task);
        for hold in &holds {
            state.release(hold.lane);
        }
    });
    let result = catch_unwind(AssertUnwindSafe(work));
    for hold in &holds {
        shared.acquire(hold.lane, task, hold.spec);
    }
    HOLDS.set(holds);
    match result {
        Ok(value) => Ok(value),
        Err(panic) => resume_unwind(panic),
    }
}

/// Lock something that other tasks hold across checkpoints. The slot serves them meanwhile.
/// A plain `lock` there can block the holder's way back to its slot forever.
pub fn lock<T: ?Sized>(mutex: &Mutex<T>) -> Result<LockResult<MutexGuard<'_, T>>, Error> {
    match mutex.try_lock() {
        Ok(guard) => Ok(Ok(guard)),
        Err(TryLockError::Poisoned(error)) => Ok(Err(error)),
        Err(TryLockError::WouldBlock) => park(|| mutex.lock()),
    }
}

/// As [`lock`], for shared access.
pub fn read<T: ?Sized>(lock: &RwLock<T>) -> Result<LockResult<RwLockReadGuard<'_, T>>, Error> {
    match lock.try_read() {
        Ok(guard) => Ok(Ok(guard)),
        Err(TryLockError::Poisoned(error)) => Ok(Err(error)),
        Err(TryLockError::WouldBlock) => park(|| lock.read()),
    }
}

/// Wait without holding a slot. The waited task inherits the caller's urgency.
pub(super) fn wait(shared: &Arc<Shared>, id: TaskId) -> Result<(), Error> {
    let mut state = shared.lock();
    if state.finished(id) {
        return Ok(());
    }
    if interface_thread() {
        return Err(Error::InterfaceThread);
    }
    let blocked = HOLDS.with_borrow(|holds| holds.iter().any(|hold| hold.block));
    if blocked {
        return Err(Error::HoldsSlot);
    }
    let first = HOLDS.with_borrow(|holds| holds.first().cloned());
    if let Some(hold) = &first {
        if !Arc::ptr_eq(&hold.shared, shared) {
            return Err(Error::Foreign);
        }
        if let Some(me) = hold.task
            && state.reaches(id, me)
        {
            return Err(Error::Deadlock(id));
        }
        let spec = hold.task.map_or(hold.spec, |me| state.tasks[&me].spec);
        state.raise(id, spec.queue, spec.deadline);
    }
    let task = first.as_ref().and_then(|hold| hold.task);
    if let Some(item) = task.and_then(|me| state.tasks.get_mut(&me)) {
        item.waits.push(id);
    }
    drop(state);
    let ended = park(|| {
        let mut state = shared.lock();
        loop {
            if state.finished(id) {
                return true;
            }
            if first.as_ref().is_some_and(Hold::cancelled) {
                return false;
            }
            state = shared.sleep(state);
        }
    });
    let mut state = shared.lock();
    if let Some(item) = task.and_then(|me| state.tasks.get_mut(&me))
        && let Some(at) = item.waits.iter().position(|&wait| wait == id)
    {
        item.waits.swap_remove(at);
    }
    drop(state);
    if ended? {
        Ok(())
    } else {
        Err(Error::Cancelled)
    }
}
