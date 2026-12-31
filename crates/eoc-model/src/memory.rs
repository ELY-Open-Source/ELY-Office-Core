//! Byte accounting for one host session. Counters are logical payloads and exclude allocator overhead.

mod charge;
mod cost;
mod ledger;
mod scope;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

pub use charge::{Charge, Room, Shared};
pub(crate) use cost::Cost;
pub use ledger::{Account, Ledger, Process, Task};
pub use scope::{
    Scope, claim, collect, current, hold, on_behalf, pledge, recycle, reserve, scratch, vector,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Package,
    Model,
    Index,
    Undo,
    Snapshot,
    Scratch,
    Fonts,
    Tiles,
    SharedMemory,
    Queue,
    Decode,
    Upload,
    Gpu,
    /// Limited by its own quota and excluded from the memory totals.
    TemporaryDisk,
}

impl Category {
    pub const ALL: [Self; 14] = [
        Self::Package,
        Self::Model,
        Self::Index,
        Self::Undo,
        Self::Snapshot,
        Self::Scratch,
        Self::Fonts,
        Self::Tiles,
        Self::SharedMemory,
        Self::Queue,
        Self::Decode,
        Self::Upload,
        Self::Gpu,
        Self::TemporaryDisk,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Quota {
    Process,
    Document,
    Task,
    TemporaryDisk,
}

/// The refused request would have raised the named quota from `before` to `after` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exceeded {
    pub quota: Quota,
    pub category: Category,
    pub limit: u64,
    pub before: u64,
    pub after: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryError {
    Limit(Exceeded),
    Overflow(Category),
    Allocation { category: Category, bytes: u64 },
    InvalidLimits,
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for MemoryError {}

/// The host publishes these with its platform configuration. The default sets no limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub process: u64,
    pub document: u64,
    pub task: u64,
    pub temporary_disk: u64,
    /// Reaching this total starts reclamation.
    pub high: u64,
    /// Reclamation stops, and recovery may start, below this total.
    pub low: u64,
    /// Kept out of ordinary use for accepted commits, recovery and error replies.
    pub reserved: u64,
    /// Largest scratch capacity a running task keeps for reuse. An ended task keeps none.
    pub retained_scratch: u64,
    /// No further reclaimer starts after this time within one request.
    pub reclaim_timeout: Duration,
    /// Shortest time between two recovery steps.
    pub recovery_interval: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            process: u64::MAX,
            document: u64::MAX,
            task: u64::MAX,
            temporary_disk: u64::MAX,
            high: u64::MAX,
            low: u64::MAX,
            reserved: 0,
            retained_scratch: 32 * 1024 * 1024,
            reclaim_timeout: Duration::from_millis(50),
            recovery_interval: Duration::from_secs(1),
        }
    }
}

impl Limits {
    fn validate(self) -> Result<Self, MemoryError> {
        let ordinary = self.process.checked_sub(self.reserved);
        let valid = self.low > 0
            && self.low <= self.high
            && ordinary.is_some_and(|n| n > 0 && self.high <= n);
        valid.then_some(self).ok_or(MemoryError::InvalidLimits)
    }
}

/// Reclamation steps in the order they are taken. Recovery undoes them one at a time in reverse.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Stage {
    StopPrefetch,
    IdleProcesses,
    OffscreenTextures,
    RebuildableCaches,
    SmallerBatches,
    TemporaryStorage,
}

impl Stage {
    pub const ALL: [Self; 6] = [
        Self::StopPrefetch,
        Self::IdleProcesses,
        Self::OffscreenTextures,
        Self::RebuildableCaches,
        Self::SmallerBatches,
        Self::TemporaryStorage,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// Caches and prefetch. Refused above the high watermark and never causes reclamation.
    Optional,
    Ordinary,
    /// Accepted commits, recovery and error replies. May use the reserved bytes.
    Essential,
}

/// Frees data that can be rebuilt. Never called while the ledger is locked.
pub trait Reclaim: Send + Sync {
    fn reclaim(self: Arc<Self>);

    /// The stage this was registered for is no longer active.
    fn restore(self: Arc<Self>) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BlockKey {
    /// Address and length of a live immutable allocation.
    Address(usize, usize),
    Digest([u8; 32]),
}

impl BlockKey {
    pub fn of(bytes: &[u8]) -> Self {
        Self::Address(bytes.as_ptr() as usize, bytes.len())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessKind {
    Active,
    Idle,
    Batch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
/// A task includes the tasks it started that have not finished.
pub struct AccountUsage {
    pub id: u64,
    /// The document a task works on.
    pub document: Option<u64>,
    pub bytes: u64,
    pub peak: u64,
    pub categories: Vec<(Category, u64)>,
    /// Closed, or ended without finishing, with resources that are still held.
    pub closed: bool,
    pub cancelled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockUsage {
    pub category: Category,
    pub bytes: u64,
    /// Accounts holding the block. Only the first one is charged for it.
    pub holders: Vec<Option<u64>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Usage {
    pub bytes: u64,
    pub peak: u64,
    pub temporary_disk: u64,
    pub categories: Vec<(Category, u64)>,
    pub documents: Vec<AccountUsage>,
    pub tasks: Vec<AccountUsage>,
    pub blocks: Vec<BlockUsage>,
    pub processes: Vec<(ProcessKind, u64)>,
    pub pressure: Option<Stage>,
}

fn listed(totals: &[u64; Category::ALL.len()]) -> Vec<(Category, u64)> {
    Category::ALL
        .into_iter()
        .zip(*totals)
        .filter(|(_, bytes)| *bytes > 0)
        .collect()
}

impl Usage {
    pub fn category(&self, category: Category) -> u64 {
        find(&self.categories, category)
    }
}

impl AccountUsage {
    pub fn category(&self, category: Category) -> u64 {
        find(&self.categories, category)
    }
}

fn find(totals: &[(Category, u64)], category: Category) -> u64 {
    totals
        .iter()
        .find(|(key, _)| *key == category)
        .map_or(0, |(_, bytes)| *bytes)
}
