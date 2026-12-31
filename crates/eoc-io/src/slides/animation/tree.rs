//! Nested serial and parallel containers of PresentationML and SMIL, resolved to click steps.
use std::ops::Range;

use eoc_model::{AnimationClock, AnimationCue};

use super::common::check;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Click,
    With,
    After,
}

/// One begin condition with its offset in milliseconds.
pub(crate) enum Begin<'a> {
    Offset(u64),
    Waiting,
    /// The main sequence itself begins, which takes no click.
    Entry(u64),
    Input(Start, u64),
    WithNode(&'a str, u64),
    AfterNode(&'a str, u64),
}

pub(crate) struct Level<'a> {
    pub at: usize,
    pub begin: Vec<Begin<'a>>,
    /// The preceding sibling when the parent plays its children one after another.
    pub after: Option<Range<usize>>,
}

/// The containers from one effect outwards to its click step.
pub(crate) struct Position<'a> {
    pub role: Role,
    /// Where the interactive sequence around it stands in the file.
    pub branch: Option<usize>,
    /// How that sequence, or an input of the effect's own, restarts and advances.
    pub rules: Option<(Restart, Next)>,
    pub sequence: Vec<Begin<'a>>,
    pub levels: Vec<Level<'a>>,
}

struct Mark<'a> {
    key: Option<&'a str>,
    at: usize,
    cue: AnimationCue,
}

pub(crate) struct Slot {
    step: usize,
    skew: i128,
    first: bool,
    branch: Option<(usize, Start)>,
}

#[derive(Default)]
pub(crate) struct Schedule<'a> {
    clock: AnimationClock,
    step: Option<usize>,
    /// Stored block begins are a cache. This maps them to the evaluated ones.
    skew: i128,
    stepped: bool,
    broken: Option<usize>,
    /// The interactive sequence read last, with the start of its first step.
    branch: Option<(usize, Start)>,
    lost: Option<usize>,
    marks: Vec<Mark<'a>>,
}

#[derive(Clone, Copy)]
enum Base {
    Stored(Option<u64>),
    Begun(Option<u64>),
    Ended(Option<u64>),
}

fn add(a: u64, b: u64) -> Result<u64> {
    a.checked_add(b).ok_or(Error::Limit)
}

fn delay(ms: u64) -> Result<u32> {
    u32::try_from(ms).map_err(|_| Error::Limit)
}

fn difference(ms: i128) -> Result<u64> {
    u64::try_from(ms).map_err(|_| Error::Unrepresentable)
}

impl Position<'_> {
    pub(crate) fn step(&self) -> Result<usize> {
        Ok(self.levels.last().ok_or(Error::Unrepresentable)?.at)
    }

    /// The offset the effect itself adds to its innermost container.
    pub(crate) fn offset(&self) -> Result<u64> {
        let effect = self.levels.first().ok_or(Error::Unrepresentable)?;
        match effect.begin.as_slice() {
            [] => Ok(0),
            [
                Begin::Offset(ms)
                | Begin::Input(_, ms)
                | Begin::WithNode(_, ms)
                | Begin::AfterNode(_, ms),
            ] => Ok(*ms),
            _ if self.levels.len() == 1 => Ok(0),
            _ => Err(Error::Unrepresentable),
        }
    }

    fn head(&self) -> Result<(Start, u64)> {
        let step = self.levels.last().ok_or(Error::Unrepresentable)?;
        let mut input = None;
        let mut entry = false;
        let mut waiting = false;
        let mut base = 0;
        for begin in self.sequence.iter().chain(&step.begin) {
            match begin {
                Begin::Waiting => waiting = true,
                Begin::Offset(ms) => base = add(base, *ms)?,
                Begin::Entry(ms) => {
                    entry = true;
                    base = add(base, *ms)?;
                }
                Begin::Input(start, ms) => {
                    check(input.is_none_or(|old| old == start))?;
                    input = Some(start);
                    base = add(base, *ms)?;
                }
                Begin::WithNode(..) | Begin::AfterNode(..) => return Err(Error::Unrepresentable),
            }
        }
        check(input.is_some() || self.branch.is_none())?;
        let automatic = entry || !waiting && self.role != Role::Click;
        let start = match input {
            Some(start) => start.clone(),
            None if !automatic => Start::Click,
            None if self.role == Role::After => Start::AfterPrevious,
            None => Start::WithPrevious,
        };
        Ok((start, base))
    }
}

