use eoc_model::{AnimationEnd, AnimationNext, AnimationRestart, AnimationStart, SlideAnimation};

use super::{Cue, Error, Result, Timeline, Trigger, sample};

/// Later stamps win: the instant, then the step, then the time inside the step.
pub(super) type Stamp = (u64, usize, u64);

#[derive(Clone)]
pub(super) struct Group {
    pub(super) first: usize,
    pub(super) main: bool,
    /// The step that opens the same interactive sequence. A main step stands alone.
    pub(super) head: usize,
    pub(super) at_ms: Option<u64>,
    /// The next input of the sequence moves effects with an end to that end.
    pub(super) seek_ms: Option<u64>,
    /// The next click and the step it started.
    pub(super) click: Option<(u64, Option<usize>)>,
    pub(super) completed: bool,
}

pub(super) struct Phase {
    group: usize,
    at_ms: u64,
    /// Time since the effect began, or None once it was moved to its end.
    running: Option<u64>,
    cut_ms: Option<u64>,
    pub(super) hidden: Option<Stamp>,
}

impl Phase {
    pub(super) fn stamp(&self, local: Option<u64>) -> Stamp {
        let local = local.unwrap_or(u64::MAX);
        let at = self.at_ms.saturating_add(local);
        (self.cut_ms.map_or(at, |cut| at.min(cut)), self.group, local)
    }

    pub(super) fn progress(&self, item: &SlideAnimation, shift: u64) -> Option<(f64, bool)> {
        match self.running {
            Some(elapsed) => Some(sample::progress(item, elapsed.checked_sub(shift)?, false)),
            None => Some(sample::progress(item, 0, true)),
        }
    }
}

impl Group {
    pub(super) fn new(first: usize, head: usize, start: &AnimationStart) -> Self {
        Self {
            first,
            main: start.main(),
            head,
            at_ms: start.follows().then_some(0),
            seek_ms: None,
            click: None,
            completed: false,
        }
    }

    fn start(&mut self, at_ms: Option<u64>) {
        self.at_ms = at_ms;
        self.seek_ms = None;
        self.click = None;
        self.completed = false;
    }

    /// The instant an effect that would still run or wait is moved to its end.
    fn cut(&self, cue: &Cue, item: &SlideAnimation) -> Option<u64> {
        let click = self
            .click
            .filter(|_| item.stop_on_click)
            .map(|(at_ms, _)| at_ms);
        let seek = self
            .seek_ms
            .filter(|_| cue.span.is_some() || cue.offset.is_none());
        click.into_iter().chain(seek).min()
    }

    pub(super) fn phase(&self, cue: &Cue, item: &SlideAnimation, elapsed: u64) -> Option<Phase> {
        let at_ms = self.at_ms?;
        let mut phase = Phase {
            group: cue.group,
            at_ms,
            running: None,
            cut_ms: Some(at_ms),
            hidden: None,
        };
        if self.completed {
            if item.exit == AnimationEnd::HideOnClick {
                phase.hidden = Some((at_ms, cue.group, u64::MAX));
            }
            return Some(phase);
        }
        let local = elapsed.checked_sub(at_ms)?;
        let begun = cue.offset.and_then(|offset| local.checked_sub(offset));
        phase.cut_ms = self.cut(cue, item).filter(|&cut| elapsed >= cut);
        if phase.cut_ms.is_none() {
            phase.running = Some(begun?);
        }
        if item.exit == AnimationEnd::HideOnClick {
            phase.hidden = self
                .click
                .filter(|&(click, _)| elapsed >= click)
                .map(|(click, _)| (click, cue.group, u64::MAX));
        }
        Some(phase)
    }

    fn end(&self, cue: &Cue, item: &SlideAnimation) -> Result<Option<u64>> {
        let mut planned = self.at_ms;
        for part in [cue.offset, cue.span] {
            planned = planned
                .zip(part)
                .map(|(a, b)| a.checked_add(b).ok_or(Error::Limit))
                .transpose()?;
        }
        Ok(match (planned, self.cut(cue, item)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        })
    }
}

/// Evenly spaced repetitions of one event. The last one happened `ago_ms` before now.
pub(crate) struct Passes<'a> {
    pub event: Trigger<'a>,
    pub count: u64,
    pub ago_ms: u64,
    pub every_ms: u64,
}

fn answers(start: &AnimationStart, event: Trigger<'_>) -> bool {
    match (start, event) {
        (AnimationStart::Object(id), Trigger::Object(target)) => *id == target,
        (
            AnimationStart::Bookmark { media, name },
            Trigger::Bookmark {
                media: object,
                name: key,
            },
        ) => *media == object && name == key,
        _ => false,
    }
}

