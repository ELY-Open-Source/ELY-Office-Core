use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::TaskProgress;

/// Stops a long call and shows how far it is, from any thread.
#[derive(Debug, Default)]
pub struct Watch {
    cancel: AtomicBool,
    done: AtomicU64,
    /// Zero while the amount of work is unknown.
    total: AtomicU64,
}

impl Watch {
    /// The call may still finish, if it was past its last check.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    pub fn advance(&self, done: u64, total: Option<u64>) {
        self.total.store(total.unwrap_or(0), Ordering::Relaxed);
        self.done.store(done, Ordering::Relaxed);
    }

    pub fn progress(&self) -> TaskProgress {
        let total = self.total.load(Ordering::Relaxed);
        TaskProgress {
            done: self.done.load(Ordering::Relaxed),
            total: (total != 0).then_some(total),
        }
    }
}