impl<'a> Schedule<'a> {
    fn open(&self, position: &Position<'_>, event: &mut EffectNode) -> Result<Slot> {
        let mut slot = Slot {
            step: 0,
            skew: 0,
            first: true,
            branch: None,
        };
        if event.start.main() {
            return Ok(slot);
        }
        let later = match (&self.branch, position.branch) {
            (Some((at, start)), Some(branch)) if *at == branch => {
                // A later step that needs no further input would run by itself.
                let step = position.levels.last().ok_or(Error::Unrepresentable)?;
                check(
                    *start == event.start
                        && step
                            .begin
                            .iter()
                            .any(|begin| matches!(begin, Begin::Waiting | Begin::Input(..))),
                )?;
                true
            }
            _ => false,
        };
        let (restart, next) = position.rules.ok_or(Error::Unrepresentable)?;
        check(!later || next != Next::Ignore)?;
        event.branch = if later {
            Branch::Continued
        } else {
            event.start.branch(restart, next)
        };
        slot.branch = position.branch.map(|at| (at, event.start.clone()));
        Ok(slot)
    }

    fn mark(&self, key: &str) -> Result<&AnimationCue> {
        self.marks
            .iter()
            .rfind(|mark| mark.key == Some(key))
            .map(|mark| &mark.cue)
            .ok_or(Error::Unrepresentable)
    }

    fn ended(&self, range: &Range<usize>) -> Result<Option<u64>> {
        let mut last = Some(0);
        let mut found = false;
        for mark in self.marks.iter().filter(|mark| range.contains(&mark.at)) {
            found = true;
            last = last.zip(mark.cue.end_ms()).map(|(a, b)| a.max(b));
        }
        check(found)?;
        Ok(last)
    }

    fn enter(&self, base: Base, level: &Level<'_>) -> Result<Base> {
        check(level.begin.len() <= 1)?;
        let base = match &level.after {
            Some(range) => Base::Ended(self.ended(range)?),
            None => base,
        };
        let shift = |at: Option<u64>, ms: u64| at.map(|at| add(at, ms)).transpose();
        Ok(match level.begin.first() {
            None => base,
            Some(Begin::Offset(ms)) => match base {
                Base::Stored(at) => Base::Stored(shift(at, *ms)?),
                Base::Begun(at) => Base::Begun(shift(at, *ms)?),
                Base::Ended(at) => Base::Ended(shift(at, *ms)?),
            },
            Some(Begin::Waiting) => Base::Stored(None),
            Some(Begin::WithNode(key, ms)) => Base::Begun(shift(self.mark(key)?.begin_ms(), *ms)?),
            Some(Begin::AfterNode(key, ms)) => Base::Ended(shift(self.mark(key)?.end_ms(), *ms)?),
            Some(Begin::Entry(_) | Begin::Input(..)) => return Err(Error::Unrepresentable),
        })
    }