/// Interactive sequences, by ECMA-376 Part 1 §19.5.33 and §19.5.65.
impl Timeline {
    fn heads(&self, event: Trigger<'_>) -> Result<Vec<usize>> {
        let items = self.source.model().slide_animations(self.slide)?;
        let heads = self.groups.iter().enumerate().filter(|(index, group)| {
            group.head == *index && answers(&items[group.first].start, event)
        });
        Ok(heads.map(|(index, _)| index).collect())
    }

    /// When the started steps of a sequence have all ended, or `u64::MAX` when they never do.
    fn busy_until(&self, head: usize) -> Result<u64> {
        let items = self.source.model().slide_animations(self.slide)?;
        let mut last = 0;
        for (cue, item) in self.cues.iter().zip(items) {
            let group = &self.groups[cue.group];
            if group.head == head && group.at_ms.is_some() {
                last = last.max(group.end(cue, item)?.unwrap_or(u64::MAX));
            }
        }
        Ok(last)
    }

    /// The latest started step and the one after it.
    fn stand(&self, head: usize) -> (Option<usize>, Option<usize>) {
        let steps = (head..self.groups.len()).filter(|&index| self.groups[index].head == head);
        let (begun, waiting): (Vec<_>, Vec<_>) =
            steps.partition(|&index| self.groups[index].at_ms.is_some());
        (begun.last().copied(), waiting.first().copied())
    }

    fn rules(&self, head: usize) -> Result<(AnimationRestart, AnimationNext)> {
        let items = self.source.model().slide_animations(self.slide)?;
        Ok(items[self.groups[head].first].branch_rules())
    }

    fn open(&mut self, head: usize, at_ms: u64) {
        for group in self.groups.iter_mut().filter(|group| group.head == head) {
            group.start(None);
        }
        self.groups[head].start(Some(at_ms));
    }

    /// Applies one input to a sequence. True when it began from its first step.
    fn answer(&mut self, head: usize, at_ms: u64) -> Result<bool> {
        let (restart, next) = self.rules(head)?;
        let (Some(current), waiting) = self.stand(head) else {
            self.open(head, at_ms);
            return Ok(true);
        };
        let running = self.busy_until(head)? > at_ms;
        if waiting.is_none()
            && (restart == AnimationRestart::Always
                || restart == AnimationRestart::WhenNotActive && !running)
        {
            self.open(head, at_ms);
            return Ok(true);
        }
        if next == AnimationNext::Seek && running {
            self.groups[current].seek_ms.get_or_insert(at_ms);
        }
        if let Some(step) = waiting
            && (next != AnimationNext::Ignore || !running)
        {
            self.groups[step].start(Some(at_ms));
        }
        Ok(false)
    }

    /// The first instant at which another input changes a started sequence.
    fn ready_at(&self, head: usize, at_ms: u64) -> Result<u64> {
        let (restart, next) = self.rules(head)?;
        let (current, waiting) = self.stand(head);
        let sought = current.is_none_or(|step| self.groups[step].seek_ms.is_some());
        let busy = self.busy_until(head)?;
        Ok(match (waiting, restart) {
            (Some(_), _) if next != AnimationNext::Ignore => 0,
            (None, AnimationRestart::Always) => 0,
            (None, _) if next == AnimationNext::Seek && !sought && busy > at_ms => 0,
            (None, AnimationRestart::Never) => u64::MAX,
            _ => busy,
        })
    }

    /// Replays events that happened since the last look, however many there were.
    pub(crate) fn pass(&mut self, passes: &[Passes<'_>], now_ms: u64) -> Result<bool> {
        let floor = self.time;
        let mut answered = false;
        for pass in passes {
            let when = |later: u64| {
                let ago = pass
                    .every_ms
                    .saturating_mul(later)
                    .saturating_add(pass.ago_ms);
                now_ms.saturating_sub(ago).max(floor)
            };
            for head in self.heads(pass.event)? {
                answered = true;
                let mut left = pass.count;
                let mut opened = None;
                while let Some(later) = left.checked_sub(1) {
                    let at = when(later);
                    self.time = self.time.max(at);
                    let began = self.answer(head, at)?;
                    left = later;
                    if began && let Some(before) = opened.replace(left) {
                        // Every lap between two openings is alike, so skip whole ones.
                        let lap = before - left;
                        if left >= lap {
                            left %= lap;
                            let at = when(left);
                            self.time = self.time.max(at);
                            self.open(head, at);
                            opened = None;
                        }
                    }
                    let ready = self.ready_at(head, at)?;
                    let span = now_ms
                        .checked_sub(ready)
                        .and_then(|span| span.checked_sub(pass.ago_ms));
                    left = left.min(
                        span.map_or(0, |span| (span / pass.every_ms.max(1)).saturating_add(1)),
                    );
                }
            }
        }
        Ok(answered)
    }
}

impl Timeline {
    fn advance_to(&mut self, at_ms: u64) -> Result<()> {
        if at_ms < self.time {
            return Err(Error::InvalidTime);
        }
        self.time = at_ms;
        Ok(())
    }

