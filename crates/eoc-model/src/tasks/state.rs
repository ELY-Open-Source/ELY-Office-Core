use std::collections::{HashMap, HashSet, VecDeque};
use std::io::ErrorKind;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use super::hold::{self, Hold};
use super::queue::{Entry, Rank, Waiting};
use super::record::{Record, TaskState};
use super::{Cancellation, Queue, Stats, TaskId, TaskSpec, Work};
use crate::memory::Ledger;

pub(super) type Job = Box<dyn FnOnce(&Arc<Shared>) + Send>;

const LANES: [Work; 2] = [Work::Compute, Work::Io];
/// Checkpoints a task may pass while another document waits at the same priority.
const SLICE: u32 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Completed,
    Failed,
    Cancelled,
    Panicked,
    Dependency(TaskId),
    Thread(ErrorKind),
}

#[derive(Default)]
pub(super) struct Lane {
    pub limit: usize,
    pub running: usize,
    pub peak: usize,
    idle: usize,
    queue: Waiting,
    assigned: VecDeque<(TaskId, Job)>,
}

pub(super) struct Item {
    pub spec: TaskSpec,
    sequence: u64,
    pub record: Arc<Record>,
    pub end: Option<End>,
    pub requested: bool,
    pub commits: u32,
    pub committed: bool,
    /// A cancellation arrived inside a commit section, whose outcome has to be reported.
    interrupted: bool,
    /// Started by the scheduler itself and left out of the task counts.
    internal: bool,
    pub handles: usize,
    pub consumers: usize,
    queued: Vec<(Work, u64)>,
    after: Vec<TaskId>,
    pub waits: Vec<TaskId>,
    dependents: Vec<TaskId>,
    job: Option<Job>,
}

impl Item {
    /// A compute task stays blocked while it waits for and uses an I/O slot.
    fn timed(&self, lane: Work) -> bool {
        lane == Work::Compute || self.spec.work == Work::Io
    }

    fn rank(&self, ticket: u64) -> Rank {
        Rank {
            queue: self.spec.queue,
            document: self.spec.document,
            deadline: self.spec.deadline,
            sequence: self.sequence,
            ticket,
        }
    }
}

pub(super) struct State {
    pub lanes: [Lane; 2],
    pub tasks: HashMap<TaskId, Item>,
    granted: HashSet<u64>,
    sequence: u64,
    pub closed: bool,
    /// Tasks that may wait for their start.
    pub capacity: Option<usize>,
    pub threads: usize,
    /// Threads outside a slot must look at the state again.
    pub woken: bool,
    /// Idle workers must look at the limits again.
    pub resized: bool,
    pub trash: Vec<Box<dyn Send>>,
}

