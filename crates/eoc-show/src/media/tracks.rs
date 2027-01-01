//! Every sound and video of one show, on one host clock. Black screens do not reach this layer.
use std::collections::BTreeMap;

use eoc_model::{MediaKind, MediaTrack, SlideId, SlideMedia, Snapshot, TransitionSound};

use super::calls::{Made, Waiting};
use super::*;
use crate::session::{self, MediaCue, Show};

type Result<T> = std::result::Result<T, Fault>;

/// What the host has to open and start after following the show.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub start: Vec<ObjectId>,
    /// The sound of the transition into the current page.
    pub sound: bool,
    pub stopped: Vec<Voice>,
    /// Bookmarks that stopped or paused media passed since its last tick, for
    /// `Show::pass_bookmarks`.
    pub passed: Vec<(Voice, Status)>,
}

impl Turn {
    /// Takes note of what a track still played before it ended here.
    pub(super) fn stop(
        &mut self,
        id: ObjectId,
        mut player: Player,
        now_ms: u64,
    ) -> session::Result<()> {
        let status = player
            .command(Command::Tick, now_ms)
            .map_err(|error| refused(error.reason))?;
        self.pass(id, status);
        self.stopped.push(Voice::Object(id));
        Ok(())
    }

    pub(super) fn pass(&mut self, id: ObjectId, status: Status) {
        if !status.crossings.is_empty() {
            self.passed.push((Voice::Object(id), status));
        }
    }
}

pub(super) fn refused(reason: Failure) -> session::Error {
    match reason {
        Failure::InvalidTime => session::Error::InvalidTime,
        _ => session::Error::Limit,
    }
}

struct Sound {
    page: SlideId,
    reel: Reel,
    held: bool,
}

pub struct Tracks {
    snapshot: Snapshot,
    page: Option<SlideId>,
    pub(super) entries: BTreeMap<ObjectId, Player>,
    /// Clips the page has asked for that the host has not opened yet.
    pub(super) waiting: BTreeMap<ObjectId, Waiting>,
    sound: Option<Sound>,
    sound_due: bool,
    narration: bool,
    paused: bool,
    last_ms: u64,
}

impl Tracks {
    pub fn new(snapshot: &Snapshot, now_ms: u64) -> Self {
        Self {
            snapshot: snapshot.clone(),
            page: None,
            entries: BTreeMap::new(),
            waiting: BTreeMap::new(),
            sound: None,
            sound_due: false,
            narration: true,
            paused: false,
            last_ms: now_ms,
        }
    }

    /// Leaves recorded narration out of the show without changing the document.
    pub fn without_narration(mut self) -> Self {
        self.narration = false;
        self
    }

    pub fn page(&self) -> Option<SlideId> {
        self.page
    }

    pub fn player(&self, object: ObjectId) -> Option<&Player> {
        self.entries.get(&object)
    }

    /// Everything `Show::checkpoint` has to record. A transition sound is not replayed later.
    pub fn players(&self) -> impl Iterator<Item = &Player> {
        self.entries.values()
    }

    /// Continues on the page of a restored show without starting anything.
    pub fn restore(snapshot: &Snapshot, show: &Show, now_ms: u64) -> session::Result<Self> {
        if show.version()? != snapshot.version() {
            return Err(eoc_model::ModelError::WrongDocument.into());
        }
        Ok(Self {
            page: show.current()?,
            paused: show.status() == session::Status::Paused,
            ..Self::new(snapshot, now_ms)
        })
    }

    /// Puts a reopened player back on its track. It plays on when the show does.
    pub fn recall(&mut self, mut player: Player, point: &Point, now_ms: u64) -> Result<Status> {
        let across = matches!(player.media().track, MediaTrack::Across(_));
        if player.version() != self.snapshot.version()
            || self.page.is_none()
            || Some(player.page()) != self.page && !across
            || self.entries.contains_key(&player.object())
        {
            return Err(player.error(Failure::Stale).into());
        }
        player.recall(point, now_ms)?;
        let status = player.hold(self.paused, now_ms)?;
        let status = status.unwrap_or_else(|| player.status());
        self.entries.insert(player.object(), player);
        Ok(status)
    }

