use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{Builder, JoinHandle};

use crate::model::DocumentId;
use crate::model::memory::{Account, Charge, Ledger, Priority};
use crate::task::Record;
use crate::{OpenDocument, Session};

// Freeing less than this takes no longer than starting a thread for it.
const BULK_BYTES: u64 = 4 * 1024 * 1024;

/// Bytes charged to a task. Dropping it returns them and updates the task's status.
pub struct Reservation {
    charge: Charge,
    record: Arc<Record>,
}

impl Reservation {
    pub(crate) fn new(charge: Charge, record: &Arc<Record>) -> Self {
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

/// Open a document on its own account. A failure returns everything it reserved.
pub(crate) fn admit<T, E>(
    ledger: &Ledger,
    open: impl FnOnce(&Account) -> Result<T, E>,
) -> Result<(Account, T), E> {
    let account = ledger.document();
    let task = ledger.task(Some(&account));
    let opened = task.scope(Priority::Ordinary).enter(|| open(&account))?;
    task.finish();
    Ok((account, opened))
}

#[derive(Default)]
pub(crate) struct Releases(Mutex<Vec<JoinHandle<()>>>);

impl Releases {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<JoinHandle<()>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Free a large document away from the calling thread. Its bytes stay charged until they are free.
    pub fn release(&self, closed: OpenDocument<'_>) {
        let bytes = closed.account.usage().map_or(0, |usage| usage.bytes);
        closed.account.close();
        if bytes < BULK_BYTES {
            return;
        }
        let bulk = (closed.document, closed.package, closed.word_chart);
        let mut threads = self.lock();
        threads.retain(|thread| !thread.is_finished());
        // A failed start drops the closure, which frees the document here instead.
        match Builder::new()
            .name("eoc-release".into())
            .spawn(move || drop(bulk))
        {
            Ok(thread) => threads.push(thread),
            Err(error) => eprintln!("stage=release bytes={bytes} error={error}"),
        }
    }
}

impl Session<'_> {
    /// Every document, task and shared block of this session is charged to the given ledger.
    pub fn with_ledger(ledger: Ledger) -> Self {
        Self {
            ledger,
            ..Self::default()
        }
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    /// Wait until the documents closed so far are freed.
    pub fn wait_released(&self) {
        let threads = std::mem::take(&mut *self.releases.lock());
        for thread in threads {
            if thread.join().is_err() {
                eprintln!("stage=release error=panicked");
            }
        }
    }

    pub(crate) fn admit<T, E>(
        &self,
        open: impl FnOnce() -> Result<T, E>,
    ) -> Result<(Account, T), E> {
        admit(&self.ledger, |_| open())
    }

    fn run<T>(&self, id: DocumentId, priority: Priority, work: impl FnOnce() -> T) -> T {
        let Some(opened) = self.documents.get(&id) else {
            return work();
        };
        // A document opened by an engine stays on that engine's ledger.
        let task = opened.account.ledger().task(Some(&opened.account));
        let value = task.scope(priority).enter(work);
        task.finish();
        value
    }

    pub(crate) fn work<T>(&self, id: DocumentId, work: impl FnOnce() -> T) -> T {
        self.run(id, Priority::Ordinary, work)
    }

    /// Saving may use the reserved bytes, so a full ledger cannot strand unsaved edits.
    pub(crate) fn commit<T>(&self, id: DocumentId, work: impl FnOnce() -> T) -> T {
        self.run(id, Priority::Essential, work)
    }
}
