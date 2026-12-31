use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::{Document, Snapshot};
use crate::memory::{
    Account, BlockKey, Category, Charge, Cost, MemoryError, Priority, Scope, Shared, current,
};
use crate::{CalculatedValue, CellAddress, ChangeSet, Model, ModelError};

// What the current version uses. Charges for blocks it no longer has move to the version that does.
struct Live {
    account: Account,
    model: Charge,
    results: Charge,
    blocks: HashMap<BlockKey, (usize, Shared)>,
}

impl Live {
    fn insert(&mut self, shared: Shared) {
        match self.blocks.entry(shared.key()) {
            Entry::Occupied(mut entry) => entry.get_mut().0 += 1,
            Entry::Vacant(slot) => {
                slot.insert((1, shared));
            }
        }
    }
}

// Bytes that exist only because a superseded version is still referenced.
#[derive(Default)]
struct Retained {
    charge: Charge,
    blocks: Vec<Shared>,
}

/// The accounts travel with the content, so an outstanding snapshot keeps its charge after closing.
#[derive(Clone, Default)]
pub(super) struct Held {
    document: Arc<Mutex<Option<Live>>>,
    own: Arc<Mutex<Retained>>,
}

/// Room for the blocks an edit adds, reserved before the edit is published.
pub(super) struct Growth {
    model: Charge,
    shared: Vec<Shared>,
    new_bytes: u64,
    old: Cost,
}

fn results(snapshot: &Snapshot) -> u64 {
    snapshot.results.len() as u64 * RESULT_BYTES
}

const RESULT_BYTES: u64 = size_of::<(CellAddress, CalculatedValue)>() as u64;

fn share(scope: &Scope, cost: &Cost) -> Result<Vec<Shared>, MemoryError> {
    cost.blocks
        .iter()
        .map(|&(key, bytes)| scope.share(Category::Model, key, bytes))
        .collect()
}

impl Held {
    pub fn next(&self) -> Self {
        Self {
            document: Arc::clone(&self.document),
            own: Arc::default(),
        }
    }

    fn live(&self) -> MutexGuard<'_, Option<Live>> {
        self.document.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn own(&self) -> MutexGuard<'_, Retained> {
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn scope(&self, priority: Priority) -> Option<Scope> {
        let scope = self.live().as_ref()?.account.scope(priority);
        // Work done as part of a save, such as its recalculation, may use the reserve too.
        match current() {
            Some(outer) if outer.essential_for(&scope) => Some(outer.for_document()),
            _ => Some(scope),
        }
    }

    pub fn reserve(&self, category: Category, bytes: u64) -> Result<Charge, MemoryError> {
        match self.scope(Priority::Ordinary) {
            Some(scope) => scope.reserve(category, bytes),
            None => Ok(Charge::default()),
        }
    }

    pub fn grow(
        &self,
        before: &Model,
        after: &Model,
        changes: &ChangeSet,
        priority: Priority,
    ) -> Result<Option<Growth>, MemoryError> {
        let Some(scope) = self.scope(priority) else {
            return Ok(None);
        };
        let new = after.changed_cost(before, changes);
        Ok(Some(Growth {
            model: scope.reserve(Category::Model, new.bytes)?,
            shared: share(&scope, &new)?,
            new_bytes: new.bytes,
            old: before.changed_cost(after, changes),
        }))
    }

    /// History keeps everything needed to travel, so moving along it needs no new room.
    pub fn travel(&self, before: &Model, after: &Model, changes: &ChangeSet) -> Option<Growth> {
        let scope = self.scope(Priority::Essential)?;
        let new = after.changed_cost(before, changes);
        Some(Growth {
            model: Charge::default(),
            shared: new
                .blocks
                .iter()
                .map(|&(key, bytes)| scope.adopt(Category::Model, key, bytes))
                .collect(),
            new_bytes: new.bytes,
            old: before.changed_cost(after, changes),
        })
    }

    pub fn append(&self, chunk: &Model) -> Result<Option<Growth>, MemoryError> {
        let Some(scope) = self.scope(Priority::Ordinary) else {
            return Ok(None);
        };
        let new = chunk.cost();
        Ok(Some(Growth {
            model: scope.reserve(Category::Model, new.bytes)?,
            shared: share(&scope, &new)?,
            new_bytes: new.bytes,
            old: Cost::default(),
        }))
    }

