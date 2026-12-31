use super::{AnimationStart, Result, SlideAnimation};
use crate::ModelError;

/// One effect placed on the clock of the click step that contains it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimationCue {
    pub step: usize,
    /// The begin of the parallel block. None waits for an effect that does not end by itself.
    pub block_ms: Option<u64>,
    pub offset_ms: u64,
    /// None plays until it is stopped.
    pub span_ms: Option<u64>,
}

impl AnimationCue {
    pub fn begin_ms(&self) -> Option<u64> {
        self.block_ms.map(|at| at.saturating_add(self.offset_ms))
    }

    pub fn end_ms(&self) -> Option<u64> {
        self.begin_ms()
            .zip(self.span_ms)
            .map(|(at, span)| at.saturating_add(span))
    }
}

/// Turns start modes into begin times. Effects are placed in list order.
#[derive(Clone, Debug, Default)]
pub struct AnimationClock {
    previous: Option<AnimationCue>,
    settled: u64,
}

impl AnimationClock {
    pub fn previous(&self) -> Option<&AnimationCue> {
        self.previous.as_ref()
    }

    /// The last end in the current step among the effects that end by themselves.
    pub fn settled_ms(&self) -> u64 {
        self.settled
    }

    pub fn place(&mut self, item: &SlideAnimation, units: usize) -> Result<AnimationCue> {
        let delay = u64::from(item.delay_ms);
        let (step, block_ms, offset) = match &self.previous {
            Some(last) if item.start.follows() => match item.start {
                AnimationStart::AfterPrevious => (last.step, last.end_ms(), 0),
                AnimationStart::WithBlock => (last.step, last.block_ms, 0),
                _ => (last.step, last.block_ms, last.offset_ms),
            },
            last => {
                self.settled = 0;
                (last.map_or(0, |cue| cue.step + 1), Some(0), 0)
            }
        };
        let cue = AnimationCue {
            step,
            block_ms,
            offset_ms: offset.checked_add(delay).ok_or(ModelError::ResourceLimit)?,
            span_ms: item.span_ms(units)?,
        };
        if [cue.begin_ms(), cue.end_ms()].contains(&Some(u64::MAX)) {
            return Err(ModelError::ResourceLimit);
        }
        self.settled = self.settled.max(cue.end_ms().unwrap_or(0));
        self.previous = Some(cue);
        Ok(cue)
    }
}

impl AnimationStart {
    pub fn follows(&self) -> bool {
        matches!(
            self,
            Self::WithPrevious | Self::WithBlock | Self::AfterPrevious
        )
    }

    /// Main steps take ordinary clicks. The others belong to interactive sequences.
    pub fn main(&self) -> bool {
        !matches!(self, Self::Object(_) | Self::Bookmark { .. })
    }
}

impl SlideAnimation {
    /// The repeat count and the repeat duration both limit the same effect.
    pub fn active_ms(&self) -> Option<u64> {
        let factor = if self.auto_reverse { 2. } else { 1. };
        let counted = self
            .repeat
            .map(|n| (f64::from(self.duration_ms) * factor * n).ceil() as u64);
        match (counted, self.repeat_for_ms.map(u64::from)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The active time including the offsets between separately animated units.
    pub fn span_ms(&self, units: usize) -> Result<Option<u64>> {
        let steps = u64::from(self.interval_ms)
            .checked_mul(units.saturating_sub(1) as u64)
            .ok_or(ModelError::ResourceLimit)?;
        self.active_ms()
            .map(|active| active.checked_add(steps).ok_or(ModelError::ResourceLimit))
            .transpose()
    }
}
