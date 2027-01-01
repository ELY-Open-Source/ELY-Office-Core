use std::collections::BTreeSet;
use std::sync::Arc;

use eoc_model::SlideMedia;

use super::{Command, Crossing, Failure, Feedback, Request, State, Status};

type Result<T> = std::result::Result<T, Failure>;

/// One media instance on the host clock, independent of the object that owns it.
pub(super) struct Reel {
    pub media: SlideMedia,
    pub data: Arc<[u8]>,
    pub(super) request: Arc<()>,
    /// Where output of the current request begins.
    pub(super) started_ms: u64,
    pub(super) end_ms: u64,
    pub(super) last_ms: u64,
    pub(super) position_ms: u64,
    /// The first bookmark position that has not been counted in this cycle.
    pub(super) pending_ms: u64,
    pub(super) passed: BTreeSet<usize>,
    pub(super) cycle: u64,
    pub(super) state: State,
    buffering: bool,
}

impl Reel {
    pub fn new(media: SlideMedia, data: Arc<[u8]>, duration_ms: u64) -> Result<Self> {
        let end_ms = media.clip_end(duration_ms).map_err(|_| Failure::Corrupt)?;
        let start = media.trim_start_ms;
        Ok(Self {
            media,
            data,
            request: Arc::new(()),
            started_ms: start,
            end_ms,
            last_ms: 0,
            position_ms: start,
            pending_ms: start,
            passed: BTreeSet::new(),
            cycle: 0,
            state: State::Stopped,
            buffering: false,
        })
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }

    pub fn request(&self) -> Request {
        Request {
            token: Arc::clone(&self.request),
            position_ms: self.position_ms,
            end_ms: self.end_ms,
        }
    }

    pub(super) fn renew(&mut self) {
        self.request = Arc::new(());
        self.started_ms = self.position_ms;
        self.buffering = false;
    }

    pub fn current(&self, request: &Request) -> Result<()> {
        if Arc::ptr_eq(&request.token, &self.request) {
            Ok(())
        } else {
            Err(Failure::Stale)
        }
    }

    pub fn fail(&mut self, request: &Request, reason: Failure) -> Result<()> {
        self.current(request)?;
        self.state = State::Failed(reason);
        self.renew();
        Ok(())
    }

    pub fn offset_us(&self, request: &Request, pts_us: i64, origin_us: i64) -> Result<Option<i64>> {
        self.current(request)?;
        if self.state != State::Playing {
            return Ok(None);
        }
        let source_us = i128::from(pts_us) - i128::from(origin_us);
        if source_us < i128::from(request.position_ms) * 1000
            || source_us >= i128::from(self.end_ms) * 1000
        {
            return Ok(None);
        }
        i64::try_from(source_us - i128::from(self.position_ms) * 1000)
            .map(Some)
            .map_err(|_| Failure::InvalidTime)
    }

    pub fn status(&self) -> Status {
        let m = &self.media;
        let mut gain = if m.mute || self.state != State::Playing || self.buffering {
            0.
        } else {
            f64::from(m.volume) / 100_000.
        };
        let elapsed = self.position_ms - m.trim_start_ms;
        let remaining = self.end_ms - self.position_ms;
        if elapsed < m.fade_in_ms {
            gain *= elapsed as f64 / m.fade_in_ms as f64;
        }
        if remaining < m.fade_out_ms {
            gain *= remaining as f64 / m.fade_out_ms as f64;
        }
        let active = matches!(self.state, State::Playing | State::Paused);
        Status {
            state: self.state,
            position_ms: self.position_ms,
            cycle: self.cycle,
            gain,
            visible: !m.hide_when_idle || active,
            full_screen: m.full_screen && active,
            buffering: self.buffering,
            crossings: Vec::new(),
            skipped: Vec::new(),
        }
    }

    fn count(&mut self, next: u64, turns: u64, late_ms: u64, crossings: &mut Vec<Crossing>) {
        let start = self.media.trim_start_ms;
        for (bookmark, mark) in self.media.bookmarks.iter().enumerate() {
            let at = mark.position_ms;
            if at < start || at >= self.end_ms {
                continue;
            }
            let ahead = at >= self.pending_ms;
            let count = if turns == 0 {
                u64::from(ahead && at <= next)
            } else {
                turns - 1 + u64::from(ahead) + u64::from(at <= next)
            };
            if count != 0 {
                let first = self.passed.insert(bookmark);
                let since = if at <= next {
                    next - at
                } else {
                    self.end_ms - at + next - start
                };
                crossings.push(Crossing {
                    bookmark,
                    count,
                    first_cycle: self.cycle + u64::from(!ahead),
                    replayed: count - u64::from(first),
                    ago_ms: since.saturating_add(late_ms),
                    every_ms: self.end_ms - start,
                });
            }
        }
        self.pending_ms = self.pending_ms.max(next + 1);
        if turns > 0 {
            self.pending_ms = next + 1;
        }
    }

