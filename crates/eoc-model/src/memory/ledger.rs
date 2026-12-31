use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Instant;

use super::{
    AccountUsage, BlockKey, BlockUsage, Category, Charge, Exceeded, Limits, MemoryError, Priority,
    ProcessKind, Quota, Reclaim, Scope, Shared, Stage, Usage, current, listed,
};

type Totals = [u64; Category::ALL.len()];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Owner {
    pub document: Option<u64>,
    pub task: Option<u64>,
}

impl Owner {
    // Blocks outlive the task that loaded them, so a document holds them directly.
    fn of_block(self) -> Self {
        match self.document {
            Some(_) => Self { task: None, ..self },
            None => self,
        }
    }
}

#[derive(Default)]
struct Entry {
    document: Option<u64>,
    // A task started by another one counts toward both until it finishes.
    parent: Option<u64>,
    bytes: u64,
    peak: u64,
    totals: Totals,
    closed: bool,
    cancelled: bool,
}

impl Entry {
    fn add(&mut self, category: Category, bytes: u64) {
        self.totals[category as usize] += bytes;
        if category != Category::TemporaryDisk {
            self.bytes += bytes;
        }
    }

    fn sub(&mut self, category: Category, bytes: u64) {
        self.totals[category as usize] -= bytes;
        if category != Category::TemporaryDisk {
            self.bytes -= bytes;
        }
    }

    fn spent(&self) -> bool {
        self.closed && self.totals.iter().all(|&n| n == 0)
    }

    fn usage(&self, id: u64) -> AccountUsage {
        AccountUsage {
            id,
            document: self.document,
            bytes: self.bytes,
            peak: self.peak,
            categories: listed(&self.totals),
            closed: self.closed,
            cancelled: self.cancelled,
        }
    }
}

struct Block {
    category: Category,
    bytes: u64,
    data: Option<Weak<[u8]>>,
    // The first holder is charged. The rest are recorded with their reference counts.
    holders: Vec<(Owner, usize)>,
}

struct Reclaimer {
    stage: Stage,
    document: Option<u64>,
    target: Weak<dyn Reclaim>,
}

#[derive(Default)]
pub(super) struct State {
    limits: Limits,
    whole: Entry,
    issued: u64,
    documents: BTreeMap<u64, Entry>,
    tasks: BTreeMap<u64, Entry>,
    blocks: BTreeMap<BlockKey, Block>,
    processes: BTreeMap<u64, (ProcessKind, u64)>,
    reclaimers: Vec<Reclaimer>,
    // Number of active stages, counted from the first.
    level: usize,
    notice: bool,
    stepped: Option<Instant>,
}

impl State {
    fn issue(&mut self) -> u64 {
        self.issued += 1;
        self.issued
    }

    pub fn add(&mut self, owner: Owner, category: Category, bytes: u64) {
        self.whole.add(category, bytes);
        if let Some(entry) = owner.document.and_then(|id| self.documents.get_mut(&id)) {
            entry.add(category, bytes);
        }
        let mut next = owner.task;
        while let Some(entry) = next.and_then(|id| self.tasks.get_mut(&id)) {
            entry.add(category, bytes);
            next = entry.parent;
        }
    }

    // Peaks are taken once an operation is complete, so a transfer never counts its bytes twice.
    pub fn mark_peak(&mut self, owner: Owner) {
        let document = owner.document.and_then(|id| self.documents.get_mut(&id));
        for entry in document.into_iter().chain([&mut self.whole]) {
            entry.peak = entry.peak.max(entry.bytes);
        }
        let mut next = owner.task;
        while let Some(entry) = next.and_then(|id| self.tasks.get_mut(&id)) {
            entry.peak = entry.peak.max(entry.bytes);
            next = entry.parent;
        }
    }

    /// Adding first keeps a closed account from being pruned halfway.
    pub fn transfer(&mut self, from: (Owner, Category), to: (Owner, Category), bytes: u64) {
        self.add(to.0, to.1, bytes);
        self.sub(from.0, from.1, bytes);
        self.mark_peak(to.0);
    }

    pub fn sub(&mut self, owner: Owner, category: Category, bytes: u64) {
        self.whole.sub(category, bytes);
        if let Some(id) = owner.document
            && let Some(entry) = self.documents.get_mut(&id)
        {
            entry.sub(category, bytes);
            if entry.spent() {
                self.documents.remove(&id);
            }
        }
        let mut next = owner.task;
        while let Some(id) = next
            && let Some(entry) = self.tasks.get_mut(&id)
        {
            entry.sub(category, bytes);
            next = entry.parent;
            if entry.spent() {
                self.tasks.remove(&id);
            }
        }
    }

