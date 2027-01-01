use std::num::NonZeroUsize;
use std::sync::{Mutex, OnceLock, PoisonError};

use crate::model::memory::{Account, Ledger, Priority};
use crate::model::tasks::{Queue, Scheduler, Task, TaskSpec};
use crate::model::{DocumentId, ModelError};
use crate::{OpenDocument, Session};

// Freeing less than this takes no longer than starting a task for it.
const BULK_BYTES: u64 = 4 * 1024 * 1024;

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
pub(crate) struct Releases {
    running: Mutex<Vec<Task<(), ()>>>,
    /// Used by a session without a scheduler.
    own: OnceLock<Scheduler>,
}

impl Releases {
    fn running(&self) -> std::sync::MutexGuard<'_, Vec<Task<(), ()>>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Free a large document away from the calling thread. Its bytes stay charged until they are free.
    pub fn release(&self, scheduler: Option<&Scheduler>, closed: OpenDocument<'_>) {
        let bytes = closed.account.usage().map_or(0, |usage| usage.bytes);
        closed.account.close();
        if bytes < BULK_BYTES {
            return;
        }
        let bulk = (closed.document, closed.package, closed.word_chart);
        let scheduler =
            scheduler.unwrap_or_else(|| self.own.get_or_init(|| Scheduler::new(NonZeroUsize::MIN)));
        let spec = TaskSpec::new(Queue::Background).detached();
        let release = scheduler.submit(spec, &[], move |_| {
            drop(bulk);
            Ok(())
        });
        let mut running = self.running();
        running.retain(|task| !task.status().state.is_final());
        // A refused task drops its closure, which frees the document.
        match release {
            Ok(task) => running.push(task),
            Err(error) => eprintln!("stage=release bytes={bytes} error={error:?}"),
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
        let running = std::mem::take(&mut *self.releases.running());
        for task in running {
            if let Err(error) = task.wait() {
                eprintln!("stage=release error={error:?}");
            }
        }
    }

    pub(crate) fn admit<T, E>(&self, open: impl FnOnce() -> Result<T, E>) -> Result<(Account, T), E>
    where
        E: From<ModelError>,
    {
        self.on_slot(None, || admit(&self.ledger, |_| open()))?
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
