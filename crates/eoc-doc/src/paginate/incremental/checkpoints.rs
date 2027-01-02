use super::super::{
    columns::{ClosedColumn, Fixed, Resume},
    review,
};
use super::{Layout, OutputPage, Pager, PaginationError, Result};
use eoc_model::{ObjectId, Section};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
pub(super) struct Checkpoint {
    next: usize,
    pub(super) tail: Option<super::Tail>,
    pub at: Resume,
    owner: Option<ObjectId>,
    first_line: (usize, usize),
    balance: Option<(usize, i64)>,
    active_columns: Vec<ClosedColumn>,
}

impl Checkpoint {
    pub(super) fn take(pager: &Pager<'_>, next: usize) -> Self {
        let from = pager
            .closed
            .partition_point(|c| c.page + 1 < pager.pages.len());
        Self {
            next,
            tail: None,
            at: pager.save_position(),
            owner: pager.owner,
            first_line: pager.first_line,
            balance: pager.balance,
            active_columns: pager.closed[from..].to_vec(),
        }
    }

    fn install(&self, pager: &mut Pager<'_>) -> Result<()> {
        if self.owner != pager.owner {
            let mut section = match self.owner {
                Some(id) => pager
                    .model
                    .paragraph_properties(id)?
                    .section
                    .as_deref()
                    .cloned()
                    .unwrap_or_default(),
                None => Section::default(),
            };
            review::reserve(&mut section, pager.comments, pager.options.review_view())?;
            pager.owner = self.owner;
            pager.section = section;
        }
        pager.balance = self.balance;
        pager.first_line = self.first_line;
        pager.restore_position(&self.at);
        let start = self.at.closed - self.active_columns.len();
        pager.closed[start..].clone_from_slice(&self.active_columns);
        Ok(())
    }

    fn compatible(&self, old: &Self) -> bool {
        if self.owner != old.owner
            || self.balance != old.balance
            || self.first_line != old.first_line
            || self.active_columns != old.active_columns
        {
            return false;
        }
        let mut at = old.at.clone();
        at.budget = self.at.budget;
        self.at == at
    }
}

pub(super) struct Frame {
    pub initial_owner: Option<ObjectId>,
    pub pages: Vec<OutputPage>,
    closed: Vec<ClosedColumn>,
    fixed: Vec<Fixed>,
    starts: BTreeMap<ObjectId, u32>,
    end: Checkpoint,
}

impl Frame {
    pub(super) fn new(pager: &Pager<'_>) -> Self {
        Self {
            initial_owner: pager.owner,
            pages: Vec::new(),
            closed: Vec::new(),
            fixed: Vec::new(),
            starts: BTreeMap::new(),
            end: Checkpoint::take(pager, 0),
        }
    }
    pub(super) fn store(&mut self, pager: &Pager<'_>, next: usize) {
        self.pages.clone_from(&pager.pages);
        self.closed.clone_from(&pager.closed);
        self.fixed.clone_from(&pager.fixed);
        self.starts.clone_from(&pager.starts);
        self.end = Checkpoint::take(pager, next);
    }

    pub(super) fn resume(&mut self, pager: &mut Pager<'_>) -> Result<usize> {
        if !self.pages.is_empty() {
            pager.pages = std::mem::take(&mut self.pages);
            pager.closed = std::mem::take(&mut self.closed);
            pager.fixed = std::mem::take(&mut self.fixed);
            pager.starts = std::mem::take(&mut self.starts);
            self.end.install(pager)?;
        }
        Ok(self.end.next)
    }

    fn prefix(&mut self, old: &Self, checkpoint: &Checkpoint, ids: &[ObjectId]) {
        let at = &checkpoint.at;
        self.pages = old.pages[..at.page].to_vec();
        self.closed = old.closed[..at.closed].to_vec();
        self.fixed = old.fixed[..at.fixed].to_vec();
        self.starts = ids[..checkpoint.next]
            .iter()
            .chain(old.initial_owner.iter())
            .filter_map(|id| old.starts.get(id).map(|&n| (*id, n)))
            .collect();
        self.end = checkpoint.clone();
    }
}

pub(super) struct Reuse {
    old: Frame,
    source: eoc_model::Snapshot,
    checkpoints: Vec<Checkpoint>,
    old_len: usize,
    new_tail: usize,
}