    fn admit(
        &self,
        owner: Owner,
        category: Category,
        bytes: u64,
        priority: Priority,
    ) -> Result<(), Exceeded> {
        let check = |quota, limit: u64, before: u64| {
            let after = before.saturating_add(bytes);
            if after > limit {
                return Err(Exceeded {
                    quota,
                    category,
                    limit,
                    before,
                    after,
                });
            }
            Ok(())
        };
        let limits = &self.limits;
        if category == Category::TemporaryDisk {
            return check(
                Quota::TemporaryDisk,
                limits.temporary_disk,
                self.whole.totals[category as usize],
            );
        }
        let (extra, process) = match priority {
            Priority::Essential => (limits.reserved, limits.process),
            Priority::Ordinary => (0, limits.process - limits.reserved),
            Priority::Optional => (0, if self.level > 0 { 0 } else { limits.high }),
        };
        let mut next = owner.task;
        while let Some(entry) = next.and_then(|id| self.tasks.get(&id)) {
            check(Quota::Task, limits.task.saturating_add(extra), entry.bytes)?;
            next = entry.parent;
        }
        if let Some(entry) = owner.document.and_then(|id| self.documents.get(&id)) {
            check(
                Quota::Document,
                limits.document.saturating_add(extra),
                entry.bytes,
            )?;
        }
        check(Quota::Process, process, self.whole.bytes)
    }

    // The registration order decides the order within one stage.
    fn targets(&mut self, stage: Stage, document: Option<u64>) -> Vec<Arc<dyn Reclaim>> {
        self.reclaimers.retain(|r| r.target.strong_count() > 0);
        self.reclaimers
            .iter()
            .filter(|r| r.stage == stage && (document.is_none() || r.document == document))
            .filter_map(|r| r.target.upgrade())
            .collect()
    }

    fn wants_relief(&self) -> bool {
        if self.level == Stage::ALL.len() {
            return false;
        }
        let notified = self.notice && self.level <= Stage::SmallerBatches as usize;
        notified || self.whole.bytes >= self.limits.high
    }

    fn join(&mut self, key: BlockKey, owner: Owner) -> bool {
        let Some(block) = self.blocks.get_mut(&key) else {
            return false;
        };
        match block.holders.iter_mut().find(|(id, _)| *id == owner) {
            Some((_, count)) => *count += 1,
            None => block.holders.push((owner, 1)),
        }
        true
    }

    pub fn leave(&mut self, key: BlockKey, owner: Owner) {
        let Some(block) = self.blocks.get_mut(&key) else {
            return;
        };
        let Some(index) = block.holders.iter().position(|(id, _)| *id == owner) else {
            return;
        };
        block.holders[index].1 -= 1;
        if block.holders[index].1 > 0 {
            return;
        }
        block.holders.remove(index);
        let (category, bytes) = (block.category, block.bytes);
        let next = block.holders.first().map(|(id, _)| *id);
        if next.is_none() {
            self.blocks.remove(&key);
        }
        if index == 0 {
            match next {
                Some(next) => self.transfer((owner, category), (next, category), bytes),
                None => self.sub(owner, category, bytes),
            }
        }
    }
}

pub(super) struct Core {
    state: Mutex<State>,
}

/// Shared by every document, task and cache of one host session, or by one standalone SDK instance.
#[derive(Clone)]
pub struct Ledger(pub(super) Arc<Core>);

impl fmt::Debug for Ledger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Ledger").finish_non_exhaustive()
    }
}

impl Default for Ledger {
    fn default() -> Self {
        Self(Arc::new(Core {
            state: Mutex::default(),
        }))
    }
}

impl Ledger {
    pub fn new(limits: Limits) -> Result<Self, MemoryError> {
        let ledger = Self::default();
        ledger.set_limits(limits)?;
        Ok(ledger)
    }

    // No caller code runs under this lock, so a poisoned state is still consistent.
    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn limits(&self) -> Limits {
        self.lock().limits
    }

    /// Lowering a limit below the current use keeps what is held and restricts new requests.
    pub fn set_limits(&self, limits: Limits) -> Result<(), MemoryError> {
        self.lock().limits = limits.validate()?;
        self.relieve();
        Ok(())
    }

    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn document(&self) -> Account {
        let mut state = self.lock();
        let id = state.issue();
        state.documents.insert(id, Entry::default());
        drop(state);
        Account(Arc::new(DocumentAccount {
            ledger: self.clone(),
            id,
        }))
    }

