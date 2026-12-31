use std::sync::Arc;

use super::{Failure, Player, Result, State};

/// Where a player stood, for rebuilding it after its device, window or process was replaced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub state: State,
    pub position_ms: u64,
    pub cycle: u64,
    pub caption: Option<usize>,
}

impl Player {
    /// A failed player keeps its position and counts as paused, so it does not restart itself.
    pub fn point(&self) -> Point {
        Point {
            state: match self.state {
                State::Failed(_) => State::Paused,
                state => state,
            },
            position_ms: self.position_ms,
            cycle: self.cycle,
            caption: self.media.selected_caption,
        }
    }

    /// Moves there silently and refuses frames of earlier requests. No bookmark is counted.
    /// A point that was playing becomes paused until the host sends `Command::Play`.
    pub fn recall(&mut self, point: Point, now_ms: u64) -> Result<()> {
        if !(self.media.trim_start_ms..=self.end_ms).contains(&point.position_ms) {
            return Err(self.error(Failure::InvalidTime));
        }
        self.select_caption(point.caption)?;
        self.state = match point.state {
            State::Playing | State::Failed(_) => State::Paused,
            state => state,
        };
        self.position_ms = point.position_ms;
        self.cycle = point.cycle;
        self.last_ms = now_ms;
        self.request = Arc::new(());
        Ok(())
    }
}
