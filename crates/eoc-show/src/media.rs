use std::sync::Arc;

use eoc_model::{MediaSource, ObjectId, SlideId, SlideMedia, Snapshot, Version};

mod caption;
mod recall;
use caption::Captions;
pub use caption::Cue;
pub use recall::Point;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Missing,
    Unauthorized,
    Online,
    DecoderUnavailable,
    Corrupt,
    DeviceUnavailable,
    Caption,
    InvalidTime,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub page: SlideId,
    pub object: ObjectId,
    pub reason: Failure,
}

type Result<T> = std::result::Result<T, Error>;

fn source(snapshot: &Snapshot, page: SlideId, object: ObjectId) -> Result<&SlideMedia> {
    let missing = Error {
        page,
        object,
        reason: Failure::Missing,
    };
    if snapshot.model().slide_of(object) != Ok(Some(page)) {
        return Err(missing);
    }
    snapshot
        .model()
        .slide_media(object)
        .map_err(|_| missing)?
        .ok_or(missing)
}

pub struct LocalMedia {
    version: Version,
    object: ObjectId,
    data: Arc<[u8]>,
}

impl LocalMedia {
    /// The host supplies bytes only after granting access to this specific source.
    pub fn authorize(
        snapshot: &Snapshot,
        page: SlideId,
        object: ObjectId,
        data: Arc<[u8]>,
    ) -> Result<Self> {
        let media = source(snapshot, page, object)?;
        if !matches!(
            media.source,
            MediaSource::Absolute(_) | MediaSource::Relative(_) | MediaSource::Part { .. }
        ) {
            return Err(Error {
                page,
                object,
                reason: Failure::Unauthorized,
            });
        }
        if data.is_empty() {
            return Err(Error {
                page,
                object,
                reason: Failure::Corrupt,
            });
        }
        Ok(Self {
            version: snapshot.version(),
            object,
            data,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Stopped,
    Playing,
    Paused,
    Ended,
    Failed(Failure),
}

#[derive(Clone, Debug)]
pub struct Request {
    token: Arc<()>,
    position_ms: u64,
    end_ms: u64,
}

impl Request {
    pub fn position_ms(&self) -> u64 {
        self.position_ms
    }

    pub fn end_ms(&self) -> u64 {
        self.end_ms
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Play,
    Pause,
    Stop,
    Seek(u64),
    Tick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crossing {
    pub bookmark: usize,
    pub count: u64,
    pub first_cycle: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: State,
    pub position_ms: u64,
    pub cycle: u64,
    pub gain: f64,
    pub visible: bool,
    pub crossings: Vec<Crossing>,
}

pub struct Player {
    page: SlideId,
    object: ObjectId,
    media: SlideMedia,
    data: Arc<[u8]>,
    captions: Option<Captions>,
    request: Arc<()>,
    end_ms: u64,
    last_ms: u64,
    position_ms: u64,
    cycle: u64,
    state: State,
}

impl Player {
    pub fn open(
        snapshot: &Snapshot,
        page: SlideId,
        object: ObjectId,
        duration_ms: u64,
        local: Option<&LocalMedia>,
    ) -> Result<Self> {
        Self::open_checked(snapshot, page, object, local, |_, _| Ok(duration_ms))
    }

    pub(crate) fn open_checked(
        snapshot: &Snapshot,
        page: SlideId,
        object: ObjectId,
        local: Option<&LocalMedia>,
        probe: impl FnOnce(eoc_model::MediaKind, &[u8]) -> std::result::Result<u64, Failure>,
    ) -> Result<Self> {
        let error = |reason| Error {
            page,
            object,
            reason,
        };
        let media = source(snapshot, page, object)?;
        let data = match &media.source {
            MediaSource::Embedded { bytes, .. } => bytes.clone(),
            MediaSource::Missing(_) => return Err(error(Failure::Missing)),
            MediaSource::Online(_) => return Err(error(Failure::Online)),
            MediaSource::Absolute(_) | MediaSource::Relative(_) | MediaSource::Part { .. } => {
                let grant = local.ok_or_else(|| error(Failure::Unauthorized))?;
                if grant.version != snapshot.version() || grant.object != object {
                    return Err(error(Failure::Unauthorized));
                }
                grant.data.clone()
            }
        };
        let duration_ms = probe(media.kind, &data).map_err(error)?;
        let end_ms = media
            .clip_end(duration_ms)
            .map_err(|_| error(Failure::Corrupt))?;
        let captions = media
            .selected_caption
            .map(|i| Captions::parse(&media.captions[i].webvtt))
            .transpose()
            .map_err(error)?;
        Ok(Self {
            page,
            object,
            media: media.clone(),
            data,
            captions,
            request: Arc::new(()),
            end_ms,
            last_ms: 0,
            position_ms: media.trim_start_ms,
            cycle: 0,
            state: State::Stopped,
        })
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }
    pub fn media(&self) -> &SlideMedia {
        &self.media
    }
    pub fn page(&self) -> SlideId {
        self.page
    }
    pub fn object(&self) -> ObjectId {
        self.object
    }

    pub fn select_caption(&mut self, track: Option<usize>) -> Result<()> {
        self.captions = track
            .map(|index| {
                let caption = self
                    .media
                    .captions
                    .get(index)
                    .ok_or_else(|| self.error(Failure::Caption))?;
                Captions::parse(&caption.webvtt).map_err(|reason| self.error(reason))
            })
            .transpose()?;
        self.media.selected_caption = track;
        Ok(())
    }

    pub fn captions(&self) -> impl Iterator<Item = &Cue> {
        self.captions
            .iter()
            .filter(|_| matches!(self.state, State::Playing | State::Paused))
            .flat_map(|track| track.at(self.position_ms))
    }

    pub fn request(&self) -> Request {
        Request {
            token: self.request.clone(),
            position_ms: self.position_ms,
            end_ms: self.end_ms,
        }
    }

    fn error(&self, reason: Failure) -> Error {
        Error {
            page: self.page,
            object: self.object,
            reason,
        }
    }

    fn current(&self, request: &Request) -> Result<()> {
        if !Arc::ptr_eq(&request.token, &self.request) {
            return Err(self.error(Failure::Stale));
        }
        Ok(())
    }

    pub fn fail(&mut self, request: &Request, reason: Failure) -> Result<Error> {
        self.current(request)?;
        self.state = State::Failed(reason);
        self.request = Arc::new(());
        eprintln!(
            "stage=show_media page={:?} object={:?} code={reason:?}",
            self.page, self.object
        );
        Ok(self.error(reason))
    }

    /// Returns the presentation time relative to the current media position.
    pub fn presentation_offset_us(
        &self,
        request: &Request,
        pts_us: i64,
        origin_us: i64,
    ) -> Result<Option<i64>> {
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
        let difference = source_us - i128::from(self.position_ms) * 1000;
        i64::try_from(difference)
            .map(Some)
            .map_err(|_| self.error(Failure::InvalidTime))
    }

    pub fn status(&self) -> Status {
        let m = &self.media;
        let mut gain = if m.mute || self.state != State::Playing {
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
        Status {
            state: self.state,
            position_ms: self.position_ms,
            cycle: self.cycle,
            gain,
            visible: !m.hide_when_idle || matches!(self.state, State::Playing | State::Paused),
            crossings: Vec::new(),
        }
    }

    fn advance(&mut self, now_ms: u64) -> Result<Vec<Crossing>> {
        let elapsed = now_ms
            .checked_sub(self.last_ms)
            .ok_or_else(|| self.error(Failure::InvalidTime))?;
        let mut crossings = Vec::new();
        if self.state == State::Playing && elapsed != 0 {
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
            let cycle = self
                .cycle
                .checked_add(turns)
                .ok_or_else(|| self.error(Failure::InvalidTime))?;
            for (i, mark) in self.media.bookmarks.iter().enumerate() {
                let at = mark.position_ms;
                if at < start || at >= self.end_ms {
                    continue;
                }
                let after = at > self.position_ms;
                let count = if turns == 0 {
                    u64::from(after && at <= next)
                } else {
                    turns - 1 + u64::from(after) + u64::from(at <= next)
                };
                if count != 0 {
                    crossings.push(Crossing {
                        bookmark: i,
                        count,
                        first_cycle: self.cycle + u64::from(!after),
                    });
                }
            }
            self.cycle = cycle;
            self.position_ms = next;
            if turns > 0 || next == self.end_ms {
                self.request = Arc::new(())
            }
            if next == self.end_ms {
                self.state = State::Ended;
                if self.media.rewind {
                    self.position_ms = start;
                }
            }
        }
        self.last_ms = now_ms;
        Ok(crossings)
    }

    pub fn command(&mut self, command: Command, now_ms: u64) -> Result<Status> {
        let start = self.media.trim_start_ms;
        if let Command::Seek(at) = command
            && !(start..self.end_ms).contains(&at)
        {
            return Err(self.error(Failure::InvalidTime));
        }
        if let State::Failed(reason) = self.state
            && !matches!(command, Command::Stop | Command::Tick)
        {
            return Err(self.error(reason));
        }
        let mut crossings = self.advance(now_ms)?;
        match command {
            Command::Play if self.state != State::Playing => {
                if self.state == State::Ended {
                    self.position_ms = start;
                    self.cycle = 0;
                }
                if self.state != State::Paused && self.position_ms == start {
                    for (index, mark) in self.media.bookmarks.iter().enumerate() {
                        if mark.position_ms == start {
                            crossings.push(Crossing {
                                bookmark: index,
                                count: 1,
                                first_cycle: self.cycle,
                            });
                        }
                    }
                }
                self.state = State::Playing;
                self.request = Arc::new(());
            }
            Command::Pause if self.state == State::Playing => {
                self.state = State::Paused;
                self.request = Arc::new(());
            }
            Command::Stop => {
                self.state = State::Stopped;
                self.position_ms = start;
                self.cycle = 0;
                self.request = Arc::new(());
            }
            Command::Seek(at) => {
                self.position_ms = at;
                if self.state != State::Playing {
                    self.state = State::Paused;
                }
                self.request = Arc::new(());
            }
            _ => {}
        }
        crossings.sort_by_key(|entry| {
            (
                entry.first_cycle,
                self.media.bookmarks[entry.bookmark].position_ms,
            )
        });
        let mut status = self.status();
        status.crossings = crossings;
        Ok(status)
    }
}
