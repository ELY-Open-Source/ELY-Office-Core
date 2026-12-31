use std::collections::BTreeSet;

use eoc_model::MediaTrack;

use super::reel::Reel;
use super::{Failure, Player, Result, State};

/// Where a player stood, for rebuilding it after its device, window or process was replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Point {
    pub state: State,
    pub position_ms: u64,
    /// The first bookmark position that has not been counted in this cycle.
    pub pending_ms: u64,
    /// Bookmarks passed since playback started. A later pass is a replay.
    pub passed: Vec<usize>,
    pub cycle: u64,
    pub caption: Option<usize>,
    pub volume: u32,
    pub mute: bool,
    /// Pages this track still covers, counting the current one.
    pub pages_left: u32,
}

/// One for media that belongs to its own page only.
pub(super) fn pages(track: MediaTrack) -> u32 {
    match track {
        MediaTrack::Across(pages) => pages,
        MediaTrack::Slide | MediaTrack::Narration => 1,
    }
}

impl Reel {
    fn check(&self, point: &Point) -> std::result::Result<(), Failure> {
        let start = self.media.trim_start_ms;
        if !(start..=self.end_ms).contains(&point.position_ms)
            || !(start..=self.end_ms.saturating_add(1)).contains(&point.pending_ms)
        {
            return Err(Failure::InvalidTime);
        }
        if point.volume > 100_000 {
            return Err(Failure::InvalidVolume);
        }
        if point
            .passed
            .iter()
            .any(|&index| index >= self.media.bookmarks.len())
        {
            return Err(Failure::InvalidTime);
        }
        Ok(())
    }

    fn recall(&mut self, point: &Point, now_ms: u64) {
        self.state = match point.state {
            State::Playing | State::Failed(_) => State::Paused,
            state => state,
        };
        self.position_ms = point.position_ms;
        self.pending_ms = point.pending_ms;
        self.passed = point.passed.iter().copied().collect::<BTreeSet<_>>();
        self.cycle = point.cycle;
        self.media.volume = point.volume;
        self.media.mute = point.mute;
        self.last_ms = now_ms;
        self.renew();
    }
}

impl Player {
    /// A failed player keeps its position and counts as paused, so it does not restart itself.
    /// A player that only waits for its show counts as playing.
    pub fn point(&self) -> Point {
        let reel = &self.reel;
        Point {
            state: match reel.state {
                _ if self.held => State::Playing,
                State::Failed(_) => State::Paused,
                state => state,
            },
            position_ms: reel.position_ms,
            pending_ms: reel.pending_ms,
            passed: reel.passed.iter().copied().collect(),
            cycle: reel.cycle,
            caption: reel.media.selected_caption,
            volume: reel.media.volume,
            mute: reel.media.mute,
            pages_left: self.pages_left,
        }
    }

    /// Moves there silently and refuses frames of earlier requests. No bookmark is counted.
    /// A point that was playing stays paused until `Command::Play` or until its show resumes.
    pub fn recall(&mut self, point: &Point, now_ms: u64) -> Result<()> {
        self.reel.check(point).map_err(|code| self.error(code))?;
        if !(1..=pages(self.reel.media.track)).contains(&point.pages_left) {
            return Err(self.error(Failure::InvalidTime));
        }
        self.select_caption(point.caption)?;
        self.reel.recall(point, now_ms);
        self.pages_left = point.pages_left;
        self.held = point.state == State::Playing;
        Ok(())
    }
}