    /// Sets the start mode and delay that reproduce the stored begin of the effect.
    pub(crate) fn lower(&self, position: &Position<'_>, event: &mut EffectNode) -> Result<Slot> {
        let (effect, outer) = position
            .levels
            .split_first()
            .ok_or(Error::Unrepresentable)?;
        let own = position.offset()?;
        check(position.branch.is_none() || self.lost != position.branch)?;
        if let [Begin::Input(start, _)] = effect.begin.as_slice() {
            event.start = start.clone();
            event.delay_ms = delay(own)?;
            let slot = self.open(position, event)?;
            return Ok(Slot {
                step: effect.at,
                ..slot
            });
        }
        let step = position.step()?;
        check(self.broken != Some(step))?;
        let (start, origin) = position.head()?;
        let mut base = Base::Stored(Some(origin));
        if let Some((_, inner)) = outer.split_last() {
            for level in inner.iter().rev() {
                base = self.enter(base, level)?;
            }
            base = match effect.begin.first() {
                Some(Begin::WithNode(key, _)) => Base::Begun(self.mark(key)?.begin_ms()),
                Some(Begin::AfterNode(key, _)) => Base::Ended(self.mark(key)?.end_ms()),
                _ => match &effect.after {
                    Some(range) => Base::Ended(self.ended(range)?),
                    None => base,
                },
            };
        }
        if self.step != Some(step) {
            let Base::Stored(Some(at)) = base else {
                return Err(Error::Unrepresentable);
            };
            check(!start.follows() || self.clock.previous().is_none())?;
            event.start = start;
            let own = if outer.is_empty() { 0 } else { own };
            event.delay_ms = delay(add(at, own)?)?;
            let slot = self.open(position, event)?;
            return Ok(Slot { step, ..slot });
        }
        let last = self.clock.previous().ok_or(Error::Unrepresentable)?;
        let mut skew = self.skew;
        let parallel = |at: Option<u64>| {
            let offset = match (at, last.block_ms) {
                (Some(at), Some(block)) => add(at, own)?
                    .checked_sub(block)
                    .ok_or(Error::Unrepresentable)?,
                (None, None) => own,
                _ => return Err(Error::Unrepresentable),
            };
            Ok(match offset.checked_sub(last.offset_ms) {
                Some(rest) => (Start::WithPrevious, rest),
                None => (Start::WithBlock, offset),
            })
        };
        let (start, ms) = match (position.role, base, last.end_ms()) {
            (Role::After, Base::Stored(Some(at)), Some(end)) => {
                let now = i128::from(at) - skew;
                let end_at = i128::from(end);
                let block = if now == end_at || now > end_at && !self.stepped {
                    difference(now)?
                } else {
                    // Another application may count text units or a 1 ms step differently.
                    let block = if self.stepped {
                        self.clock.settled_ms().max(end)
                    } else {
                        end
                    };
                    skew = i128::from(at) - i128::from(block);
                    block
                };
                (Start::AfterPrevious, add(block - end, own)?)
            }
            (_, Base::Ended(Some(at)), Some(end)) if at >= end => {
                (Start::AfterPrevious, add(at - end, own)?)
            }
            (Role::After, Base::Stored(None) | Base::Ended(None), None) => {
                (Start::AfterPrevious, own)
            }
            (_, Base::Stored(Some(at)), _) => parallel(Some(difference(i128::from(at) - skew)?))?,
            (_, Base::Stored(None), _) => parallel(None)?,
            (_, Base::Begun(at) | Base::Ended(at), _) => parallel(at)?,
        };
        event.start = start;
        event.delay_ms = delay(ms)?;
        Ok(Slot {
            step,
            skew,
            first: false,
            branch: None,
        })
    }

    pub(crate) fn place(
        &mut self,
        slot: Slot,
        key: Option<&'a str>,
        at: usize,
        model: &Model,
        event: &EffectNode,
    ) -> Result<()> {
        if slot.first {
            self.marks.clear();
            self.stepped = false;
            self.branch = slot.branch;
        }
        self.step = Some(slot.step);
        self.skew = slot.skew;
        self.stepped |= event.interval_ms > 0;
        let cue = common::timed(self.clock.place(event, model.animation_units(event)?))?;
        self.marks.push(Mark { key, at, cue });
        Ok(())
    }

    /// Later effects of the same step or sequence depend on one that cannot be read.
    pub(crate) fn fail(&mut self, step: Option<usize>, sequence: Option<usize>) {
        self.broken = step;
        self.lost = sequence;
    }
}

/// A parallel block, its begin inside the step, and each effect with its offset in the block.
pub(crate) type Block<'a> = (Option<u64>, Vec<(&'a EffectNode, u64)>);

pub(crate) fn blocks<'a>(model: &Model, group: &'a [EffectNode]) -> Result<Vec<Block<'a>>> {
    let mut clock = AnimationClock::default();
    let mut result: Vec<Block<'a>> = Vec::new();
    for item in group {
        let cue = common::timed(clock.place(item, model.animation_units(item)?))?;
        if let Some((_, block)) = result
            .last_mut()
            .filter(|_| item.start != Start::AfterPrevious)
        {
            block.push((item, cue.offset_ms));
        } else {
            result.push((cue.block_ms, vec![(item, cue.offset_ms)]));
        }
    }
    Ok(result)
}

/// The order files can hold: main steps first, then interactive sequences.
pub(crate) fn ordered(model: &Model, effects: &[EffectNode]) -> Result<Vec<EffectNode>> {
    let groups = common::steps(effects);
    let (main, branches): (Vec<_>, Vec<_>) =
        groups.into_iter().partition(|group| group[0].start.main());
    let mut result = [main, branches].concat().concat();
    let mut clock = AnimationClock::default();
    for item in &mut result {
        if item.start == Start::WithBlock {
            let offset = clock.previous().map_or(0, |last| last.offset_ms);
            if let Some(rest) = u64::from(item.delay_ms).checked_sub(offset) {
                item.start = Start::WithPrevious;
                item.delay_ms = delay(rest)?;
            }
        }
        common::timed(clock.place(item, model.animation_units(item)?))?;
    }
    Ok(result)
}