impl State {
    fn next(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    pub fn finished(&self, id: TaskId) -> bool {
        self.tasks.get(&id).is_none_or(|item| item.end.is_some())
    }

    pub fn insert(&mut self, record: Arc<Record>, spec: TaskSpec, after: &[TaskId], job: Job) {
        let id = record.id;
        let now = Instant::now();
        let sequence = self.next();
        let mut open = Vec::new();
        let mut failed = None;
        for &dep in after {
            let Some(item) = self.tasks.get_mut(&dep) else {
                continue;
            };
            match item.end {
                None if !open.contains(&dep) => {
                    item.consumers += 1;
                    item.dependents.push(id);
                    open.push(dep);
                }
                None | Some(End::Completed) => {}
                Some(_) => failed = Some(dep),
            }
        }
        let ready = open.is_empty();
        self.tasks.insert(
            id,
            Item {
                spec,
                sequence,
                record,
                end: None,
                requested: false,
                commits: 0,
                committed: false,
                interrupted: false,
                internal: false,
                handles: 1,
                consumers: 1,
                queued: Vec::new(),
                after: open.clone(),
                waits: Vec::new(),
                dependents: Vec::new(),
                job: Some(job),
            },
        );
        if let Some(dep) = failed {
            self.finish(id, End::Dependency(dep), now);
        } else if ready {
            self.enqueue(id, now);
        } else {
            for dep in open {
                self.raise(dep, spec.queue, spec.deadline);
            }
        }
    }

    fn enqueue(&mut self, id: TaskId, now: Instant) {
        let Some(item) = self.tasks.get_mut(&id) else {
            return;
        };
        item.record.switch(TaskState::Queued, now);
        item.queued.push((item.spec.work, 0));
        let rank = item.rank(0);
        self.lanes[item.spec.work as usize]
            .queue
            .push(rank, Entry::Start(id));
    }

    /// Queue the calling thread for a slot in `lane`.
    pub fn request(&mut self, lane: Work, task: Option<TaskId>, spec: TaskSpec) -> u64 {
        let ticket = self.next();
        let rank = match task.and_then(|id| self.tasks.get_mut(&id)) {
            Some(item) => {
                if item.timed(lane) {
                    item.record.switch(TaskState::Queued, Instant::now());
                }
                item.queued.push((lane, ticket));
                item.rank(ticket)
            }
            None => Rank {
                queue: spec.queue,
                document: spec.document,
                deadline: spec.deadline,
                sequence: ticket,
                ticket,
            },
        };
        self.lanes[lane as usize]
            .queue
            .push(rank, Entry::Resume { ticket, task });
        ticket
    }

    pub fn release(&mut self, lane: Work) {
        self.lanes[lane as usize].running -= 1;
        self.woken = true;
    }

    /// Work another task waits for inherits that task's urgency, through every level.
    pub fn raise(&mut self, id: TaskId, class: Queue, deadline: Option<Instant>) {
        let mut todo = vec![id];
        while let Some(id) = todo.pop() {
            let Some(item) = self.tasks.get_mut(&id).filter(|item| item.end.is_none()) else {
                continue;
            };
            let sooner = deadline.is_some_and(|d| item.spec.deadline.is_none_or(|old| d < old));
            if class >= item.spec.queue && !sooner {
                continue;
            }
            let old: Vec<_> = item
                .queued
                .iter()
                .map(|&(lane, ticket)| (lane, item.rank(ticket)))
                .collect();
            item.spec.queue = item.spec.queue.min(class);
            let class = item.spec.queue;
            item.record.update(|live| live.status.queue = class);
            if sooner {
                item.spec.deadline = deadline;
            }
            for (lane, rank) in old {
                let queue = &mut self.lanes[lane as usize].queue;
                if let Some(entry) = queue.remove(rank) {
                    queue.push(item.rank(rank.ticket), entry);
                }
            }
            todo.extend(item.after.iter().chain(&item.waits));
        }
    }

    /// Whether finishing `from` depends on `target`.
    pub fn reaches(&self, from: TaskId, target: TaskId) -> bool {
        let mut seen = HashSet::new();
        let mut todo = vec![from];
        while let Some(id) = todo.pop() {
            if id == target {
                return true;
            }
            if seen.insert(id)
                && let Some(item) = self.tasks.get(&id)
            {
                todo.extend(item.after.iter().chain(&item.waits));
            }
        }
        false
    }

    // Returns whether the task never started and must be finished by the caller.
    fn flag(&mut self, id: TaskId, now: Instant) -> (Cancellation, bool) {
        let Some(item) = self.tasks.get_mut(&id).filter(|item| item.end.is_none()) else {
            return (Cancellation::Finished, false);
        };
        item.requested = true;
        item.record.request_cancel(now);
        if item.commits > 0 {
            item.interrupted = true;
            return (Cancellation::Committing, false);
        }
        item.record.cancel.store(true, Ordering::Release);
        self.woken = true;
        (Cancellation::Requested, item.job.is_some())
    }

    pub fn cancel(&mut self, id: TaskId) -> Cancellation {
        let now = Instant::now();
        let (outcome, unstarted) = self.flag(id, now);
        if unstarted {
            self.finish(id, End::Cancelled, now);
        }
        outcome
    }

    /// One consumer leaves, either by asking for the end or by dropping its handle.
    pub fn withdraw(&mut self, id: TaskId, explicit: bool) -> Cancellation {
        let Some(item) = self.tasks.get_mut(&id).filter(|item| item.end.is_none()) else {
            return Cancellation::Finished;
        };
        item.consumers -= 1;
        if item.consumers > 0 || item.spec.detached && !explicit {
            return Cancellation::StillNeeded;
        }
        self.cancel(id)
    }

    pub fn finish(&mut self, id: TaskId, end: End, now: Instant) {
        let mut todo = vec![(id, end)];
        while let Some((id, end)) = todo.pop() {
            let Some(item) = self.tasks.get_mut(&id).filter(|item| item.end.is_none()) else {
                continue;
            };
            item.end = Some(end);
            let state = match end {
                End::Completed => TaskState::Completed,
                End::Cancelled => TaskState::Cancelled,
                _ => TaskState::Failed,
            };
            item.record.switch(state, now);
            self.woken = true;
            for (lane, ticket) in std::mem::take(&mut item.queued) {
                self.lanes[lane as usize].queue.remove(item.rank(ticket));
            }
            if let Some(job) = item.job.take() {
                self.trash.push(Box::new(job));
            }
            let after = std::mem::take(&mut item.after);
            let dependents = std::mem::take(&mut item.dependents);
            if item.handles == 0 {
                self.tasks.remove(&id);
            }
            for dep in after {
                let Some(item) = self.tasks.get_mut(&dep).filter(|item| item.end.is_none()) else {
                    continue;
                };
                item.dependents.retain(|&user| user != id);
                item.consumers -= 1;
                if item.consumers == 0 && !item.spec.detached && self.flag(dep, now).1 {
                    todo.push((dep, End::Cancelled));
                }
            }
            for user in dependents {
                if end != End::Completed {
                    todo.push((user, End::Dependency(id)));
                } else if let Some(item) = self.tasks.get_mut(&user) {
                    item.after.retain(|&dep| dep != id);
                    if item.after.is_empty() {
                        self.enqueue(user, now);
                    }
                }
            }
        }
    }

    /// `caller` is the task that closes its own scheduler. It ends by itself.
    pub fn close(&mut self, caller: Option<TaskId>) {
        self.closed = true;
        self.resized = true;
        for lane in &mut self.lanes {
            lane.limit = lane.limit.max(1);
        }
        let ids: Vec<_> = self.tasks.keys().copied().collect();
        for id in ids.into_iter().filter(|&id| Some(id) != caller) {
            self.cancel(id);
        }
    }

    pub fn cancel_document(&mut self, document: crate::DocumentId) {
        let mut ids: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, item)| item.spec.document == Some(document) && !item.spec.detached)
            .map(|(&id, _)| id)
            .collect();
        ids.sort_unstable();
        for id in ids {
            self.cancel(id);
        }
        for lane in &mut self.lanes {
            lane.queue.forget(document);
        }
    }

    pub fn must_yield(&self, hold: &Hold) -> bool {
        let lane = &self.lanes[hold.lane as usize];
        let item = hold.task.and_then(|id| self.tasks.get(&id));
        if item.is_some_and(|item| item.commits > 0) {
            return false;
        }
        let spec = item.map_or(hold.spec, |item| item.spec);
        lane.running > lane.limit
            || lane.queue.urgent().is_some_and(|p| {
                // A borrowed seat goes back to any equally urgent work.
                p < spec.queue || hold.helper && p == spec.queue
            })
            || hold.steps >= SLICE && lane.queue.rival(spec.queue, spec.document)
    }

    /// Take up to `count` free slots for helpers of a task that is already running.
    fn borrow_seats(&mut self, count: usize) -> usize {
        let lane = &mut self.lanes[Work::Compute as usize];
        if !lane.queue.is_empty() {
            return 0;
        }
        let count = count.min(lane.limit.saturating_sub(lane.running));
        lane.running += count;
        lane.peak = lane.peak.max(lane.running);
        count
    }

    fn pump(&mut self, now: Instant) -> (Vec<(Work, TaskId, Job)>, [usize; 2]) {
        let mut launch = Vec::new();
        let mut calls = [0; 2];
        for work in LANES {
            loop {
                let lane = &mut self.lanes[work as usize];
                if lane.running >= lane.limit {
                    break;
                }
                let Some(entry) = lane.queue.pop(now) else {
                    break;
                };
                lane.running += 1;
                lane.peak = lane.peak.max(lane.running);
                match entry {
                    Entry::Resume { ticket, task } => {
                        self.granted.insert(ticket);
                        self.woken = true;
                        if let Some(item) = task.and_then(|id| self.tasks.get_mut(&id)) {
                            item.queued.retain(|&(_, t)| t != ticket);
                            if item.timed(work) {
                                item.record.switch(TaskState::Running, now);
                            }
                        }
                    }
                    Entry::Start(id) => {
                        let item = self.tasks.get_mut(&id).expect("queued task");
                        item.queued.clear();
                        item.record.switch(TaskState::Running, now);
                        let job = item.job.take().expect("unstarted task");
                        if lane.assigned.len() < lane.idle {
                            lane.assigned.push_back((id, job));
                            calls[work as usize] += 1;
                        } else {
                            launch.push((work, id, job));
                        }
                    }
                }
            }
        }
        (launch, calls)
    }

    fn count(&self, started: bool) -> usize {
        self.tasks
            .values()
            .filter(|item| item.end.is_none() && !item.internal && item.job.is_none() == started)
            .count()
    }

    pub fn is_full(&self) -> bool {
        self.capacity
            .is_some_and(|capacity| self.count(false) >= capacity)
    }

    pub fn stats(&self) -> Stats {
        let [compute, io] = &self.lanes;
        Stats {
            waiting_tasks: self.count(false),
            started_tasks: self.count(true),
            limit: compute.limit,
            running: compute.running,
            peak: compute.peak,
            queued: compute.queue.len(),
            io_limit: io.limit,
            io_running: io.running,
            io_peak: io.peak,
            io_queued: io.queue.len(),
            threads: self.threads,
        }
    }
}