    /// For resources that every document of the session uses.
    pub fn scope(&self, priority: Priority) -> Scope {
        Scope::new(self.clone(), Owner::default(), priority, None)
    }

    /// A task started inside another one of this ledger also counts toward that one.
    pub fn task(&self, document: Option<&Account>) -> Task {
        let document = document.map(Account::id);
        let parent = current().and_then(|scope| scope.task_in(self));
        let mut state = self.lock();
        let id = state.issue();
        let entry = Entry {
            document,
            parent,
            ..Entry::default()
        };
        state.tasks.insert(id, entry);
        drop(state);
        Task(Arc::new(Running {
            pool: Mutex::default(),
            ledger: self.clone(),
            owner: Owner {
                document,
                task: Some(id),
            },
        }))
    }

    /// Record another process of this host session. Its bytes were allocated before they are reported.
    pub fn process(&self, kind: ProcessKind) -> Process {
        let mut state = self.lock();
        let id = state.issue();
        state.processes.insert(id, (kind, 0));
        drop(state);
        Process {
            ledger: self.clone(),
            id,
        }
    }

    /// A document quota only calls the reclaimers registered for that document.
    pub fn on_pressure(&self, stage: Stage, document: Option<&Account>, target: Weak<dyn Reclaim>) {
        self.register(stage, document.map(Account::id), target);
    }

    pub(super) fn register(&self, stage: Stage, document: Option<u64>, target: Weak<dyn Reclaim>) {
        self.lock().reclaimers.push(Reclaimer {
            stage,
            document,
            target,
        });
    }

    /// Report the operating system's memory notice, or its end.
    pub fn set_system_pressure(&self, active: bool) {
        self.lock().notice = active;
        if active {
            self.relieve();
        }
    }

    /// The last active stage. Each call may take one recovery step.
    pub fn pressure(&self) -> Option<Stage> {
        let mut state = self.lock();
        let calm = !state.notice && state.whole.bytes < state.limits.low;
        let interval = state.limits.recovery_interval;
        if state.level > 0 && calm && state.stepped.is_none_or(|at| at.elapsed() >= interval) {
            state.level -= 1;
            state.stepped = Some(Instant::now());
            let ended = Stage::ALL[state.level];
            let targets = state.targets(ended, None);
            let level = state.level;
            drop(state);
            for target in targets {
                target.restore();
            }
            return level.checked_sub(1).map(|i| Stage::ALL[i]);
        }
        state.level.checked_sub(1).map(|i| Stage::ALL[i])
    }

    pub fn allows_prefetch(&self) -> bool {
        self.pressure().is_none()
    }

    /// Units to run in one batch, halved while batches must stay small.
    pub fn batch(&self, units: usize) -> usize {
        if self.pressure() >= Some(Stage::SmallerBatches) {
            units.div_ceil(2)
        } else {
            units
        }
    }

    pub fn usage(&self) -> Usage {
        let state = self.lock();
        let list = |accounts: &BTreeMap<u64, Entry>| {
            accounts
                .iter()
                .map(|(&id, entry)| entry.usage(id))
                .collect()
        };
        Usage {
            bytes: state.whole.bytes,
            peak: state.whole.peak,
            temporary_disk: state.whole.totals[Category::TemporaryDisk as usize],
            categories: listed(&state.whole.totals),
            documents: list(&state.documents),
            tasks: list(&state.tasks),
            blocks: state
                .blocks
                .values()
                .map(|block| BlockUsage {
                    category: block.category,
                    bytes: block.bytes,
                    holders: block.holders.iter().map(|(id, _)| id.document).collect(),
                })
                .collect(),
            processes: state.processes.values().copied().collect(),
            pressure: state.level.checked_sub(1).map(|i| Stage::ALL[i]),
        }
    }

    fn take(
        &self,
        owner: Owner,
        category: Category,
        bytes: u64,
        priority: Priority,
    ) -> Result<bool, Exceeded> {
        let mut state = self.lock();
        state.admit(owner, category, bytes, priority)?;
        state.add(owner, category, bytes);
        state.mark_peak(owner);
        Ok(state.wants_relief())
    }

