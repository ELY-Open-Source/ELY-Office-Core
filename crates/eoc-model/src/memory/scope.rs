use std::cell::RefCell;
use std::fmt;
use std::sync::{Arc, PoisonError, Weak};

use super::ledger::{Owner, Running};
use super::{BlockKey, Category, Charge, Ledger, MemoryError, Priority, Reclaim, Shared, Stage};

thread_local! {
    static CURRENT: RefCell<Option<Scope>> = const { RefCell::new(None) };
    static CLAIMS: RefCell<Option<Vec<Charge>>> = const { RefCell::new(None) };
}

/// Who pays for the reservations made while it is entered on this thread.
#[derive(Clone)]
pub struct Scope {
    ledger: Ledger,
    owner: Owner,
    priority: Priority,
    task: Option<Arc<Running>>,
}

impl fmt::Debug for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scope")
            .field("owner", &self.owner)
            .field("priority", &self.priority)
            .finish_non_exhaustive()
    }
}

struct Restore(Option<Scope>);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.replace(self.0.take());
    }
}

impl Scope {
    pub(super) fn new(
        ledger: Ledger,
        owner: Owner,
        priority: Priority,
        task: Option<Arc<Running>>,
    ) -> Self {
        Self {
            ledger,
            owner,
            priority,
            task,
        }
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub fn enter<T>(&self, work: impl FnOnce() -> T) -> T {
        let _restore = Restore(CURRENT.replace(Some(self.clone())));
        work()
    }

    pub(crate) fn essential_for(&self, other: &Self) -> bool {
        self.priority == Priority::Essential
            && self.owner.document == other.owner.document
            && self.ledger.same(&other.ledger)
    }

    /// For resources that outlive the current task and belong to its document.
    pub fn for_document(&self) -> Self {
        Self {
            ledger: self.ledger.clone(),
            owner: Owner {
                task: None,
                ..self.owner
            },
            priority: self.priority,
            task: None,
        }
    }

    pub fn with_priority(self, priority: Priority) -> Self {
        Self { priority, ..self }
    }

    pub(super) fn task_in(&self, ledger: &Ledger) -> Option<u64> {
        self.owner.task.filter(|_| self.ledger.same(ledger))
    }

    pub(super) fn document_in(&self, ledger: &Ledger) -> Option<u64> {
        self.owner.document.filter(|_| self.ledger.same(ledger))
    }

    pub fn reserve(&self, category: Category, bytes: u64) -> Result<Charge, MemoryError> {
        self.ledger
            .reserve(self.owner, category, bytes, self.priority)
    }

    /// Room for something that can be rebuilt. None means it should not be kept.
    pub fn optional(&self, category: Category, bytes: u64) -> Option<Charge> {
        self.ledger
            .reserve(self.owner, category, bytes, Priority::Optional)
            .ok()
    }

    pub(crate) fn share(
        &self,
        category: Category,
        key: BlockKey,
        bytes: u64,
    ) -> Result<Shared, MemoryError> {
        self.ledger
            .share(self.owner, category, key, bytes, None, self.priority)
    }

    /// Account for a block that already exists, whatever the limits are.
    pub(crate) fn adopt(&self, category: Category, key: BlockKey, bytes: u64) -> Shared {
        self.ledger.adopt(self.owner, category, key, bytes)
    }

    /// Account for memory that already exists, whatever the limits are.
    pub fn record(&self, category: Category, bytes: u64) -> Charge {
        let mut charge = Charge::new(&self.ledger, self.owner, category, 0);
        charge.adjust(bytes);
        charge
    }

    /// Hold immutable bytes with a known digest, replacing a second copy with the one already held.
    pub fn intern(
        &self,
        category: Category,
        digest: [u8; 32],
        data: Arc<[u8]>,
    ) -> Result<(Arc<[u8]>, Shared), MemoryError> {
        if let Some(found) = self.interned(digest) {
            return Ok(found);
        }
        let key = BlockKey::Digest(digest);
        let bytes = data.len() as u64;
        let shared =
            self.ledger
                .share(self.owner, category, key, bytes, Some(&data), self.priority)?;
        Ok((data, shared))
    }

    pub fn interned(&self, digest: [u8; 32]) -> Option<(Arc<[u8]>, Shared)> {
        self.ledger.find(self.owner, digest)
    }

    pub fn on_pressure(&self, stage: Stage, target: Weak<dyn Reclaim>) {
        self.ledger.register(stage, self.owner.document, target);
    }
}

pub fn current() -> Option<Scope> {
    CURRENT.with_borrow(Clone::clone)
}

/// Charge whatever is running, or the given document when nothing is.
pub fn on_behalf<T>(document: Option<&Scope>, work: impl FnOnce() -> T) -> T {
    match (current(), document) {
        (None, Some(scope)) => scope.enter(work),
        _ => work(),
    }
}

/// Reserve before allocating. Outside a scope the caller has chosen not to keep accounts.
pub fn reserve(category: Category, bytes: u64) -> Result<Charge, MemoryError> {
    match current() {
        Some(scope) => scope.reserve(category, bytes),
        None => Ok(Charge::default()),
    }
}

/// Count a loaded immutable allocation once for all its holders. Drop this with the allocation.
pub fn hold(category: Category, data: &[u8]) -> Result<Option<Shared>, MemoryError> {
    current()
        .map(|scope| scope.share(category, BlockKey::of(data), data.len() as u64))
        .transpose()
}

/// Reserve on behalf of the closest `collect`, for code that returns plain buffers.
pub fn claim(category: Category, bytes: u64) -> Result<(), MemoryError> {
    pledge(reserve(category, bytes)?);
    Ok(())
}

/// Leave a charge with the closest `collect`.
pub fn pledge(charge: Charge) {
    CLAIMS.with_borrow_mut(|claims| {
        if let Some(claims) = claims {
            claims.push(charge);
        }
    });
}

struct Outer(Option<Vec<Charge>>);

impl Drop for Outer {
    fn drop(&mut self) {
        CLAIMS.replace(self.0.take());
    }
}

/// Run the work and return the reservations it claimed. Drop them with the buffers they cover.
pub fn collect<T>(work: impl FnOnce() -> T) -> (T, Vec<Charge>) {
    let _outer = Outer(CLAIMS.replace(Some(Vec::new())));
    let value = work();
    let claims = CLAIMS.take().unwrap_or_default();
    (value, claims)
}

fn size<T>(category: Category, count: usize) -> Result<u64, MemoryError> {
    count
        .checked_mul(size_of::<T>())
        .filter(|&bytes| isize::try_from(bytes).is_ok())
        .map(|bytes| bytes as u64)
        .ok_or(MemoryError::Overflow(category))
}

/// Check the size, reserve it, allocate, then settle for the capacity actually obtained.
pub fn vector<T>(category: Category, count: usize) -> Result<(Vec<T>, Charge), MemoryError> {
    let bytes = size::<T>(category, count)?;
    let mut charge = reserve(category, bytes)?;
    let mut data = Vec::new();
    data.try_reserve_exact(count)
        .map_err(|_| MemoryError::Allocation { category, bytes })?;
    let actual = size::<T>(category, data.capacity())?;
    if actual > bytes {
        charge.merge(reserve(category, actual - bytes)?);
    }
    Ok((data, charge))
}

/// A byte buffer for temporary use, taken from the running task's scratch when one is large enough.
pub fn scratch(category: Category, count: usize) -> Result<(Vec<u8>, Charge), MemoryError> {
    match reuse(category, count) {
        Some(found) => Ok(found),
        None => vector(category, count),
    }
}

fn reuse(category: Category, count: usize) -> Option<(Vec<u8>, Charge)> {
    let task = current()?.task?;
    // A buffer that is too small is freed here, before its replacement is reserved.
    let idle = task
        .pool
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let (mut data, mut charge) = idle.filter(|(data, _)| data.capacity() >= count)?;
    data.clear();
    charge.retag(category);
    Some((data, charge))
}

/// Give a finished scratch buffer back to the running task, within its retained capacity.
pub fn recycle(data: Vec<u8>, mut charge: Charge) {
    let Some((scope, task)) = current().and_then(|s| s.task.clone().map(|t| (s, t))) else {
        return;
    };
    let limits = scope.ledger.limits();
    let size = data.capacity() as u64;
    charge.shrink(size);
    if charge.bytes() == size && size <= limits.retained_scratch {
        charge.retag(Category::Scratch);
        let mut pool = task.pool.lock().unwrap_or_else(PoisonError::into_inner);
        *pool = Some((data, charge));
    }
}
