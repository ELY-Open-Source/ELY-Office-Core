use eoc::model::{MediaTrack, ModelError, ObjectId, SlideId, Snapshot};
use eoc::show::media::{self, Player};
use eoc::show::session::{self, Checkpoint, Command, Mode, Show, Start, Targets};
use eoc::show::timeline;

use crate::codec::{Body, Fields};
use crate::events::MAX_MEDIA;
use crate::process::model_error;
use crate::{Error, MediaPhase, MediaState, Phase, PlaybackEvent, PlaybackState, ShowStatus};

/// One step of a show. Slides and objects are positions at the revision the show started from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayCommand {
    Start {
        slide: Option<u64>,
        target: u64,
    },
    /// Shows a recovered document where its show had stopped. It stays paused until `Resume`.
    Restore {
        target: u64,
    },
    Tick,
    Advance,
    NextPage,
    PreviousStep,
    PreviousPage,
    Jump {
        slide: u64,
    },
    Pause,
    Resume,
    Exit,
    /// The host drew the state it was told is ready.
    Presented {
        page: u64,
    },
    MediaPlay {
        object: u64,
        duration_ms: u64,
    },
    MediaPause {
        instance: u64,
        generation: u64,
    },
    MediaResume {
        instance: u64,
        generation: u64,
    },
    MediaSeek {
        instance: u64,
        generation: u64,
        position_ms: u64,
    },
    MediaStop {
        instance: u64,
        generation: u64,
    },
    MediaPresented {
        instance: u64,
        generation: u64,
    },
    MediaLost {
        instance: u64,
        generation: u64,
    },
}

impl PlayCommand {
    pub(super) fn encode(self, body: Body) -> Body {
        use PlayCommand::*;
        let (code, a, b, c) = match self {
            Start { slide, target } => {
                return body.u64(0).option(slide).u64(target);
            }
            Restore { target } => (18, target, 0, 0),
            Tick => (1, 0, 0, 0),
            Advance => (2, 0, 0, 0),
            NextPage => (3, 0, 0, 0),
            PreviousStep => (4, 0, 0, 0),
            PreviousPage => (5, 0, 0, 0),
            Jump { slide } => (6, slide, 0, 0),
            Pause => (7, 0, 0, 0),
            Resume => (8, 0, 0, 0),
            Exit => (9, 0, 0, 0),
            Presented { page } => (10, page, 0, 0),
            MediaPlay {
                object,
                duration_ms,
            } => (11, object, duration_ms, 0),
            MediaPause {
                instance,
                generation,
            } => (12, instance, generation, 0),
            MediaResume {
                instance,
                generation,
            } => (13, instance, generation, 0),
            MediaSeek {
                instance,
                generation,
                position_ms,
            } => (14, instance, generation, position_ms),
            MediaStop {
                instance,
                generation,
            } => (15, instance, generation, 0),
            MediaPresented {
                instance,
                generation,
            } => (16, instance, generation, 0),
            MediaLost {
                instance,
                generation,
            } => (17, instance, generation, 0),
        };
        body.u64(code).u64(a).u64(b).u64(c)
    }

    pub(super) fn decode(mut fields: Fields<'_>) -> Result<Self, Error> {
        use PlayCommand::*;
        let code = fields.u64()?;
        if code == 0 {
            let command = Start {
                slide: fields.option()?,
                target: fields.u64()?,
            };
            fields.end()?;
            return Ok(command);
        }
        let (a, b, c) = (fields.u64()?, fields.u64()?, fields.u64()?);
        fields.end()?;
        let (instance, generation) = (a, b);
        let command = match code {
            1 => Tick,
            2 => Advance,
            3 => NextPage,
            4 => PreviousStep,
            5 => PreviousPage,
            6 => Jump { slide: a },
            7 => Pause,
            8 => Resume,
            9 => Exit,
            10 => Presented { page: a },
            11 => MediaPlay {
                object: a,
                duration_ms: b,
            },
            12 => MediaPause {
                instance,
                generation,
            },
            13 => MediaResume {
                instance,
                generation,
            },
            14 => MediaSeek {
                instance,
                generation,
                position_ms: c,
            },
            15 => MediaStop {
                instance,
                generation,
            },
            16 => MediaPresented {
                instance,
                generation,
            },
            17 => MediaLost {
                instance,
                generation,
            },
            18 => Restore { target: a },
            _ => return Err(Error::Corrupt),
        };
        Ok(command)
    }
}