    fn clock(&mut self, now_ms: u64) -> session::Result<()> {
        if now_ms < self.last_ms {
            return Err(session::Error::InvalidTime);
        }
        self.last_ms = now_ms;
        Ok(())
    }

    fn clear(&mut self) -> Vec<Voice> {
        let mut stopped: Vec<_> = std::mem::take(&mut self.entries)
            .into_keys()
            .map(Voice::Object)
            .collect();
        if self.sound.take().is_some() {
            stopped.push(Voice::Transition);
        }
        self.waiting.clear();
        self.sound_due = false;
        self.page = None;
        stopped
    }

    /// Applies the page turns, clicks, pause state and exit of the show, once after each command.
    pub fn follow(&mut self, show: &mut Show, now_ms: u64) -> session::Result<Turn> {
        self.clock(now_ms)?;
        if show.status() == session::Status::Exited {
            return Ok(Turn {
                stopped: self.clear(),
                ..Turn::default()
            });
        }
        if show.version()? != self.snapshot.version() {
            return Err(eoc_model::ModelError::WrongDocument.into());
        }
        self.narration &= show.setup()?.narration;
        let mut turn = Turn::default();
        for cue in show.take_media_cues()? {
            match cue {
                MediaCue::Turn { page, reverse } => {
                    turn.start.clear();
                    self.turn(page, reverse, now_ms, &mut turn)?;
                }
                MediaCue::Call {
                    object,
                    call,
                    rewind,
                    ago_ms,
                } => {
                    let media = self.snapshot.model().slide_media(object)?;
                    if self.narration || media.is_none_or(|m| m.track != MediaTrack::Narration) {
                        let made = Made {
                            object,
                            call,
                            rewind,
                            at_ms: now_ms.saturating_sub(ago_ms),
                        };
                        self.make(&made, now_ms, &mut turn)?;
                    }
                }
            }
        }
        turn.sound = self.sound_due;
        self.set_paused(show.status() == session::Status::Paused, now_ms, &mut turn)?;
        Ok(turn)
    }

    fn turn(
        &mut self,
        page: Option<SlideId>,
        reverse: bool,
        now_ms: u64,
        turn: &mut Turn,
    ) -> session::Result<()> {
        let Some(page) = page else {
            for (id, player) in std::mem::take(&mut self.entries) {
                turn.stop(id, player, now_ms)?;
            }
            turn.stopped.extend(self.clear());
            return Ok(());
        };
        let model = self.snapshot.model();
        let action = model.slide_sound(page)?.filter(|_| !reverse);
        let silence = action == Some(&TransitionSound::Stop);
        self.sound_due = matches!(action, Some(TransitionSound::Play { .. }));
        for (id, mut player) in std::mem::take(&mut self.entries) {
            player.pages_left = player.pages_left.saturating_sub(1);
            let keep = player.pages_left > 0
                && !silence
                && matches!(player.reel.state(), State::Playing | State::Paused);
            if keep {
                player.carried = true;
                self.entries.insert(id, player);
            } else {
                turn.stop(id, player, now_ms)?;
            }
        }
        if action.is_some() && self.sound.take().is_some() {
            turn.stopped.push(Voice::Transition);
        }
        self.waiting.clear();
        self.page = Some(page);
        Ok(())
    }

    fn set_paused(&mut self, paused: bool, now_ms: u64, turn: &mut Turn) -> session::Result<()> {
        if self.paused == paused {
            return Ok(());
        }
        self.paused = paused;
        for (&id, player) in &mut self.entries {
            if let Some(status) = player
                .hold(paused, now_ms)
                .map_err(|error| refused(error.reason))?
            {
                turn.pass(id, status);
            }
        }
        if let Some(sound) = &mut self.sound {
            let command = if paused {
                sound.held = sound.reel.state() == State::Playing;
                Command::Pause
            } else if std::mem::take(&mut sound.held) {
                Command::Play
            } else {
                Command::Tick
            };
            sound
                .reel
                .command(command, now_ms)
                .map_err(|_| session::Error::Limit)?;
        }
        Ok(())
    }