    pub(super) fn reserve(
        &self,
        owner: Owner,
        category: Category,
        bytes: u64,
        priority: Priority,
    ) -> Result<Charge, MemoryError> {
        let mut refusal = match self.take(owner, category, bytes, priority) {
            Ok(relief) => {
                let charge = Charge::new(self, owner, category, bytes);
                if relief && priority != Priority::Optional {
                    self.relieve();
                }
                return Ok(charge);
            }
            Err(refusal) => refusal,
        };
        if priority != Priority::Optional && refusal.quota != Quota::TemporaryDisk {
            let limits = self.limits();
            let started = Instant::now();
            for (index, stage) in Stage::ALL.into_iter().enumerate() {
                let targets = {
                    let mut state = self.lock();
                    let document = match refusal.quota {
                        Quota::Process => {
                            if index >= state.level {
                                state.level = index + 1;
                                state.stepped = Some(started);
                            }
                            None
                        }
                        _ => owner.document,
                    };
                    if refusal.quota != Quota::Process && document.is_none() {
                        break;
                    }
                    state.targets(stage, document)
                };
                for target in targets {
                    if started.elapsed() >= limits.reclaim_timeout {
                        break;
                    }
                    target.reclaim();
                }
                match self.take(owner, category, bytes, priority) {
                    Ok(_) => return Ok(Charge::new(self, owner, category, bytes)),
                    Err(latest) => refusal = latest,
                }
            }
        }
        if priority != Priority::Optional {
            eprintln!("stage=memory_reserve error={refusal:?}");
        }
        Err(MemoryError::Limit(refusal))
    }

    /// Take stages in order until the total is under the low watermark or the time limit passes.
    fn relieve(&self) {
        let started = Instant::now();
        if !self.lock().wants_relief() {
            return;
        }
        loop {
            let (stage, targets, limit) = {
                let mut state = self.lock();
                let next = state.level;
                let notified = state.notice && next <= Stage::SmallerBatches as usize;
                if next == Stage::ALL.len()
                    || (!notified && state.whole.bytes < state.limits.low)
                    || started.elapsed() >= state.limits.reclaim_timeout
                {
                    return;
                }
                state.level += 1;
                state.stepped = Some(started);
                let stage = Stage::ALL[next];
                (
                    stage,
                    state.targets(stage, None),
                    state.limits.reclaim_timeout,
                )
            };
            let before = self.lock().whole.bytes;
            for target in targets {
                if started.elapsed() >= limit {
                    return;
                }
                target.reclaim();
            }
            eprintln!(
                "stage=memory_reclaim step={stage:?} before={before} after={}",
                self.lock().whole.bytes
            );
        }
    }

    pub(super) fn share(
        &self,
        owner: Owner,
        category: Category,
        key: BlockKey,
        bytes: u64,
        data: Option<&Arc<[u8]>>,
        priority: Priority,
    ) -> Result<Shared, MemoryError> {
        let owner = owner.of_block();
        // An allocation that is already held by its address keeps that one entry.
        let key = match data.map(|data| BlockKey::of(data)) {
            Some(held) if self.lock().blocks.contains_key(&held) => held,
            _ => key,
        };
        let shared = || Shared::new(self, owner, key);
        if self.lock().join(key, owner) {
            return Ok(shared());
        }
        let charge = self.reserve(owner, category, bytes, priority)?;
        let mut state = self.lock();
        if state.join(key, owner) {
            drop(state);
            drop(charge);
            return Ok(shared());
        }
        let block = Block {
            category,
            bytes,
            data: data.map(Arc::downgrade),
            holders: vec![(owner, 1)],
        };
        state.blocks.insert(key, block);
        drop(state);
        charge.keep();
        Ok(shared())
    }

    pub(super) fn adopt(
        &self,
        owner: Owner,
        category: Category,
        key: BlockKey,
        bytes: u64,
    ) -> Shared {
        let owner = owner.of_block();
        let mut state = self.lock();
        if !state.join(key, owner) {
            state.add(owner, category, bytes);
            state.mark_peak(owner);
            let block = Block {
                category,
                bytes,
                data: None,
                holders: vec![(owner, 1)],
            };
            state.blocks.insert(key, block);
        }
        drop(state);
        Shared::new(self, owner, key)
    }

    pub(super) fn find(&self, owner: Owner, digest: [u8; 32]) -> Option<(Arc<[u8]>, Shared)> {
        let key = BlockKey::Digest(digest);
        let owner = owner.of_block();
        let mut state = self.lock();
        let data = state.blocks.get(&key)?.data.as_ref()?.upgrade()?;
        state.join(key, owner);
        drop(state);
        Some((data, Shared::new(self, owner, key)))
    }

    pub(super) fn rejoin(&self, owner: Owner, key: BlockKey) {
        self.lock().join(key, owner);
    }
}

struct DocumentAccount {
    ledger: Ledger,
    id: u64,
}