#[derive(Default)]
struct Signal {
    pressed: AtomicBool,
    spare: AtomicBool,
}

pub(super) struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    work: [Condvar; 2],
    signals: [Signal; 2],
    handles: Mutex<Vec<JoinHandle<()>>>,
    pub ledger: Ledger,
}

impl Shared {
    pub fn new(compute: usize, io: usize, ledger: Ledger) -> Arc<Self> {
        let lane = |limit| Lane {
            limit,
            ..Lane::default()
        };
        let shared = Self {
            state: Mutex::new(State {
                lanes: [lane(compute), lane(io)],
                tasks: HashMap::new(),
                granted: HashSet::new(),
                sequence: 0,
                closed: false,
                capacity: None,
                threads: 0,
                woken: false,
                resized: false,
                trash: Vec::new(),
            }),
            wake: Condvar::new(),
            work: Default::default(),
            signals: Default::default(),
            handles: Mutex::default(),
            ledger,
        };
        shared.signal(&shared.lock());
        Arc::new(shared)
    }

    // No caller code runs under this lock, so a poisoned guard still holds a consistent state.
    pub fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn sleep<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.wake
            .wait(state)
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn handles(&self) -> MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.handles.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wait until the threads that left their loop have ended, so their code may be unloaded.
    pub fn join(&self) {
        let handles = std::mem::take(&mut *self.handles());
        for handle in handles {
            if handle.join().is_err() {
                eprintln!("stage=task_thread error=panic");
            }
        }
    }