    fn run(&mut self, elapsed: u64, crossings: &mut Vec<Crossing>) -> Result<()> {
        if self.state != State::Playing || self.buffering || elapsed == 0 {
            return Ok(());
        }
        let start = self.media.trim_start_ms;
        let length = self.end_ms - start;
        let past = self.end_ms - self.position_ms;
        let turns = if elapsed >= past && self.media.loop_playback {
            1 + (elapsed - past) / length
        } else {
            0
        };
        let next = if turns > 0 {
            start + (elapsed - past) % length
        } else if elapsed >= past {
            self.end_ms
        } else {
            self.position_ms + elapsed
        };
        let cycle = self.cycle.checked_add(turns).ok_or(Failure::InvalidTime)?;
        let late = if turns == 0 {
            elapsed.saturating_sub(past)
        } else {
            0
        };
        self.count(next, turns, late, crossings);
        self.cycle = cycle;
        self.position_ms = next;
        if turns > 0 {
            self.renew();
            self.started_ms = start;
        }
        if next == self.end_ms {
            self.state = State::Ended;
            if self.media.rewind {
                self.position_ms = start;
            }
            self.renew();
        }
        Ok(())
    }

    fn tick(&mut self, now_ms: u64, crossings: &mut Vec<Crossing>) -> Result<()> {
        let elapsed = now_ms
            .checked_sub(self.last_ms)
            .ok_or(Failure::InvalidTime)?;
        self.run(elapsed, crossings)?;
        self.last_ms = now_ms;
        Ok(())
    }

    /// Puts a paused clip back to where it stood that long ago. Counted bookmarks stay counted.
    pub(super) fn draw_back(&mut self, by_ms: u64) {
        let start = self.media.trim_start_ms;
        if by_ms > 0 {
            self.position_ms = self.position_ms.saturating_sub(by_ms).max(start);
            self.renew();
        }
    }

    fn finish(&self, mut crossings: Vec<Crossing>, skipped: Vec<usize>) -> Status {
        crossings.sort_by_key(|entry| {
            (
                entry.first_cycle,
                self.media.bookmarks[entry.bookmark].position_ms,
            )
        });
        Status {
            crossings,
            skipped,
            ..self.status()
        }
    }

    pub fn report(&mut self, request: &Request, feedback: Feedback, now_ms: u64) -> Result<Status> {
        self.current(request)?;
        if let Feedback::Presented { pts_us, origin_us } = feedback
            && !(i128::from(self.started_ms) * 1000..=i128::from(self.end_ms) * 1000)
                .contains(&(i128::from(pts_us) - i128::from(origin_us)))
        {
            return Err(Failure::InvalidTime);
        }
        let mut crossings = Vec::new();
        self.tick(now_ms, &mut crossings)?;
        if self.state != State::Playing || self.current(request).is_err() {
            return Ok(self.finish(crossings, Vec::new()));
        }
        match feedback {
            Feedback::Buffering => self.buffering = true,
            Feedback::Presented { pts_us, origin_us } => {
                self.buffering = false;
                let source_us = i128::from(pts_us) - i128::from(origin_us);
                let at = (source_us / 1000) as u64;
                if at < self.position_ms {
                    self.position_ms = at;
                } else {
                    self.run(at - self.position_ms, &mut crossings)?;
                }
            }
        }
        Ok(self.finish(crossings, Vec::new()))
    }

    pub fn command(&mut self, command: Command, now_ms: u64) -> Result<Status> {
        let start = self.media.trim_start_ms;
        match command {
            Command::Seek(at) if !(start..self.end_ms).contains(&at) => {
                return Err(Failure::InvalidTime);
            }
            Command::Volume(value) if value > 100_000 => return Err(Failure::InvalidVolume),
            _ => {}
        }
        if let State::Failed(reason) = self.state
            && matches!(command, Command::Play | Command::Pause | Command::Seek(_))
        {
            return Err(reason);
        }
        let mut crossings = Vec::new();
        let mut skipped = Vec::new();
        self.tick(now_ms, &mut crossings)?;
        match command {
            Command::Play if self.state != State::Playing => {
                if self.state != State::Paused {
                    self.position_ms = start;
                    self.pending_ms = start;
                    self.cycle = 0;
                    self.passed.clear();
                }
                self.count(self.position_ms, 0, 0, &mut crossings);
                self.state = State::Playing;
                self.renew();
            }
            Command::Pause if self.state == State::Playing => {
                self.state = State::Paused;
                self.renew();
            }
            Command::Stop => {
                self.state = State::Stopped;
                self.position_ms = start;
                self.pending_ms = start;
                self.cycle = 0;
                self.passed.clear();
                self.renew();
            }
            Command::Seek(at) => {
                skipped = self
                    .media
                    .bookmarks
                    .iter()
                    .enumerate()
                    .filter(|(_, mark)| {
                        (self.pending_ms.max(start)..at).contains(&mark.position_ms)
                    })
                    .map(|(index, _)| index)
                    .collect();
                self.position_ms = at;
                self.pending_ms = at;
                if self.state == State::Playing {
                    self.count(at, 0, 0, &mut crossings);
                } else {
                    self.state = State::Paused;
                }
                self.renew();
            }
            Command::Volume(value) => self.media.volume = value,
            Command::Mute(value) => self.media.mute = value,
            Command::Reopen => {
                if matches!(self.state, State::Failed(_)) {
                    self.state = State::Paused;
                }
                self.renew();
            }
            _ => {}
        }
        Ok(self.finish(crossings, skipped))
    }
}