fn timeline_error(error: timeline::Error) -> Error {
    match error {
        timeline::Error::Model(error) => model_error(error),
        timeline::Error::InvalidTime | timeline::Error::InvalidPoint => Error::Conflict,
        timeline::Error::WrongFrame => Error::StaleRevision,
        timeline::Error::Cancelled => Error::Cancelled,
        timeline::Error::Limit => Error::ResourceLimit,
        timeline::Error::MissingSize => Error::Corrupt,
    }
}

fn show_error(error: session::Error) -> Error {
    match error {
        session::Error::Model(error) => model_error(error),
        session::Error::Timeline(error) => timeline_error(error),
        session::Error::Limit => Error::ResourceLimit,
        session::Error::Exited => Error::InvalidHandle,
        session::Error::NoPages => Error::Unsupported,
        _ => Error::Conflict,
    }
}

fn media_error(error: media::Error) -> Error {
    match error.reason {
        media::Failure::Missing | media::Failure::Unauthorized => Error::InvalidHandle,
        media::Failure::Online | media::Failure::DecoderUnavailable => Error::Unsupported,
        media::Failure::Corrupt | media::Failure::Caption => Error::Corrupt,
        media::Failure::DeviceUnavailable => Error::DeviceLost,
        media::Failure::InvalidTime | media::Failure::InvalidVolume => Error::Conflict,
        media::Failure::Stale => Error::StaleRevision,
    }
}

struct Instance {
    id: u64,
    generation: u64,
    object: ObjectId,
    /// Page entries that remain, counting the current one.
    pages: u64,
    player: Player,
}

pub(super) struct Playback {
    snapshot: Snapshot,
    show: Show,
    entries: u64,
    /// Numbers for page entries, media instances and generations. None is used twice.
    issued: u64,
    page: u64,
    media: Vec<Instance>,
    /// Where media of a restored show stood. A player takes its place when the host opens it.
    points: Vec<(ObjectId, media::Point)>,
}

fn position<T: PartialEq>(items: &[T], wanted: &T) -> Result<u64, Error> {
    items
        .iter()
        .position(|item| item == wanted)
        .map(|index| index as u64)
        .ok_or(Error::InternalError)
}

fn item<T: Copy>(items: &[T], index: u64) -> Result<T, Error> {
    usize::try_from(index)
        .ok()
        .and_then(|index| items.get(index))
        .copied()
        .ok_or(Error::InvalidHandle)
}

impl Playback {
    pub(super) fn start(
        snapshot: &Snapshot,
        slide: Option<u64>,
        target: u64,
        now_ms: u64,
        issued: u64,
    ) -> Result<Self, Error> {
        let start = match slide {
            Some(index) => Start::Current(item(snapshot.model().slides(), index)?),
            None => Start::Beginning,
        };
        let targets = Targets {
            audience: target,
            presenter: None,
        };
        let show =
            Show::new(snapshot, start, Mode::Fullscreen, targets, now_ms).map_err(show_error)?;
        let entries = show.visit().map_err(show_error)?;
        Ok(Self {
            snapshot: snapshot.clone(),
            show,
            entries,
            issued: issued + 1,
            page: issued + 1,
            media: Vec::new(),
            points: Vec::new(),
        })
    }

