use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::Record;

pub(crate) struct Memory {
    limit: u64,
    used: AtomicU64,
    peak: AtomicU64,
}

impl Memory {
    pub fn new(limit: u64) -> Self {
        Self {
            limit,
            used: AtomicU64::new(0),
            peak: AtomicU64::new(0),
        }
    }

    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Acquire)
    }

    pub fn peak(&self) -> u64 {
        self.peak.load(Ordering::Acquire)
    }
}

/// Bytes charged to a task and its engine. Dropping it returns them.
pub struct Reservation {
    memory: Arc<Memory>,
    record: Arc<Record>,
    bytes: u64,
}

impl Reservation {
    pub(super) fn new(memory: &Arc<Memory>, record: &Arc<Record>, bytes: u64) -> Option<Self> {
        let before = memory
            .used
            .try_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes).filter(|&next| next <= memory.limit)
            })
            .ok()?;
        memory.peak.fetch_max(before + bytes, Ordering::AcqRel);
        record.update(|live| {
            live.usage.held_bytes += bytes;
            live.usage.peak_bytes = live.usage.peak_bytes.max(live.usage.held_bytes);
        });
        Some(Self {
            memory: Arc::clone(memory),
            record: Arc::clone(record),
            bytes,
        })
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.memory.used.fetch_sub(self.bytes, Ordering::AcqRel);
        let bytes = self.bytes;
        self.record.update(|live| live.usage.held_bytes -= bytes);
    }
}
