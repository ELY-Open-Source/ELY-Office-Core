use std::collections::BTreeMap;
use std::num::NonZeroUsize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShareId(u64);

#[derive(Default)]
struct Member {
    demand: usize,
    limit: usize,
    /// Slots the process may still occupy: its limit, or more until it confirms a lower one.
    held: usize,
    served: u64,
}

/// Divides one session's compute limit between worker and batch processes.
/// Every method returns the new limits to send. A slot is lent on only after its holder
/// confirmed that it gave it back, so the sum in use never exceeds the total.
pub struct Shares {
    total: usize,
    members: BTreeMap<ShareId, Member>,
    issued: u64,
    turn: u64,
}

impl Shares {
    pub fn new(total: NonZeroUsize) -> Self {
        Self {
            total: total.get(),
            members: BTreeMap::new(),
            issued: 0,
            turn: 0,
        }
    }

    /// Add a process. It starts with a limit of zero.
    pub fn join(&mut self) -> ShareId {
        self.issued += 1;
        let id = ShareId(self.issued);
        self.members.insert(id, Member::default());
        id
    }

    /// Remove an exited process and return its slots.
    pub fn leave(&mut self, id: ShareId) -> Vec<(ShareId, usize)> {
        self.members.remove(&id);
        self.divide()
    }

    pub fn set_total(&mut self, total: NonZeroUsize) -> Vec<(ShareId, usize)> {
        self.total = total.get();
        self.divide()
    }

    /// Running plus queued compute tasks of one process.
    pub fn set_demand(&mut self, id: ShareId, demand: usize) -> Vec<(ShareId, usize)> {
        if let Some(member) = self.members.get_mut(&id) {
            member.demand = demand;
        }
        self.divide()
    }

    /// The process now runs within `limit`, see [`super::Scheduler::wait_within_limit`].
    pub fn confirm(&mut self, id: ShareId, limit: usize) -> Vec<(ShareId, usize)> {
        if let Some(member) = self.members.get_mut(&id) {
            member.held = member.held.min(limit.max(member.limit));
        }
        self.divide()
    }

    /// Move the turn to processes without a slot. Call at intervals while some of them wait.
    pub fn rotate(&mut self) -> Vec<(ShareId, usize)> {
        self.turn += 1;
        for member in self.members.values_mut().filter(|m| m.limit > 0) {
            member.served = self.turn;
        }
        self.divide()
    }

    pub fn limit(&self, id: ShareId) -> Option<usize> {
        self.members.get(&id).map(|member| member.limit)
    }

    /// Slots that may be in use, including unconfirmed ones.
    pub fn held(&self) -> usize {
        self.members.values().map(|member| member.held).sum()
    }

    fn targets(&self) -> BTreeMap<ShareId, usize> {
        let mut order: Vec<_> = self.members.iter().map(|(&id, m)| (m.served, id)).collect();
        order.sort_unstable();
        let mut targets = BTreeMap::new();
        let mut left = self.total;
        loop {
            let before = left;
            for &(_, id) in &order {
                let target = targets.entry(id).or_insert(0);
                if left > 0 && *target < self.members[&id].demand {
                    *target += 1;
                    left -= 1;
                }
            }
            if left == before {
                return targets;
            }
        }
    }

    fn divide(&mut self) -> Vec<(ShareId, usize)> {
        let targets = self.targets();
        let mut free = self.total.saturating_sub(self.held());
        let mut changes = Vec::new();
        for (&id, member) in &mut self.members {
            let target = targets[&id];
            let limit = target.min(member.held + free);
            if limit == member.limit {
                continue;
            }
            free -= limit.saturating_sub(member.held);
            member.held = member.held.max(limit);
            member.limit = limit;
            changes.push((id, limit));
        }
        changes
    }
}