    /// Starts an opened player where the page asked for it, which can be paused already.
    /// None means that this instance is already on a track.
    pub fn play(&mut self, mut player: Player, now_ms: u64) -> Result<Option<Status>> {
        let object = player.object();
        if player.version() != self.snapshot.version() || Some(player.page()) != self.page {
            return Err(player.error(Failure::Stale).into());
        }
        if self
            .entries
            .get(&object)
            .is_some_and(|player| !matches!(player.reel.state(), State::Failed(_)))
        {
            return Ok(None);
        }
        let status = if let Some(waiting) = self.waiting.remove(&object) {
            player.begin(&waiting, self.paused, now_ms)?
        } else {
            let status = player.command(self.first(), now_ms)?;
            player.held = self.paused;
            status
        };
        let media = player.media();
        if media.kind == MediaKind::Audio
            && self
                .sound
                .as_ref()
                .is_some_and(|s| s.reel.media.loop_playback)
        {
            self.sound = None;
        }
        self.entries.insert(object, player);
        Ok(Some(status))
    }

    fn first(&self) -> Command {
        if self.paused {
            Command::Tick
        } else {
            Command::Play
        }
    }

    /// Starts the sound that the last page turn asked for, at most once.
    pub fn start_sound(
        &mut self,
        duration_ms: u64,
        local: Option<&LocalMedia>,
        now_ms: u64,
    ) -> Result<Status> {
        let page = self.page.ok_or(self.gone(Voice::Transition))?;
        let fault = |reason| transition(page, reason);
        if !self.sound_due {
            return Err(fault(Failure::Stale));
        }
        let Ok(Some(TransitionSound::Play { source, looped, .. })) =
            self.snapshot.model().slide_sound(page)
        else {
            return Err(fault(Failure::Missing));
        };
        let data = bytes(&self.snapshot, page, Voice::Transition, source, local).map_err(fault)?;
        let mut media = SlideMedia::new(MediaKind::Audio, source.clone());
        media.loop_playback = *looped;
        let mut reel = Reel::new(media, data, duration_ms).map_err(fault)?;
        let status = reel.command(self.first(), now_ms).map_err(fault)?;
        self.sound_due = false;
        self.sound = Some(Sound {
            page,
            reel,
            held: self.paused,
        });
        Ok(status)
    }

    /// Drops the pending sound when its data cannot be opened, so the page goes on without it.
    pub fn skip_sound(&mut self, reason: Failure) -> Option<Fault> {
        let page = self.page.filter(|_| self.sound_due)?;
        self.sound_due = false;
        eprintln!("stage=show_sound page={page:?} code={reason:?}");
        Some(transition(page, reason))
    }

    fn entry(&mut self, object: ObjectId) -> Result<&mut Player> {
        let gone = self.gone(Voice::Object(object));
        self.entries.get_mut(&object).ok_or(gone)
    }

    pub fn command(&mut self, object: ObjectId, command: Command, now_ms: u64) -> Result<Status> {
        let paused = self.paused;
        let player = self.entry(object)?;
        if command == Command::Play && paused {
            if let State::Failed(reason) = player.reel.state() {
                return Err(player.error(reason).into());
            }
            player.held = true;
            return Ok(player.command(Command::Tick, now_ms)?);
        }
        Ok(player.command(command, now_ms)?)
    }

    /// Clicking the media itself plays or pauses it. None means that the host has to open it first.
    pub fn toggle(&mut self, object: ObjectId, now_ms: u64) -> Result<Option<Status>> {
        let Some(player) = self.entries.get(&object) else {
            return Ok(None);
        };
        let command = if player.running() {
            Command::Pause
        } else {
            Command::Play
        };
        self.command(object, command, now_ms).map(Some)
    }

    pub fn select_caption(&mut self, object: ObjectId, track: Option<usize>) -> Result<()> {
        Ok(self.entry(object)?.select_caption(track)?)
    }

    pub fn request(&self, voice: Voice) -> Option<Request> {
        match voice {
            Voice::Object(id) => Some(self.entries.get(&id)?.request()),
            Voice::Transition => Some(self.sound.as_ref()?.reel.request()),
        }
    }