    fn signal(&self, state: &State) {
        for (lane, signal) in state.lanes.iter().zip(&self.signals) {
            let pressed = lane.running > lane.limit || !lane.queue.is_empty();
            signal.pressed.store(pressed, Ordering::Release);
            signal
                .spare
                .store(lane.running < lane.limit, Ordering::Release);
        }
    }

    pub fn pressed(&self, lane: Work) -> bool {
        self.signals[lane as usize].pressed.load(Ordering::Acquire)
    }

    pub fn spare(&self, lane: Work) -> bool {
        self.signals[lane as usize].spare.load(Ordering::Acquire)
    }

    pub fn borrow_seats(&self, count: usize) -> usize {
        let mut state = self.lock();
        let count = state.borrow_seats(count);
        self.signal(&state);
        count
    }

    pub fn change<R>(self: &Arc<Self>, update: impl FnOnce(&mut State) -> R) -> R {
        let mut state = self.lock();
        let result = update(&mut state);
        self.settle(state);
        result
    }

    /// Hand out free slots, then wake or start threads outside the lock.
    pub fn settle<'a>(self: &'a Arc<Self>, mut state: MutexGuard<'a, State>) {
        loop {
            let mut trash = std::mem::take(&mut state.trash);
            if hold::interface_thread() && !trash.is_empty() {
                let trash = std::mem::take(&mut trash);
                state.dispose(trash, &self.ledger);
            }
            let (launch, calls) = state.pump(Instant::now());
            state.threads += launch.len();
            self.signal(&state);
            let woken = std::mem::take(&mut state.woken);
            let resized = std::mem::take(&mut state.resized);
            drop(state);
            drop(trash);
            if woken {
                self.wake.notify_all();
            }
            for (work, count) in self.work.iter().zip(calls) {
                if resized {
                    work.notify_all();
                } else {
                    (0..count).for_each(|_| work.notify_one());
                }
            }
            let mut failed = Vec::new();
            for (work, id, job) in launch {
                let shared = self.clone();
                let started = thread::Builder::new()
                    .name(format!("eoc-{work:?}").to_lowercase())
                    .spawn(move || shared.serve(work, id, job));
                match started {
                    Ok(handle) => {
                        let mut handles = self.handles();
                        handles.retain(|handle| !handle.is_finished());
                        handles.push(handle);
                    }
                    Err(error) => {
                        eprintln!("stage=task_thread task={id:?} error={error}");
                        failed.push((work, id, error.kind()));
                    }
                }
            }
            if failed.is_empty() {
                return;
            }
            state = self.lock();
            let now = Instant::now();
            for (work, id, kind) in failed {
                state.threads -= 1;
                state.release(work);
                state.finish(id, End::Thread(kind), now);
            }
        }
    }

    pub fn acquire(self: &Arc<Self>, lane: Work, task: Option<TaskId>, spec: TaskSpec) {
        let mut state = self.lock();
        let ticket = state.request(lane, task, spec);
        self.await_grant(state, ticket);
    }

    pub fn await_grant<'a>(self: &'a Arc<Self>, state: MutexGuard<'a, State>, ticket: u64) {
        self.settle(state);
        let mut state = self.lock();
        while !state.granted.remove(&ticket) {
            state = self.sleep(state);
        }
    }

    fn serve(self: Arc<Self>, lane: Work, mut id: TaskId, mut job: Job) {
        loop {
            hold::run(&self, lane, id, job);
            let mut state = self.lock();
            state.lanes[lane as usize].idle += 1;
            (id, job) = loop {
                let closed = state.closed;
                let own = &mut state.lanes[lane as usize];
                if let Some(next) = own.assigned.pop_front() {
                    own.idle -= 1;
                    break next;
                }
                if closed || own.idle > own.limit.max(1) {
                    own.idle -= 1;
                    state.threads -= 1;
                    drop(state);
                    self.wake.notify_all();
                    return;
                }
                state = self.work[lane as usize]
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            };
        }
    }
}

