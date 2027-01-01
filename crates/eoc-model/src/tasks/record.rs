use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::{Queue, TaskId};
use crate::memory::{self, Ledger};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    /// Waiting for dependencies, other tasks or I/O.
    Blocked,
    /// Ready and waiting for a slot.
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_final(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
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
    /// Current class, including the urgency waiting tasks passed on.
    pub queue: Queue,
    pub state: TaskState,
    pub cancel_requested: bool,
    pub progress: TaskProgress,
    /// Ready but without a slot, including waits after a yield.
    pub waited: Duration,
    pub ran: Duration,
    /// Waiting for dependencies, other tasks or I/O.
    pub blocked: Duration,
    pub usage: TaskUsage,
}

/// Moments of one task. `blocked` and `resumed` keep the latest occurrence.
#[derive(Clone, Copy, Debug)]
pub struct Timeline {
    pub queued: Instant,
    pub started: Option<Instant>,
    pub blocked: Option<Instant>,
    pub resumed: Option<Instant>,
    pub cancelled: Option<Instant>,
    pub finished: Option<Instant>,
    /// End of a commit section, or the first delivery of the result.
    pub published: Option<Instant>,
}

pub(super) struct Live {
    pub status: TaskStatus,
    pub timeline: Timeline,
    since: Instant,
    changes: u64,
}

impl Live {
    fn account(&mut self, now: Instant) {
        let total = match self.status.state {
            TaskState::Blocked => &mut self.status.blocked,
            TaskState::Queued => &mut self.status.waited,
            TaskState::Running => &mut self.status.ran,
            _ => return,
        };
        *total += now.saturating_duration_since(self.since);
        self.since = now;
    }

    fn news(&self, seen: Option<u64>) -> bool {
        seen != Some(self.changes) || self.status.state.is_final()
    }
}

/// What handles, subscriptions and reservations see of a task. It outlives the task.
/// Its lock is taken after the scheduler's lock, never before it.
pub(super) struct Record {
    pub id: TaskId,
    pub cancel: Arc<AtomicBool>,
    pub account: memory::Task,
    live: Mutex<Live>,
    changed: Condvar,
}

impl Record {
    pub fn new(queue: Queue, ledger: &Ledger) -> Arc<Self> {
        let id = TaskId::next();
        let now = Instant::now();
        Arc::new(Self {
            id,
            cancel: Arc::default(),
            account: ledger.task(None),
            live: Mutex::new(Live {
                status: TaskStatus {
                    id,
                    queue,
                    state: TaskState::Blocked,
                    cancel_requested: false,
                    progress: TaskProgress::default(),
                    waited: Duration::ZERO,
                    ran: Duration::ZERO,
                    blocked: Duration::ZERO,
                    usage: TaskUsage::default(),
                },
                timeline: Timeline {
                    queued: now,
                    started: None,
                    blocked: None,
                    resumed: None,
                    cancelled: None,
                    finished: None,
                    published: None,
                },
                since: now,
                changes: 0,
            }),
            changed: Condvar::new(),
        })
    }

    // Every critical section only assigns plain fields, so a poisoned guard is still consistent.
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn update(&self, change: impl FnOnce(&mut Live)) {
        let mut live = self.live();
        change(&mut live);
        live.changes += 1;
        drop(live);
        self.changed.notify_all();
    }

    /// Report that the task's memory use changed.
    pub fn touch(&self) {
        self.update(|_| {});
    }

    fn describe(&self, live: &mut Live) -> TaskStatus {
        live.account(Instant::now());
        let usage = self.account.usage();
        TaskStatus {
            usage: usage.map_or_else(TaskUsage::default, |usage| TaskUsage {
                held_bytes: usage.bytes,
                peak_bytes: usage.peak,
            }),
            ..live.status
        }
    }

    pub fn status(&self) -> TaskStatus {
        self.describe(&mut self.live())
    }

    pub fn timeline(&self) -> Timeline {
        self.live().timeline
    }

    pub fn switch(&self, state: TaskState, now: Instant) {
        if state == TaskState::Cancelled {
            self.account.cancel();
        }
        self.update(|live| {
            live.account(now);
            live.status.state = state;
            let line = &mut live.timeline;
            match state {
                TaskState::Running if line.started.is_none() => line.started = Some(now),
                TaskState::Running => line.resumed = Some(now),
                TaskState::Blocked => line.blocked = Some(now),
                TaskState::Queued => {}
                _ => line.finished = Some(now),
            }
        });
    }

    pub fn request_cancel(&self, now: Instant) {
        self.update(|live| {
            live.status.cancel_requested = true;
            live.timeline.cancelled.get_or_insert(now);
        });
    }

    pub fn deliver(&self) {
        self.live()
            .timeline
            .published
            .get_or_insert_with(Instant::now);
    }

    pub fn has_news(&self, seen: Option<u64>) -> bool {
        self.live().news(seen)
    }

    pub fn wait_news(&self, seen: Option<u64>, timeout: Duration) {
        drop(
            self.changed
                .wait_timeout_while(self.live(), timeout, |live| !live.news(seen))
                .unwrap_or_else(PoisonError::into_inner),
        );
    }

    /// The status, unless this change was already seen.
    pub fn unseen(&self, seen: &mut Option<u64>) -> Option<TaskStatus> {
        let mut live = self.live();
        if *seen == Some(live.changes) {
            return None;
        }
        *seen = Some(live.changes);
        Some(self.describe(&mut live))
    }

    pub fn log(&self) {
        let status = self.status();
        eprintln!(
            "stage=task id={} queue={:?} state={:?} waited_us={} ran_us={} blocked_us={} peak_bytes={}",
            self.id.0,
            status.queue,
            status.state,
            status.waited.as_micros(),
            status.ran.as_micros(),
            status.blocked.as_micros(),
            status.usage.peak_bytes
        );
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}