impl Reuse {
    pub(super) fn prepare(
        old: Layout,
        new: &mut Layout,
        changed: &BTreeSet<ObjectId>,
    ) -> Option<Self> {
        let before = &old.body.ids;
        let after = &new.body.ids;
        let unchanged = |(a, b): (&ObjectId, &ObjectId)| {
            a == b && !changed.contains(a) && old.body.labels.get(a) == new.body.labels.get(b)
        };
        let head = if old
            .frame
            .initial_owner
            .is_some_and(|id| changed.contains(&id))
        {
            0
        } else {
            before
                .iter()
                .zip(after)
                .take_while(|&pair| unchanged(pair))
                .count()
        };
        // A newly joined keep-with-next chain can pull the preceding group off the page.
        let count = old.checkpoints.partition_point(|item| item.next < head);
        if count > 0 {
            let checkpoint = &old.checkpoints[count - 1];
            new.frame.prefix(&old.frame, checkpoint, after);
            new.tail = checkpoint.tail.clone();
            new.checkpoints = old.checkpoints[..count].to_vec();
            new.progress.reused_prefix = (checkpoint.at.page - 1) as u32;
        }
        old.progress.total?;
        let tail = before
            .iter()
            .rev()
            .zip(after.iter().rev())
            .take_while(|&pair| unchanged(pair))
            .count();
        if tail == 0 {
            return None;
        }
        Some(Self {
            old: old.frame,
            source: old.shown.snapshot,
            checkpoints: old.checkpoints,
            old_len: before.len(),
            new_tail: after.len() - tail,
        })
    }

    pub(super) fn splice(&self, new: &mut Layout, pager: &mut Pager<'_>) -> Result<bool> {
        let now = new
            .checkpoints
            .last()
            .ok_or(PaginationError::InvalidGeometry)?;
        if now.next < self.new_tail || now.at.page < 2 || self.old.pages.len() <= now.at.page {
            return Ok(false);
        }
        let len = new.body.ids.len();
        let prior = self.old_len - (len - now.next);
        let Ok(index) = self.checkpoints.binary_search_by_key(&prior, |i| i.next) else {
            return Ok(false);
        };
        let old = &self.checkpoints[index];
        if old.tail.is_some() || !now.compatible(old) {
            return Ok(false);
        }
        if let Some(owner) = now.owner
            && self.source.model().paragraph_properties(owner)?.section
                != pager.model.paragraph_properties(owner)?.section
        {
            return Ok(false);
        }
        let open = now.at.page - 1;
        if pager.pages[open - 1] != self.old.pages[open - 1] {
            return Ok(false);
        }
        let mut boundary = self.old.pages[open].clone();
        old.at.cursor.restore(&mut boundary);
        if pager.pages[open] != boundary {
            return Ok(false);
        }
        let mut budget = now.at.budget;
        let copied = &self.old;
        let cost = old
            .at
            .budget
            .checked_sub(copied.end.at.budget)
            .ok_or(PaginationError::InvalidGeometry)?;
        if cost > budget {
            return Ok(false);
        }
        budget -= cost;
        let adjust = |record: &Checkpoint| -> Result<Checkpoint> {
            let mut moved = record.clone();
            moved.next = len - (self.old_len - record.next);
            let adjusted_budget = |remaining: usize| {
                budget
                    .checked_add(
                        remaining
                            .checked_sub(copied.end.at.budget)
                            .ok_or(PaginationError::InvalidGeometry)?,
                    )
                    .ok_or(PaginationError::ResourceLimit)
            };
            moved.at.budget = adjusted_budget(record.at.budget)?;
            if let Some(tail) = moved.tail.as_mut() {
                tail.start = len - (self.old_len - tail.start);
                tail.at.budget = adjusted_budget(tail.at.budget)?;
            }
            Ok(moved)
        };
        pager.pages.truncate(open);
        pager.pages.extend_from_slice(&copied.pages[open..]);
        pager.fixed.extend_from_slice(&copied.fixed[old.at.fixed..]);
        pager
            .closed
            .extend_from_slice(&copied.closed[old.at.closed..]);
        for id in &new.body.ids[now.next..] {
            if let Some(&start) = copied.starts.get(id) {
                pager.starts.insert(*id, start);
            }
        }
        for checkpoint in &self.checkpoints[index + 1..] {
            new.checkpoints.push(adjust(checkpoint)?);
        }
        adjust(&copied.end)?.install(pager)?;
        new.progress.reused_suffix = (copied.pages.len() - open - 1) as u32;
        Ok(true)
    }
}