impl DocumentAccount {
    fn close(&self) {
        let mut state = self.ledger.lock();
        if let Some(entry) = state.documents.get_mut(&self.id) {
            entry.closed = true;
            if entry.spent() {
                state.documents.remove(&self.id);
            }
        }
    }
}

impl Drop for DocumentAccount {
    fn drop(&mut self) {
        self.close();
    }
}

/// A document's share. Bytes still held after closing stay charged until their last holder drops them.
#[derive(Clone)]
pub struct Account(Arc<DocumentAccount>);

impl Account {
    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub fn ledger(&self) -> &Ledger {
        &self.0.ledger
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn close(&self) {
        self.0.close();
    }

    pub fn usage(&self) -> Option<AccountUsage> {
        let state = self.0.ledger.lock();
        Some(state.documents.get(&self.0.id)?.usage(self.0.id))
    }

    pub(super) fn owner(&self) -> Owner {
        Owner {
            document: Some(self.0.id),
            task: None,
        }
    }

    pub fn scope(&self, priority: Priority) -> Scope {
        Scope::new(self.0.ledger.clone(), self.owner(), priority, None)
    }
}

pub(super) struct Running {
    // Declared first so its charges return before the account closes.
    pub pool: Mutex<Option<(Vec<u8>, Charge)>>,
    pub ledger: Ledger,
    pub owner: Owner,
}

impl Drop for Running {
    fn drop(&mut self) {
        drop(
            self.pool
                .get_mut()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let mut state = self.ledger.lock();
        if let Some(id) = self.owner.task
            && let Some(entry) = state.tasks.get_mut(&id)
        {
            entry.closed = true;
            if entry.spent() {
                state.tasks.remove(&id);
            }
        }
    }
}

/// One unit of work. Dropping it unfinished keeps its unreturned bytes on the task account.
pub struct Task(Arc<Running>);

impl Task {
    pub fn id(&self) -> Option<u64> {
        self.0.owner.task
    }

    pub fn scope(&self, priority: Priority) -> Scope {
        Scope::new(
            self.0.ledger.clone(),
            self.0.owner,
            priority,
            Some(self.0.clone()),
        )
    }

    pub fn cancel(&self) {
        let mut state = self.0.ledger.lock();
        if let Some(entry) = self.0.owner.task.and_then(|id| state.tasks.get_mut(&id)) {
            entry.cancelled = true;
        }
    }

    pub fn usage(&self) -> Option<AccountUsage> {
        let state = self.0.ledger.lock();
        let id = self.0.owner.task?;
        Some(state.tasks.get(&id)?.usage(id))
    }

    /// Like `scope`, and also on the account of the given document if this ledger keeps it.
    pub fn scope_on(&self, document: Option<&Scope>, priority: Priority) -> Scope {
        let mut owner = self.0.owner;
        if owner.document.is_none() {
            owner.document = document.and_then(|scope| scope.document_in(&self.0.ledger));
        }
        Scope::new(self.0.ledger.clone(), owner, priority, Some(self.0.clone()))
    }

    /// Free the idle scratch buffer of a task whose account stays open.
    pub fn release_scratch(&self) {
        let idle = self
            .0
            .pool
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(idle);
    }

    /// Hand the task's results to its document and close the task account.
    pub fn finish(self) {
        self.release_scratch();
        let Some(id) = self.0.owner.task else { return };
        let mut state = self.0.ledger.lock();
        let Some(done) = state.tasks.remove(&id) else {
            return;
        };
        let mut next = done.parent;
        while let Some(parent) = next
            && let Some(entry) = state.tasks.get_mut(&parent)
        {
            for (category, bytes) in Category::ALL.into_iter().zip(done.totals) {
                entry.sub(category, bytes);
            }
            next = entry.parent;
            if entry.spent() {
                state.tasks.remove(&parent);
            }
        }
    }
}

/// Another process of the session, listed until dropped.
pub struct Process {
    ledger: Ledger,
    id: u64,
}

impl Process {
    pub fn report(&self, bytes: u64) {
        let mut state = self.ledger.lock();
        if let Some(entry) = state.processes.get_mut(&self.id) {
            let old = std::mem::replace(&mut entry.1, bytes);
            state.whole.bytes = state.whole.bytes - old + bytes;
            state.whole.peak = state.whole.peak.max(state.whole.bytes);
        }
        drop(state);
        self.ledger.relieve();
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        let mut state = self.ledger.lock();
        if let Some((_, bytes)) = state.processes.remove(&self.id) {
            state.whole.bytes -= bytes;
        }
    }
}
