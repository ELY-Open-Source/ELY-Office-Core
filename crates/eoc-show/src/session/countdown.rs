use super::*;
use eoc_model::{TimerEnding, TimerSound, TimerSpot};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timer {
    pub remaining_ms: u64,
    pub running: bool,
    pub spot: TimerSpot,
    pub at: Option<[f32; 2]>,
    pub ahead: bool,
    pub ending: TimerEnding,
    /// Show time since the countdown reached zero.
    pub finished_ms: Option<u64>,
}

/// A sound owed once to the room when a countdown reaches zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bell {
    pub slide: SlideId,
    pub sound: TimerSound,
}

#[derive(Default)]
pub(super) struct Clock {
    pub spent: u64,
    pub started: Option<u64>,
    pub rung: bool,
}

impl Clock {
    pub fn spent(&self, elapsed: u64) -> u64 {
        self.spent.saturating_add(
            self.started
                .map_or(0, |start| elapsed.saturating_sub(start)),
        )
    }

    pub fn finished(&self, elapsed: u64, settings: Countdown) -> bool {
        self.spent(elapsed) >= settings.seconds * 1000
    }

    pub fn toggle(&mut self, elapsed: u64, settings: Countdown) {
        if self.finished(elapsed, settings) {
            *self = Self {
                started: Some(elapsed),
                ..Self::default()
            };
        } else if self.started.is_some() {
            self.spent = self.spent(elapsed);
            self.started = None;
        } else {
            self.started = Some(elapsed);
        }
    }
}

impl Playback {
    pub(super) fn countdown(&self, slide: SlideId) -> Result<Option<Timer>> {
        let Some(timer) = self.model().slide_settings(slide)?.timer else {
            return Ok(None);
        };
        let total = timer.seconds * 1000;
        let clock = self.clocks.get(&timer.id);
        let spent = clock.map_or(0, |c| c.spent(self.elapsed));
        let remaining_ms = total.saturating_sub(spent);
        Ok(Some(Timer {
            remaining_ms,
            running: !self.paused && remaining_ms > 0 && clock.is_some_and(|c| c.started.is_some()),
            spot: timer.spot,
            at: timer.at,
            ahead: self.focus.get(&slide).copied().unwrap_or(timer.ahead),
            ending: timer.ending,
            finished_ms: spent.checked_sub(total),
        }))
    }

    pub(super) fn collect_bells(&mut self) -> Result<Vec<Bell>> {
        let mut bells = Vec::new();
        if self.clocks.values().all(|clock| clock.rung) {
            return Ok(bells);
        }
        let model = self.snapshot.model();
        for &slide in model.slides() {
            let Some(timer) = model.slide_settings(slide)?.timer else {
                continue;
            };
            let Some(clock) = self.clocks.get_mut(&timer.id) else {
                continue;
            };
            if clock.rung || !clock.finished(self.elapsed, timer) {
                continue;
            }
            clock.rung = true;
            if timer.sound != TimerSound::None {
                bells.push(Bell {
                    slide,
                    sound: timer.sound,
                });
            }
        }
        Ok(bells)
    }
}

impl Show {
    /// Each finished countdown is returned once. Losing the outputs or restoring drops overdue ones.
    pub fn ring(&mut self) -> Result<Vec<Bell>> {
        self.live.as_mut().ok_or(Error::Exited)?.collect_bells()
    }
}