impl State {
    /// Release values on a compute slot instead of the calling thread.
    pub fn dispose(&mut self, trash: Vec<Box<dyn Send>>, ledger: &Ledger) {
        let spec = TaskSpec::new(Queue::Background).detached();
        let record = Record::new(spec.queue, ledger);
        let id = record.id;
        let job: Job = Box::new(move |shared| {
            let end = match catch_unwind(AssertUnwindSafe(|| drop(trash))) {
                Ok(()) => End::Completed,
                Err(_) => End::Panicked,
            };
            shared.conclude(id, end, || {});
        });
        self.insert(record, spec, &[], job);
        let item = self.tasks.get_mut(&id).expect("new task");
        item.handles = 0;
        item.internal = true;
    }
}

impl Shared {
    /// End a running task. `store` runs only when the result is published.
    pub fn conclude(self: &Arc<Self>, id: TaskId, end: End, store: impl FnOnce()) {
        let mut state = self.lock();
        let item = state.tasks.get(&id).expect("running task");
        let lane = item.spec.work;
        let record = (!item.internal).then(|| item.record.clone());
        let withdrawn = item.requested
            && match end {
                End::Completed => !item.committed && !item.interrupted,
                End::Failed => !item.interrupted,
                End::Panicked => false,
                _ => true,
            };
        let end = if withdrawn { End::Cancelled } else { end };
        if matches!(end, End::Completed | End::Failed) {
            store();
        } else {
            // Free a large unpublished result before giving the slot back.
            drop(state);
            drop(store);
            state = self.lock();
        }
        state.release(lane);
        state.finish(id, end, Instant::now());
        self.settle(state);
        if let Some(record) = record {
            record.log();
        }
    }
}