    pub fn extend(&self, growth: Growth) {
        if let Some(live) = self.live().as_mut() {
            live.model.merge(growth.model);
            growth.shared.into_iter().for_each(|s| live.insert(s));
        }
    }

    /// Make the next version current. This version keeps the charge for what only it still uses.
    pub fn supersede(&self, next: &Self, growth: Growth, category: Category) {
        let mut live = self.live();
        let Some(live) = live.as_mut() else { return };
        let returning = std::mem::take(&mut *next.own());
        let target = live.model.bytes().saturating_sub(growth.old.bytes) + growth.new_bytes;
        let mut retained = Retained {
            charge: live.model.split(growth.old.bytes, category),
            blocks: Vec::new(),
        };
        live.model.merge(growth.model);
        live.model.merge(returning.charge);
        live.model.adjust(target);
        growth.shared.into_iter().for_each(|s| live.insert(s));
        for (key, _) in growth.old.blocks {
            if let Entry::Occupied(mut entry) = live.blocks.entry(key) {
                retained.blocks.push(entry.get().1.clone());
                entry.get_mut().0 -= 1;
                if entry.get().0 == 0 {
                    drop(entry.remove());
                }
            }
        }
        *self.own() = retained;
    }

    /// A restored redo step holds what the version before it does not have yet.
    pub fn retain_redo(
        &self,
        before: &Model,
        own: &Model,
        changes: &ChangeSet,
    ) -> Result<(), MemoryError> {
        if let Some(scope) = self.scope(Priority::Essential) {
            let cost = own.changed_cost(before, changes);
            *self.own() = Retained {
                charge: scope.reserve(Category::Undo, cost.bytes)?,
                blocks: share(&scope, &cost)?,
            };
        }
        Ok(())
    }

    /// Move the charge when the version enters or leaves the history.
    pub fn retag(&self, category: Category) {
        self.own().charge.retag(category);
    }

    pub fn publish_results(&self, previous: &Snapshot, next: &Snapshot, room: Charge) {
        let mut live = self.live();
        let Some(live) = live.as_mut() else { return };
        let replaced = (next.changes.cells.len() as u64 * RESULT_BYTES)
            .max(results(previous).saturating_sub(results(next)))
            .min(results(previous));
        live.results.merge(room);
        live.results.adjust(results(next));
        if replaced > 0 && Arc::strong_count(&previous.lease) > 1 {
            let scope = live.account.scope(Priority::Ordinary);
            // A snapshot is superseded once, so its lease is always empty here.
            let charge = scope.record(Category::Snapshot, replaced);
            drop(previous.lease.set(charge));
        }
    }

    pub fn results_room(&self, previous: usize, next: usize) -> Result<Charge, MemoryError> {
        let growth = next.saturating_sub(previous) as u64 * RESULT_BYTES;
        self.reserve(Category::Model, growth)
    }
}

impl Document {
    /// Charge this document to an account. Call it before the first edit.
    pub fn set_account(&self, account: &Account) -> Result<(), ModelError> {
        let scope = account.scope(Priority::Ordinary);
        loop {
            let current = self.snapshot()?;
            if let Some(live) = current.content.held.live().as_ref()
                && live.account.same(account)
            {
                return Ok(());
            }
            let cost = current.model().cost();
            let mut live = Live {
                account: account.clone(),
                model: scope.reserve(Category::Model, cost.bytes)?,
                results: scope.record(Category::Model, results(&current)),
                blocks: HashMap::new(),
            };
            share(&scope, &cost)?
                .into_iter()
                .for_each(|s| live.insert(s));
            let state = self.state()?;
            if state.current.version == current.version {
                *current.content.held.live() = Some(live);
                return Ok(());
            }
        }
    }

    /// The account for resources derived from this document.
    pub fn scope(&self) -> Result<Option<Scope>, ModelError> {
        Ok(self.snapshot()?.scope())
    }
}

impl Snapshot {
    /// The account of the document this snapshot was taken from.
    pub fn scope(&self) -> Option<Scope> {
        self.content.held.scope(Priority::Ordinary)
    }
}
