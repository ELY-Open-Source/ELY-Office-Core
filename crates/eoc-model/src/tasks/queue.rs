use std::collections::BTreeMap;
use std::time::Instant;

use super::{Queue, TaskId};
use crate::DocumentId;

const CLASSES: usize = Queue::Background as usize + 1;
/// Dispatches that may pass over a waiting class before it gets one turn.
const PATIENCE: u32 = 8;

type Group = Option<DocumentId>;
type Key = (bool, Option<Instant>, u64, u64);

#[derive(Clone, Copy, Debug)]
pub(super) struct Rank {
    pub queue: Queue,
    pub document: Group,
    pub deadline: Option<Instant>,
    pub sequence: u64,
    /// Zero for a task that has not started, otherwise the waiting thread.
    pub ticket: u64,
}

impl Rank {
    fn key(&self) -> Key {
        (
            self.deadline.is_none(),
            self.deadline,
            self.sequence,
            self.ticket,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    Start(TaskId),
    Resume { ticket: u64, task: Option<TaskId> },
}

#[derive(Default)]
pub(super) struct Waiting {
    classes: [BTreeMap<Group, BTreeMap<Key, Entry>>; CLASSES],
    passed: [u32; CLASSES],
    served: BTreeMap<Group, u64>,
    turn: u64,
    rushed: bool,
}

impl Waiting {
    pub fn push(&mut self, rank: Rank, entry: Entry) {
        let class = rank.queue as usize;
        if self.classes[class].is_empty() {
            self.passed[class] = 0;
        }
        self.served.entry(rank.document).or_insert(self.turn);
        self.classes[class]
            .entry(rank.document)
            .or_default()
            .insert(rank.key(), entry);
    }

    pub fn remove(&mut self, rank: Rank) -> Option<Entry> {
        self.take(rank.queue as usize, rank.document, rank.key())
    }

    fn take(&mut self, class: usize, group: Group, key: Key) -> Option<Entry> {
        let waiting = self.classes[class].get_mut(&group)?;
        let entry = waiting.remove(&key);
        if waiting.is_empty() {
            self.classes[class].remove(&group);
        }
        entry
    }

    pub fn is_empty(&self) -> bool {
        self.classes.iter().all(BTreeMap::is_empty)
    }

    pub fn len(&self) -> usize {
        self.classes
            .iter()
            .flat_map(BTreeMap::values)
            .map(BTreeMap::len)
            .sum()
    }

    pub fn urgent(&self) -> Option<Queue> {
        Queue::ALL
            .into_iter()
            .find(|&p| !self.classes[p as usize].is_empty())
    }

    pub fn rival(&self, queue: Queue, document: Group) -> bool {
        self.classes[queue as usize]
            .keys()
            .any(|&group| group != document)
    }

    pub fn forget(&mut self, document: DocumentId) {
        self.served.remove(&Some(document));
    }

    fn due(&self, class: usize, now: Instant) -> Option<(Group, Key)> {
        self.classes[class]
            .iter()
            .filter_map(|(&group, waiting)| Some((group, *waiting.first_key_value()?.0)))
            .filter(|(_, key)| key.1.is_some_and(|deadline| deadline <= now))
            .min_by_key(|&(_, key)| key)
    }

    fn rotation(&self, class: usize) -> Option<(Group, Key)> {
        self.classes[class]
            .iter()
            .filter_map(|(&group, waiting)| Some((group, *waiting.first_key_value()?.0)))
            .min_by_key(|(group, key)| (self.served.get(group).copied(), key.2))
    }

    pub fn pop(&mut self, now: Instant) -> Option<Entry> {
        let top = self.urgent()? as usize;
        let class = (top + 1..CLASSES)
            .find(|&i| {
                !self.classes[i].is_empty()
                    && (self.passed[i] >= PATIENCE
                        || self.passed[i] > 0 && self.due(i, now).is_some())
            })
            .unwrap_or(top);
        // An overdue document may jump the rotation once, never twice in a row.
        let due = if self.rushed {
            None
        } else {
            self.due(class, now)
        };
        self.rushed = due.is_some();
        let (group, key) = due.or_else(|| self.rotation(class))?;
        let entry = self.take(class, group, key)?;
        self.turn += 1;
        self.served.insert(group, self.turn);
        for (i, waiting) in self.classes.iter().enumerate() {
            if i != class && !waiting.is_empty() {
                self.passed[i] = self.passed[i].saturating_add(1);
            }
        }
        self.passed[class] = 0;
        Some(entry)
    }
}
