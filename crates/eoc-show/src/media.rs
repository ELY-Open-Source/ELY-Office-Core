use std::sync::Arc;

use eoc_model::{MediaSource, ObjectId, SlideId, SlideMedia, Snapshot, TransitionSound, Version};

mod calls;
mod caption;
pub mod format;
mod recall;
mod reel;
pub mod tracks;
pub mod video;
use caption::Captions;
pub use caption::Cue;
pub use recall::Point;
use reel::Reel;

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
    InvalidVolume,
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error {
    pub page: SlideId,
    pub object: ObjectId,
    pub reason: Failure,
}

/// The object that owns a track, or the sound of the transition into a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Voice {
    Object(ObjectId),
    Transition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fault {
    /// None only for an object that is not on any slide of the show.
    pub page: Option<SlideId>,
    pub voice: Voice,
    pub reason: Failure,
}

impl From<Error> for Fault {
    fn from(value: Error) -> Self {
        Self {
            page: Some(value.page),
            voice: Voice::Object(value.object),
            reason: value.reason,
        }
    }
}

type Result<T> = std::result::Result<T, Error>;

fn bytes(
    snapshot: &Snapshot,
    page: SlideId,
    voice: Voice,
    source: &MediaSource,
    local: Option<&LocalMedia>,
) -> std::result::Result<Arc<[u8]>, Failure> {
    match source {
        MediaSource::Embedded { bytes, .. } => Ok(bytes.clone()),
        MediaSource::Missing(_) => Err(Failure::Missing),
        MediaSource::Online(_) => Err(Failure::Online),
        MediaSource::Absolute(_) | MediaSource::Relative(_) | MediaSource::Part { .. } => local
            .filter(|grant| grant.grants(snapshot, page, voice))
            .map(|grant| grant.data.clone())
            .ok_or(Failure::Unauthorized),
    }
}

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
    page: SlideId,
    voice: Voice,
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
            page,
            voice: Voice::Object(object),
            data,
        })
    }

    /// Grants the linked sound of a slide transition.
    pub fn authorize_sound(
        snapshot: &Snapshot,
        page: SlideId,
        data: Arc<[u8]>,
    ) -> std::result::Result<Self, Fault> {
        let fault = |reason| Fault {
            page: Some(page),
            voice: Voice::Transition,
            reason,
        };
        let sound = snapshot
            .model()
            .slide_sound(page)
            .map_err(|_| fault(Failure::Missing))?;
        match sound {
            Some(TransitionSound::Play {
                source: MediaSource::Absolute(_) | MediaSource::Relative(_),
                ..
            }) => {}
            Some(TransitionSound::Play { .. }) => return Err(fault(Failure::Unauthorized)),
            _ => return Err(fault(Failure::Missing)),
        }
        if data.is_empty() {
            return Err(fault(Failure::Corrupt));
        }
        Ok(Self {
            version: snapshot.version(),
            page,
            voice: Voice::Transition,
            data,
        })
    }

    fn grants(&self, snapshot: &Snapshot, page: SlideId, voice: Voice) -> bool {
        self.version == snapshot.version() && self.page == page && self.voice == voice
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
    /// Decode from an earlier sync point if needed. Output before this position is discarded.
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
    /// Thousandths of a percent, for this playback only.
    Volume(u32),
    Mute(bool),
    /// Voids earlier requests after a device or decoder change and keeps the position.
    Reopen,
    Tick,
}