    /// Rebuilds a recorded show on a new output. Nothing plays until the host resumes it.
    pub(super) fn restore(
        snapshot: &Snapshot,
        record: &Checkpoint,
        target: u64,
        now_ms: u64,
        issued: u64,
    ) -> Result<Self, Error> {
        let session::Restored { mut show, media } =
            Show::restore(snapshot, record, now_ms).map_err(show_error)?;
        let targets = Targets {
            audience: target,
            presenter: None,
        };
        show.command(Command::Bind(targets), now_ms)
            .map_err(show_error)?;
        let entries = show.visit().map_err(show_error)?;
        Ok(Self {
            snapshot: snapshot.clone(),
            show,
            entries,
            issued: issued + 1,
            page: issued + 1,
            media: Vec::new(),
            points: media,
        })
    }

    /// What a recovery point keeps of this show. A show that has ended has no progress.
    pub(super) fn progress(&self) -> Option<Checkpoint> {
        if self.show.status() == session::Status::Exited {
            return None;
        }
        let players: Vec<_> = self.media.iter().map(|media| &media.player).collect();
        let progress = self.show.checkpoint(&players);
        // The document's content matters more, so a point is written without it.
        progress
            .inspect_err(|error| eprintln!("stage=show_progress error={error:?}"))
            .ok()
    }

    pub(super) fn issued(&self) -> u64 {
        self.issued
    }

    pub(super) fn revision(&self) -> u64 {
        self.snapshot.version().revision
    }

    fn issue(&mut self) -> Result<u64, Error> {
        self.issued = self.issued.checked_add(1).ok_or(Error::ResourceLimit)?;
        Ok(self.issued)
    }

    fn slide(&self) -> Result<Option<SlideId>, Error> {
        match self.show.status() {
            session::Status::Exited => Ok(None),
            _ => self.show.current().map_err(show_error),
        }
    }

    pub(super) fn event(
        &self,
        phase: Phase,
        media: Option<(u64, u64)>,
    ) -> Result<PlaybackEvent, Error> {
        Ok(PlaybackEvent {
            page: self.page,
            slide: self
                .slide()?
                .map(|slide| position(self.snapshot.model().slides(), &slide))
                .transpose()?,
            media,
            phase,
        })
    }

    pub(super) fn state(&self) -> Result<PlaybackState, Error> {
        let status = match self.show.status() {
            session::Status::Playing => ShowStatus::Playing,
            session::Status::Paused => ShowStatus::Paused,
            session::Status::End => ShowStatus::End,
            session::Status::Exited => ShowStatus::Exited,
        };
        let media = self
            .media
            .iter()
            .map(|media| {
                let status = media.player.status();
                Ok(MediaState {
                    instance: media.id,
                    generation: media.generation,
                    object: position(self.snapshot.model().order(), &media.object)?,
                    phase: match status.state {
                        media::State::Stopped => MediaPhase::Stopped,
                        media::State::Playing => MediaPhase::Playing,
                        media::State::Paused => MediaPhase::Paused,
                        media::State::Ended => MediaPhase::Ended,
                        media::State::Failed(_) => MediaPhase::Failed,
                    },
                    position_ms: status.position_ms,
                    end_ms: media.player.request().end_ms(),
                })
            })
            .collect::<Result<_, Error>>()?;
        Ok(PlaybackState {
            status,
            page: self.page,
            slide: self.event(Phase::Accepted, None)?.slide,
            elapsed_ms: match status {
                ShowStatus::Exited => 0,
                _ => self.show.elapsed_ms().map_err(show_error)?,
            },
            media,
        })
    }

    pub(super) fn media_bytes(&self, instance: u64, generation: u64) -> Result<&[u8], Error> {
        let media = self
            .media
            .iter()
            .find(|media| media.id == instance)
            .ok_or(Error::InvalidHandle)?;
        if media.generation != generation {
            return Err(Error::StaleRevision);
        }
        Ok(media.player.data())
    }

    fn instance(&mut self, instance: u64, generation: u64) -> Result<&mut Instance, Error> {
        let media = self
            .media
            .iter_mut()
            .find(|media| media.id == instance)
            .ok_or(Error::InvalidHandle)?;
        if media.generation != generation {
            return Err(Error::StaleRevision);
        }
        Ok(media)
    }