    /// Applies one input. True when the page has effects waiting for it, even if the rules of
    /// their sequence leave them as they are.
    pub fn trigger(&mut self, event: Trigger<'_>, at_ms: u64) -> Result<bool> {
        self.advance_to(at_ms)?;
        if event != Trigger::Advance {
            let heads = self.heads(event)?;
            for &head in &heads {
                self.answer(head, at_ms)?;
            }
            return Ok(!heads.is_empty());
        }
        let items = self.source.model().slide_animations(self.slide)?;
        let started = self.groups.iter().position(|group| {
            group.at_ms.is_none() && items[group.first].start == AnimationStart::Click
        });
        let Some(started) = started else {
            return Ok(false);
        };
        self.groups[started].start(Some(at_ms));
        for (index, group) in self.groups.iter_mut().enumerate() {
            if index != started && group.at_ms.is_some() {
                if group.main {
                    group.seek_ms.get_or_insert(at_ms);
                }
                group.click.get_or_insert((at_ms, Some(started)));
            }
        }
        Ok(true)
    }

    /// Ends the effects that last until the next click when that click starts no step.
    pub fn release(&mut self, at_ms: u64) -> Result<bool> {
        self.advance_to(at_ms)?;
        let items = self.source.model().slide_animations(self.slide)?;
        let mut released = false;
        for (cue, item) in self.cues.iter().zip(items) {
            let group = &mut self.groups[cue.group];
            if (item.stop_on_click || item.exit == AnimationEnd::HideOnClick)
                && !group.completed
                && group.at_ms.is_some()
                && group.click.is_none()
            {
                group.click = Some((at_ms, None));
                released = true;
            }
        }
        Ok(released)
    }

    pub fn previous_step(&mut self, at_ms: u64) -> Result<bool> {
        self.advance_to(at_ms)?;
        let items = self.source.model().slide_animations(self.slide)?;
        let Some(last) = self
            .groups
            .iter()
            .rposition(|g| g.at_ms.is_some() && items[g.first].start == AnimationStart::Click)
        else {
            return Ok(false);
        };
        self.groups[last].start(None);
        for group in &mut self.groups {
            if group.click.is_some_and(|(_, step)| step == Some(last)) {
                group.click = None;
            }
        }
        Ok(true)
    }

    pub fn finish_main_sequence(&mut self) -> Result<()> {
        for group in self.groups.iter_mut().filter(|group| group.main) {
            group.at_ms.get_or_insert(self.time);
            group.completed = true;
        }
        Ok(())
    }

    /// The last scheduled main effect, excluding independent interactive sequences.
    pub fn main_end_ms(&self) -> Result<Option<u64>> {
        self.last_end(false, false)
    }

    /// Like `main_end_ms`, but effects that repeat without an end do not hold back a page turn.
    pub fn timed_end_ms(&self) -> Result<Option<u64>> {
        self.last_end(true, false)
    }

    /// Like `timed_end_ms` where nobody can click, so steps that wait for a click never run.
    pub fn unattended_end_ms(&self) -> Result<Option<u64>> {
        self.last_end(true, true)
    }

    fn last_end(&self, skip_endless: bool, skip_waiting: bool) -> Result<Option<u64>> {
        let items = self.source.model().slide_animations(self.slide)?;
        let mut last = 0;
        for (cue, item) in self.cues.iter().zip(items) {
            let group = &self.groups[cue.group];
            if !group.main || skip_waiting && group.at_ms.is_none() {
                continue;
            }
            if group.completed {
                last = last.max(self.time);
                continue;
            }
            match group.end(cue, item)? {
                Some(at) => last = last.max(at),
                None if skip_endless && group.at_ms.is_some() => {}
                None => return Ok(None),
            }
        }
        Ok(Some(last))
    }
}