    pub fn data(&self, voice: Voice) -> Option<&[u8]> {
        match voice {
            Voice::Object(id) => Some(self.entries.get(&id)?.data()),
            Voice::Transition => Some(&self.sound.as_ref()?.reel.data),
        }
    }

    fn gone(&self, voice: Voice) -> Fault {
        let model = self.snapshot.model();
        let page = match voice {
            Voice::Object(id) => model.slide_of(id).ok().flatten(),
            Voice::Transition => self.page,
        };
        Fault {
            page,
            voice,
            reason: Failure::Stale,
        }
    }

    pub fn presentation_offset_us(
        &self,
        voice: Voice,
        request: &Request,
        pts_us: i64,
        origin_us: i64,
    ) -> Result<Option<i64>> {
        match voice {
            Voice::Object(id) => {
                let player = self.entries.get(&id).ok_or_else(|| self.gone(voice))?;
                Ok(player.presentation_offset_us(request, pts_us, origin_us)?)
            }
            Voice::Transition => {
                let sound = self.sound.as_ref().ok_or_else(|| self.gone(voice))?;
                sound
                    .reel
                    .offset_us(request, pts_us, origin_us)
                    .map_err(|reason| transition(sound.page, reason))
            }
        }
    }

    pub fn report(
        &mut self,
        voice: Voice,
        request: &Request,
        feedback: Feedback,
        now_ms: u64,
    ) -> Result<Status> {
        let gone = self.gone(voice);
        match voice {
            Voice::Object(id) => {
                let player = self.entries.get_mut(&id).ok_or(gone)?;
                Ok(player.report(request, feedback, now_ms)?)
            }
            Voice::Transition => {
                let sound = self.sound.as_mut().ok_or(gone)?;
                sound
                    .reel
                    .report(request, feedback, now_ms)
                    .map_err(|reason| transition(sound.page, reason))
            }
        }
    }

    /// Records a failure for one voice. The other tracks and the show keep running.
    pub fn fail(&mut self, voice: Voice, request: &Request, reason: Failure) -> Result<Fault> {
        let gone = self.gone(voice);
        match voice {
            Voice::Object(id) => {
                let player = self.entries.get_mut(&id).ok_or(gone)?;
                Ok(player.fail(request, reason)?.into())
            }
            Voice::Transition => {
                let sound = self.sound.as_mut().ok_or(gone)?;
                let page = sound.page;
                sound
                    .reel
                    .fail(request, reason)
                    .map_err(|code| transition(page, code))?;
                self.sound = None;
                eprintln!("stage=show_sound page={page:?} code={reason:?}");
                Ok(transition(page, reason))
            }
        }
    }

    /// Voids all output after the audio device or display changed, without moving any position.
    pub fn reopen(&mut self, now_ms: u64) -> Result<()> {
        for player in self.entries.values_mut() {
            player.command(Command::Reopen, now_ms)?;
        }
        if let Some(sound) = &mut self.sound {
            sound
                .reel
                .command(Command::Reopen, now_ms)
                .map_err(|reason| transition(sound.page, reason))?;
        }
        Ok(())
    }

    /// Samples every voice. Tracks that ended away from their own page are released.
    pub fn tick(&mut self, now_ms: u64) -> Result<Vec<(Voice, Status)>> {
        let mut output = Vec::new();
        for (&id, player) in &mut self.entries {
            output.push((Voice::Object(id), player.command(Command::Tick, now_ms)?));
        }
        let page = self.page;
        self.entries
            .retain(|_, player| Some(player.page()) == page || player.reel.state() != State::Ended);
        if let Some(sound) = &mut self.sound {
            let status = sound
                .reel
                .command(Command::Tick, now_ms)
                .map_err(|reason| transition(sound.page, reason))?;
            if status.state == State::Ended {
                self.sound = None;
            }
            output.push((Voice::Transition, status));
        }
        self.last_ms = self.last_ms.max(now_ms);
        Ok(output)
    }
}

fn transition(page: SlideId, reason: Failure) -> Fault {
    Fault {
        page: Some(page),
        voice: Voice::Transition,
        reason,
    }
}