    fn control(
        &mut self,
        (instance, generation): (u64, u64),
        command: media::Command,
        now_ms: u64,
        events: &mut Vec<PlaybackEvent>,
    ) -> Result<(), Error> {
        self.instance(instance, generation)?
            .player
            .command(command, now_ms)
            .map_err(media_error)?;
        let next = self.issue()?;
        self.instance(instance, generation)?.generation = next;
        events.push(self.event(Phase::Accepted, Some((instance, next)))?);
        Ok(())
    }

    fn open_media(
        &mut self,
        object: u64,
        duration_ms: u64,
        now_ms: u64,
    ) -> Result<(u64, u64), Error> {
        let object = item(self.snapshot.model().order(), object)?;
        if let Some(media) = self.media.iter().find(|media| media.object == object) {
            return Ok((media.id, media.generation));
        }
        if self.media.len() >= MAX_MEDIA {
            return Err(Error::ResourceLimit);
        }
        let page = self.slide()?.ok_or(Error::Conflict)?;
        let mut player =
            Player::open(&self.snapshot, page, object, duration_ms, None).map_err(media_error)?;
        let mut pages = match player.media().track {
            MediaTrack::Across(pages) => u64::from(pages),
            MediaTrack::Slide | MediaTrack::Narration => 1,
        };
        if let Some(at) = self.points.iter().position(|(id, _)| *id == object) {
            let (_, point) = self.points.swap_remove(at);
            player.recall(&point, now_ms).map_err(media_error)?;
            pages = u64::from(point.pages_left);
        }
        let id = self.issue()?;
        let generation = self.issue()?;
        self.media.push(Instance {
            id,
            generation,
            object,
            pages,
            player,
        });
        Ok((id, generation))
    }

    /// Ends media whose pages are over and gives the new page entry its own number.
    fn follow_page(&mut self, events: &mut Vec<PlaybackEvent>) -> Result<(), Error> {
        let exited = self.show.status() == session::Status::Exited;
        let turned = if exited {
            u64::MAX
        } else {
            let entries = self.show.visit().map_err(show_error)?;
            let turned = entries - self.entries;
            self.entries = entries;
            turned
        };
        if turned == 0 {
            return Ok(());
        }
        let mut over = Vec::new();
        self.media.retain_mut(|media| {
            media.pages = media.pages.saturating_sub(turned);
            if media.pages == 0 {
                over.push((media.id, media.generation));
            }
            media.pages != 0
        });
        for media in over {
            events.push(self.event(Phase::Ended, Some(media))?);
        }
        if !exited {
            self.page = self.issue()?;
        }
        Ok(())
    }

    fn tick_media(&mut self, now_ms: u64, events: &mut Vec<PlaybackEvent>) -> Result<(), Error> {
        for index in 0..self.media.len() {
            let player = &mut self.media[index].player;
            let before = player.status().state;
            let after = player
                .command(media::Command::Tick, now_ms)
                .map_err(media_error)?
                .state;
            if before != after && after == media::State::Ended {
                let media = (self.media[index].id, self.media[index].generation);
                events.push(self.event(Phase::Ended, Some(media))?);
            }
        }
        Ok(())
    }

    fn drive(
        &mut self,
        command: Command<'_>,
        now_ms: u64,
        events: &mut Vec<PlaybackEvent>,
    ) -> Result<(), Error> {
        let status = self.show.status();
        let result = self.show.command(command, now_ms);
        // A refused command may still have reached an automatic page turn.
        self.follow_page(events)?;
        self.tick_media(now_ms, events)?;
        let changed = result.map_err(show_error)?;
        if command != Command::Tick {
            events.push(self.event(Phase::Accepted, None)?);
        }
        let next = self.show.status();
        if next != status && matches!(next, session::Status::End | session::Status::Exited) {
            events.push(self.event(Phase::Ended, None)?);
        } else if changed && next != session::Status::Exited {
            events.push(self.event(Phase::FrameReady, None)?);
        }
        Ok(())
    }

