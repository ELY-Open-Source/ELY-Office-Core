use std::sync::Arc;

use super::record::Record;
use crate::memory::Charge;

/// Bytes charged to a task. Dropping it returns them and updates the task's status.
pub struct Reservation {
    charge: Charge,
    record: Arc<Record>,
}

impl Reservation {
    pub(super) fn new(charge: Charge, record: &Arc<Record>) -> Self {
        record.touch();
        Self {
            charge,
            record: Arc::clone(record),
        }
    }

    pub fn bytes(&self) -> u64 {
        self.charge.bytes()
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        drop(std::mem::take(&mut self.charge));
        self.record.touch();
    }
}
