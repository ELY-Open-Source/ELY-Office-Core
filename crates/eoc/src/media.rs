use std::sync::atomic::{AtomicU64, Ordering};

use crate::model::{MediaKind, MediaSource, ModelError, ObjectId, SlideId, Snapshot};
use crate::show::media::{Command, Error, Failure, LocalMedia, Player, Request, State, Status};

static NEXT_PLAYBACK: AtomicU64 = AtomicU64::new(1);

/// What the host's decoder can open.
#[derive(Clone, Copy, Debug)]
pub struct DecoderOffer<'a> {
    pub mime_types: &'a [&'a str],
    pub audio_output: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaSupport {
    Playable,
    /// The host must supply authorized bytes and probe them.
    NeedsGrant,
    Unavailable(Failure),
}

/// Names one playback generation. Seeking, pausing or looping retires it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MediaToken {
    playback: u64,
    generation: u64,
}

impl MediaToken {
    pub fn generation(self) -> u64 {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptionTrack<'a> {
    pub language: &'a str,
    pub selected: bool,
}

pub struct MediaResource<'a> {
    pub token: MediaToken,
    pub page: SlideId,
    pub object: ObjectId,
    pub kind: MediaKind,
    /// Borrowed until the playback is dropped. The host copies what its decoder keeps.
    pub bytes: &'a [u8],
    pub captions: Vec<CaptionTrack<'a>>,
    pub target_ms: u64,
    pub end_ms: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceState {
    #[default]
    Unknown,
    Active,
    Suspended,
    Lost,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaReport {
    pub token: MediaToken,
    pub status: Status,
    /// Where the show clock expects the media to be.
    pub target_ms: u64,
    /// The last position the host presented in this generation.
    pub actual_us: Option<i64>,
    /// Presented position minus target. Positive means the media runs ahead.
    pub drift_us: Option<i64>,
    pub device: DeviceState,
    pub diagnostic: Option<Failure>,
}

pub struct MediaPlayback {
    player: Player,
    request: Request,
    token: MediaToken,
    device: DeviceState,
    presented: Option<(i64, i64)>,
}

impl DecoderOffer<'_> {
    /// Decide before opening whether an object can play, and what is missing.
    pub fn negotiate(
        self,
        snapshot: &Snapshot,
        object: ObjectId,
    ) -> Result<MediaSupport, ModelError> {
        let media = snapshot
            .model()
            .slide_media(object)?
            .ok_or(ModelError::InvalidMedia)?;
        if media.kind == MediaKind::Audio && !self.audio_output {
            return Ok(MediaSupport::Unavailable(Failure::DeviceUnavailable));
        }
        let decodes = |mime: &str| {
            self.mime_types
                .iter()
                .any(|known| known.eq_ignore_ascii_case(mime))
        };
        Ok(match &media.source {
            MediaSource::Missing(_) => MediaSupport::Unavailable(Failure::Missing),
            MediaSource::Online(_) => MediaSupport::Unavailable(Failure::Online),
            MediaSource::Embedded { mime, .. } | MediaSource::Part { mime, .. }
                if !decodes(mime) =>
            {
                MediaSupport::Unavailable(Failure::DecoderUnavailable)
            }
            MediaSource::Embedded { .. } => MediaSupport::Playable,
            MediaSource::Part { .. } | MediaSource::Relative(_) | MediaSource::Absolute(_) => {
                MediaSupport::NeedsGrant
            }
        })
    }
}

impl MediaPlayback {
    /// `duration_ms` is the length measured by the host's decoder.
    pub fn open(
        snapshot: &Snapshot,
        page: SlideId,
        object: ObjectId,
        duration_ms: u64,
        local: Option<&LocalMedia>,
    ) -> Result<Self, Error> {
        let player = Player::open(snapshot, page, object, duration_ms, local)?;
        let playback = NEXT_PLAYBACK.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            request: player.request(),
            player,
            token: MediaToken {
                playback,
                generation: 1,
            },
            device: DeviceState::default(),
            presented: None,
        })
    }

    pub fn player(&self) -> &Player {
        &self.player
    }

    pub fn token(&self) -> MediaToken {
        self.token
    }

    pub fn resource(&self) -> MediaResource<'_> {
        let media = self.player.media();
        MediaResource {
            token: self.token,
            page: self.player.page(),
            object: self.player.object(),
            kind: media.kind,
            bytes: self.player.data(),
            captions: media
                .captions
                .iter()
                .enumerate()
                .map(|(index, caption)| CaptionTrack {
                    language: &caption.language,
                    selected: media.selected_caption == Some(index),
                })
                .collect(),
            target_ms: self.request.position_ms(),
            end_ms: self.request.end_ms(),
        }
    }

    pub fn select_caption(&mut self, track: Option<usize>) -> Result<(), Error> {
        self.player.select_caption(track)
    }

    fn renew(&mut self) {
        if !self.player.accepts(&self.request) {
            self.request = self.player.request();
            self.token.generation += 1;
            self.presented = None;
        }
    }

    fn check(&self, token: MediaToken) -> Result<(), Error> {
        if token != self.token {
            return Err(Error {
                page: self.player.page(),
                object: self.player.object(),
                reason: Failure::Stale,
            });
        }
        Ok(())
    }

    pub fn command(&mut self, command: Command, now_ms: u64) -> Result<MediaReport, Error> {
        let status = self.player.command(command, now_ms)?;
        self.renew();
        Ok(MediaReport {
            status,
            ..self.report()
        })
    }

    /// Record what the device presented. A token from an earlier generation is rejected.
    pub fn present(
        &mut self,
        token: MediaToken,
        pts_us: i64,
        origin_us: i64,
        device: DeviceState,
    ) -> Result<MediaReport, Error> {
        self.check(token)?;
        if device == DeviceState::Lost {
            return self.fail(token, Failure::DeviceUnavailable);
        }
        self.device = device;
        if let Some(drift) = self
            .player
            .presentation_offset_us(&self.request, pts_us, origin_us)?
        {
            self.presented = Some((pts_us - origin_us, drift));
        }
        Ok(self.report())
    }

    pub fn fail(&mut self, token: MediaToken, reason: Failure) -> Result<MediaReport, Error> {
        self.check(token)?;
        self.player.fail(&self.request, reason)?;
        if reason == Failure::DeviceUnavailable {
            self.device = DeviceState::Lost;
        }
        self.renew();
        Ok(self.report())
    }

    pub fn report(&self) -> MediaReport {
        let status = self.player.status();
        MediaReport {
            token: self.token,
            target_ms: status.position_ms,
            actual_us: self.presented.map(|(at, _)| at),
            drift_us: self.presented.map(|(_, drift)| drift),
            device: self.device,
            diagnostic: match status.state {
                State::Failed(reason) => Some(reason),
                _ => None,
            },
            status,
        }
    }
}