    /// Applies one command. Events describe every effect, also when the command is refused.
    pub(super) fn command(
        &mut self,
        command: PlayCommand,
        now_ms: u64,
        events: &mut Vec<PlaybackEvent>,
    ) -> Result<(), Error> {
        let show = match command {
            PlayCommand::Start { .. } | PlayCommand::Restore { .. } => {
                return Err(Error::Conflict);
            }
            PlayCommand::Presented { page } => {
                if page != self.page {
                    return Err(Error::StaleRevision);
                }
                events.push(self.event(Phase::Presented, None)?);
                return Ok(());
            }
            PlayCommand::MediaPlay {
                object,
                duration_ms,
            } => {
                let media = self.open_media(object, duration_ms, now_ms)?;
                return self.control(media, media::Command::Play, now_ms, events);
            }
            PlayCommand::MediaPause {
                instance,
                generation,
            } => {
                return self.control(
                    (instance, generation),
                    media::Command::Pause,
                    now_ms,
                    events,
                );
            }
            PlayCommand::MediaResume {
                instance,
                generation,
            } => return self.control((instance, generation), media::Command::Play, now_ms, events),
            PlayCommand::MediaSeek {
                instance,
                generation,
                position_ms,
            } => {
                return self.control(
                    (instance, generation),
                    media::Command::Seek(position_ms),
                    now_ms,
                    events,
                );
            }
            PlayCommand::MediaStop {
                instance,
                generation,
            } => return self.control((instance, generation), media::Command::Stop, now_ms, events),
            PlayCommand::MediaPresented {
                instance,
                generation,
            } => {
                self.instance(instance, generation)?;
                events.push(self.event(Phase::Presented, Some((instance, generation)))?);
                return Ok(());
            }
            PlayCommand::MediaLost {
                instance,
                generation,
            } => {
                let media = self.instance(instance, generation)?;
                let request = media.player.request();
                media
                    .player
                    .fail(&request, media::Failure::DeviceUnavailable)
                    .map_err(media_error)?;
                let next = self.issue()?;
                self.instance(instance, generation)?.generation = next;
                events.push(self.event(Phase::Ended, Some((instance, next)))?);
                return Ok(());
            }
            PlayCommand::Tick => Command::Tick,
            PlayCommand::Advance => Command::Advance,
            PlayCommand::NextPage => Command::NextPage,
            PlayCommand::PreviousStep => Command::PreviousStep,
            PlayCommand::PreviousPage => Command::PreviousPage,
            PlayCommand::Jump { slide } => {
                Command::Jump(item(self.snapshot.model().slides(), slide)?)
            }
            PlayCommand::Pause => Command::Pause,
            PlayCommand::Resume => Command::Resume,
            PlayCommand::Exit => Command::Exit,
        };
        self.drive(show, now_ms, events)
    }
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        model_error(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc::model::{
        Document, Drawing, MediaKind, MediaSource, Model, Shape, SlideMedia, SlideSize,
    };

    fn deck() -> Snapshot {
        let document = Document::new(Model::default()).unwrap();
        document
            .edit(document.snapshot().unwrap().version(), |tx| {
                for index in 0..3 {
                    let slide = tx.insert_slide(index)?;
                    let drawing = Drawing {
                        left_emu: 0,
                        top_emu: 0,
                        width_emu: 100,
                        height_emu: 100,
                        shape: Shape::Rectangle,
                    };
                    let source = MediaSource::Embedded {
                        mime: "audio/wav".into(),
                        bytes: vec![index as u8 + 1; 8].into(),
                    };
                    let mut media = SlideMedia::new(MediaKind::Audio, source);
                    if index == 0 {
                        media.track = MediaTrack::Across(2);
                    }
                    tx.insert_slide_media(slide, drawing, media)?;
                }
                tx.set_slide_size(SlideSize {
                    width_emu: 12_192_000,
                    height_emu: 6_858_000,
                })?;
                Ok(())
            })
            .unwrap()
    }

    fn run(show: &mut Playback, command: PlayCommand, now: u64) -> Vec<PlaybackEvent> {
        let mut events = Vec::new();
        show.command(command, now, &mut events).unwrap();
        events
    }

    #[test]
    fn re_entering_a_page_gets_a_new_number_and_staying_keeps_it() {
        let mut show = Playback::start(&deck(), None, 1, 0, 10).unwrap();
        let first = show.state().unwrap();
        assert_eq!((first.page, first.slide), (11, Some(0)));
        run(&mut show, PlayCommand::Tick, 5);
        assert_eq!(show.state().unwrap().page, first.page);
        let events = run(&mut show, PlayCommand::Jump { slide: 0 }, 6);
        let again = show.state().unwrap();
        assert_eq!(again.slide, Some(0));
        assert_ne!(again.page, first.page);
        assert_eq!(
            events.iter().map(|event| event.phase).collect::<Vec<_>>(),
            [Phase::Accepted, Phase::FrameReady]
        );
        let mut events = Vec::new();
        assert!(matches!(
            show.command(PlayCommand::Presented { page: first.page }, 7, &mut events),
            Err(Error::StaleRevision)
        ));
        assert!(events.is_empty());
        let events = run(&mut show, PlayCommand::Presented { page: again.page }, 7);
        assert_eq!(events[0].phase, Phase::Presented);
    }

    #[test]
    fn audio_across_pages_keeps_its_instance_only_within_its_range() {
        let mut show = Playback::start(&deck(), None, 1, 0, 0).unwrap();
        run(
            &mut show,
            PlayCommand::MediaPlay {
                object: 0,
                duration_ms: 1000,
            },
            0,
        );
        let started = show.state().unwrap().media[0];
        assert_eq!(started.phase, MediaPhase::Playing);
        let events = run(&mut show, PlayCommand::NextPage, 100);
        assert!(events.iter().all(|event| event.media.is_none()));
        let carried = show.state().unwrap().media[0];
        assert_eq!(
            (carried.instance, carried.generation, carried.position_ms),
            (started.instance, started.generation, 100)
        );
        run(
            &mut show,
            PlayCommand::MediaPlay {
                object: 1,
                duration_ms: 1000,
            },
            100,
        );
        let events = run(&mut show, PlayCommand::NextPage, 200);
        assert_eq!(
            events
                .iter()
                .filter(|event| event.phase == Phase::Ended)
                .count(),
            2
        );
        assert!(show.state().unwrap().media.is_empty());
    }

    #[test]
    fn a_control_command_retires_the_older_generation() {
        let mut show = Playback::start(&deck(), None, 1, 0, 0).unwrap();
        let play = PlayCommand::MediaPlay {
            object: 0,
            duration_ms: 1000,
        };
        run(&mut show, play, 0);
        let first = show.state().unwrap().media[0];
        run(
            &mut show,
            PlayCommand::MediaSeek {
                instance: first.instance,
                generation: first.generation,
                position_ms: 500,
            },
            10,
        );
        let second = show.state().unwrap().media[0];
        assert_eq!(second.instance, first.instance);
        assert_ne!(second.generation, first.generation);
        assert_eq!(second.position_ms, 500);
        let mut events = Vec::new();
        for old in [
            PlayCommand::MediaPause {
                instance: first.instance,
                generation: first.generation,
            },
            PlayCommand::MediaLost {
                instance: first.instance,
                generation: first.generation,
            },
        ] {
            assert!(matches!(
                show.command(old, 20, &mut events),
                Err(Error::StaleRevision)
            ));
        }
        assert!(events.is_empty());
        assert!(matches!(
            show.media_bytes(first.instance, first.generation),
            Err(Error::StaleRevision)
        ));
        assert_eq!(
            show.media_bytes(second.instance, second.generation)
                .unwrap(),
            [1; 8]
        );
        run(
            &mut show,
            PlayCommand::MediaLost {
                instance: second.instance,
                generation: second.generation,
            },
            30,
        );
        assert_eq!(show.state().unwrap().media[0].phase, MediaPhase::Failed);
    }
}