/// What the host's decoder and output device report for one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feedback {
    /// The media position stands still until output resumes.
    Buffering,
    /// The timestamp leaving the output device now, with the origin shared by both streams.
    Presented { pts_us: i64, origin_us: i64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crossing {
    pub bookmark: usize,
    pub count: u64,
    pub first_cycle: u64,
    /// How many of these passes repeat a bookmark already passed since playback started.
    pub replayed: u64,
    /// Time since the last of these passes.
    pub ago_ms: u64,
    /// Time between two passes, which is the length of one loop.
    pub every_ms: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub state: State,
    pub position_ms: u64,
    pub cycle: u64,
    pub gain: f64,
    pub visible: bool,
    pub full_screen: bool,
    pub buffering: bool,
    pub crossings: Vec<Crossing>,
    /// Bookmarks jumped over by a seek. They were not played.
    pub skipped: Vec<usize>,
}

pub struct Player {
    version: Version,
    page: SlideId,
    object: ObjectId,
    captions: Option<Captions>,
    reel: Reel,
    pages_left: u32,
    /// Waits for the show and plays on once it resumes.
    held: bool,
    /// Came along from an earlier page.
    carried: bool,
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
        let data =
            bytes(snapshot, page, Voice::Object(object), &media.source, local).map_err(error)?;
        let duration_ms = probe(media.kind, &data).map_err(error)?;
        let captions = media
            .selected_caption
            .map(|i| Captions::parse(&media.captions[i].webvtt))
            .transpose()
            .map_err(error)?;
        Ok(Self {
            version: snapshot.version(),
            page,
            object,
            captions,
            reel: Reel::new(media.clone(), data, duration_ms).map_err(error)?,
            pages_left: recall::pages(media.track),
            held: false,
            carried: false,
        })
    }

    pub fn version(&self) -> Version {
        self.version
    }
    pub fn data(&self) -> &[u8] {
        &self.reel.data
    }
    pub fn media(&self) -> &SlideMedia {
        &self.reel.media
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
                    .reel
                    .media
                    .captions
                    .get(index)
                    .ok_or_else(|| self.error(Failure::Caption))?;
                Captions::parse(&caption.webvtt).map_err(|reason| self.error(reason))
            })
            .transpose()?;
        self.reel.media.selected_caption = track;
        Ok(())
    }

    pub fn captions(&self) -> impl Iterator<Item = &Cue> {
        self.captions
            .iter()
            .filter(|_| matches!(self.reel.state(), State::Playing | State::Paused))
            .flat_map(|track| track.at(self.reel.position_ms()))
    }

    pub fn request(&self) -> Request {
        self.reel.request()
    }

    fn error(&self, reason: Failure) -> Error {
        Error {
            page: self.page,
            object: self.object,
            reason,
        }
    }

    /// False once a command, a loop or a failure has replaced this request.
    pub fn accepts(&self, request: &Request) -> bool {
        self.reel.current(request).is_ok()
    }

    pub fn fail(&mut self, request: &Request, reason: Failure) -> Result<Error> {
        self.reel
            .fail(request, reason)
            .map_err(|code| self.error(code))?;
        self.held = false;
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
        self.reel
            .offset_us(request, pts_us, origin_us)
            .map_err(|code| self.error(code))
    }

    pub fn status(&self) -> Status {
        self.reel.status()
    }

    /// Corrects the media position from the output device, which leads both streams.
    pub fn report(&mut self, request: &Request, feedback: Feedback, now_ms: u64) -> Result<Status> {
        self.reel
            .report(request, feedback, now_ms)
            .map_err(|code| self.error(code))
    }

    pub fn command(&mut self, command: Command, now_ms: u64) -> Result<Status> {
        let status = self
            .reel
            .command(command, now_ms)
            .map_err(|code| self.error(code))?;
        if matches!(command, Command::Play | Command::Pause | Command::Stop) {
            self.held = false;
        }
        Ok(status)
    }

    fn running(&self) -> bool {
        self.held || self.reel.state() == State::Playing
    }

    /// The status holds bookmarks passed on the way. None means that nothing had to change.
    fn hold(&mut self, paused: bool, now_ms: u64) -> Result<Option<Status>> {
        let command = if paused && self.reel.state() == State::Playing {
            Command::Pause
        } else if !paused && self.held {
            Command::Play
        } else {
            return Ok(None);
        };
        let status = self.command(command, now_ms)?;
        self.held = paused;
        Ok(Some(status))
    }
}
