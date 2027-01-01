//! Applies the media calls of the time tree to the tracks at the moment each was made.
use eoc_model::MediaCall;

use super::tracks::{Tracks, Turn, refused};
use super::*;
use crate::session;

/// Where a clip begins once the host has opened it, as the calls made since then left it.
pub(super) struct Waiting {
    /// From the trimmed start.
    from_ms: u64,
    /// When it began to play, or none while it is paused.
    since: Option<u64>,
    /// When the host was asked to open it. Time spent on opening skips nothing.
    asked_ms: u64,
    rewind: bool,
}

impl Waiting {
    fn new(from_ms: u64, at: u64, asked_ms: u64, rewind: bool) -> Self {
        Self {
            from_ms,
            since: Some(at),
            asked_ms,
            rewind,
        }
    }

    fn pause(&mut self, at: u64) {
        if let Some(since) = self.since.take() {
            self.from_ms = self.from_ms.saturating_add(at.saturating_sub(since));
        }
    }

    fn plays(&self) -> bool {
        self.since.is_some()
    }
}

/// One call with the instant on the host clock at which it was due.
pub(super) struct Made {
    pub object: ObjectId,
    pub call: MediaCall,
    pub rewind: bool,
    pub at_ms: u64,
}

impl Player {
    /// Starts a new player where the calls put it, as if it had been there when they were made.
    pub(super) fn begin(&mut self, waiting: &Waiting, paused: bool, now_ms: u64) -> Result<Status> {
        let late = waiting
            .since
            .filter(|_| !paused)
            .map_or(0, |since| waiting.asked_ms.saturating_sub(since));
        let from = now_ms.saturating_sub(late);
        self.place(waiting, from)?;
        if paused || !waiting.plays() {
            let status = self.command(Command::Tick, now_ms)?;
            self.held = paused && waiting.plays();
            return Ok(status);
        }
        let first = self.command(Command::Play, from)?;
        let mut status = self.command(Command::Tick, now_ms)?;
        status.crossings.splice(0..0, first.crossings);
        Ok(status)
    }

    fn place(&mut self, waiting: &Waiting, now_ms: u64) -> Result<()> {
        self.reel.media.rewind |= waiting.rewind;
        if waiting.from_ms == 0 && waiting.plays() {
            return Ok(());
        }
        let start = self.reel.media.trim_start_ms;
        let length = self.reel.end_ms - start;
        let from = if self.reel.media.loop_playback {
            waiting.from_ms % length
        } else {
            waiting.from_ms.min(length - 1)
        };
        self.command(Command::Seek(start + from), now_ms).map(drop)
    }
}

impl Tracks {
    pub(super) fn make(
        &mut self,
        made: &Made,
        now_ms: u64,
        turn: &mut Turn,
    ) -> session::Result<()> {
        let id = made.object;
        let failed =
            |player: &Player| matches!(player.reel.state(), State::Failed(_)) && !player.held;
        match self.entries.get(&id) {
            Some(player) if !failed(player) => self.steer(made, now_ms, turn),
            _ => {
                self.expect(made, now_ms, turn);
                Ok(())
            }
        }
    }

    fn steer(&mut self, made: &Made, now_ms: u64, turn: &mut Turn) -> session::Result<()> {
        let id = made.object;
        let Some(player) = self.entries.get(&id) else {
            return Ok(());
        };
        let running = player.running();
        // A bookmark is noticed only after the track has run past it.
        let at = made.at_ms.max(player.reel.last_ms).min(now_ms);
        let past = at.saturating_sub(made.at_ms);
        let command = match made.call {
            // Sound that came along from an earlier page is not started a second time.
            MediaCall::PlayFrom(_) if running && player.carried => return Ok(()),
            MediaCall::PlayFrom(_) | MediaCall::Stop => {
                if let Some(player) = self.entries.remove(&id) {
                    turn.stop(id, player, at)?;
                }
                self.expect(made, now_ms, turn);
                return Ok(());
            }
            MediaCall::Play if running => return Ok(()),
            MediaCall::Pause if !running => return Ok(()),
            MediaCall::Pause => Command::Pause,
            MediaCall::Toggle if running => Command::Pause,
            MediaCall::Play | MediaCall::Toggle => Command::Play,
        };
        let status = self
            .command(id, command, at)
            .map_err(|fault| refused(fault.reason))?;
        if command == Command::Pause
            && let Some(player) = self.entries.get_mut(&id)
        {
            player.reel.draw_back(past);
        }
        turn.pass(id, status);
        Ok(())
    }

    /// Notes a call for a clip that has no player, and asks the host to open it if it plays.
    fn expect(&mut self, made: &Made, now_ms: u64, turn: &mut Turn) {
        let id = made.object;
        let fresh = |from| Waiting::new(from, made.at_ms, now_ms, made.rewind);
        let begins = match (made.call, self.waiting.get_mut(&id)) {
            (MediaCall::PlayFrom(from), _) => fresh(from),
            (MediaCall::Play | MediaCall::Toggle, None) => fresh(0),
            (MediaCall::Stop, _) => {
                self.waiting.remove(&id);
                turn.start.retain(|item| *item != id);
                return;
            }
            (MediaCall::Pause, Some(waiting)) => return waiting.pause(made.at_ms),
            (MediaCall::Toggle, Some(waiting)) if waiting.plays() => {
                return waiting.pause(made.at_ms);
            }
            (MediaCall::Play | MediaCall::Toggle, Some(waiting)) => {
                waiting.since.get_or_insert(made.at_ms);
                return;
            }
            (MediaCall::Pause, None) => return,
        };
        self.waiting.insert(id, begins);
        if !turn.start.contains(&id) {
            turn.start.push(id);
        }
    }
}
