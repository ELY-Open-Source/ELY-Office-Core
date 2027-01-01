use std::collections::BTreeMap;
use std::sync::Arc;

use crate::timeline::{self, Frame, Timeline, Trigger};
use eoc_model::{
    Comment, CommentId, CommentTarget, CommentThread, Countdown, Model, ModelError, ObjectId,
    ShowAction, ShowSetup, SlideId, SlideTransition, Snapshot, Version,
};

mod countdown;
mod cues;
mod input;
mod navigation;
mod output;
mod record;
mod score;
mod screen;
mod state;
use countdown::Clock;
pub use countdown::{Bell, Timer};
pub use cues::MediaCue;
pub use input::{Click, Input, Key, Response};
use navigation::{Caller, Left, Position, Route};
pub use output::{Audience, AudiencePage, Overlay, Presenter, Review, Transition};
pub use record::{Checkpoint, CheckpointError, Restored};
use score::Feed;
pub use score::{
    MAX_SCORE_COLUMNS, MAX_SCORE_ROWS, ScorePlace, ScoreReport, ScoreRequest, ScoreSource,
    ScoreState, Scores,
};
pub use screen::{AudienceScene, Cover, Pages, Picture, PictureError, Role, Stale, Surface};
pub use state::{ClickGroup, ShowId, ShowState, TimelineState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Model(ModelError),
    Timeline(timeline::Error),
    Render(eoc_render::RenderError),
    NoPages,
    UnknownShow,
    InvalidTime,
    InvalidPointer,
    WrongPage,
    WrongDisplay,
    NoTimer,
    NoScoreboard,
    Unauthorized,
    InvalidScores,
    StaleScores,
    InvalidCheckpoint,
    /// The pages differ from those the checkpoint was made on.
    WrongCheckpoint,
    Paused,
    Restricted,
    Ended,
    Exited,
    Limit,
}

impl From<ModelError> for Error {
    fn from(value: ModelError) -> Self {
        Self::Model(value)
    }
}
impl From<timeline::Error> for Error {
    fn from(value: timeline::Error) -> Self {
        Self::Timeline(value)
    }
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Fullscreen,
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start<'a> {
    Beginning,
    Current(SlideId),
    Custom(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets {
    pub audience: u64,
    pub presenter: Option<u64>,
}

impl Targets {
    fn isolated(mut self) -> Self {
        self.presenter = self.presenter.filter(|&id| id != self.audience);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Command<'a> {
    Tick,
    Advance,
    NextPage,
    PreviousStep,
    PreviousPage,
    Jump(SlideId),
    Action(&'a ShowAction),
    Return,
    /// Like `Input::Activate`, which also names a media object that has to be toggled.
    Object(ObjectId),
    Bookmark {
        media: ObjectId,
        name: &'a str,
    },
    Black(bool),
    Pointer(Option<[f32; 2]>),
    ToggleTimer,
    ResetTimer,
    FocusTimer(bool),
    PlaceScores(ScorePlace),
    Pause,
    Resume,
    Detach,
    Bind(Targets),
    Exit,
}

impl Command<'_> {
    // A kiosk answers only authored links, its own clock and the operator's display and exit.
    fn kiosk(&self) -> bool {
        matches!(
            self,
            Self::Tick
                | Self::Resume
                | Self::Object(_)
                | Self::Bookmark { .. }
                | Self::ToggleTimer
                | Self::ResetTimer
                | Self::FocusTimer(_)
                | Self::Detach
                | Self::Bind(_)
                | Self::Exit
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Playing,
    Paused,
    End,
    Exited,
}

struct Playback {
    snapshot: Snapshot,
    setup: ShowSetup,
    mode: Mode,
    outputs: Option<Targets>,
    route: Route,
    timeline: Option<Timeline>,
    /// The page the running transition comes from.
    left: Option<Left>,
    last_ms: u64,
    elapsed: u64,
    entered: u64,
    touched: u64,
    /// Counts page entries.
    visit: u64,
    auto_at: Option<u64>,
    paused: bool,
    interrupted: bool,
    black: bool,
    laser: Option<[f32; 2]>,
    clocks: BTreeMap<u64, Clock>,
    place: ScorePlace,
    focus: BTreeMap<SlideId, bool>,
    feeds: BTreeMap<SlideId, Feed>,
    binding: Arc<()>,
    lost: Option<Arc<()>>,
    generation: u64,
    /// Older frames may show scores that are no longer allowed.
    withdrawn: u64,
    media: Vec<MediaCue>,
}

pub struct Show {
    id: ShowId,
    live: Option<Playback>,
}

impl Show {
    pub fn new(
        snapshot: &Snapshot,
        start: Start<'_>,
        mode: Mode,
        targets: Targets,
        now_ms: u64,
    ) -> Result<Self> {
        let setup = snapshot.model().show_setup().clone();
        Self::with_setup(snapshot, start, setup, mode, targets, now_ms)
    }

    /// Overrides the saved show options for this session only.
    pub fn with_setup(
        snapshot: &Snapshot,
        start: Start<'_>,
        setup: ShowSetup,
        mode: Mode,
        targets: Targets,
        now_ms: u64,
    ) -> Result<Self> {
        snapshot.model().check_complete()?;
        let route = Route::new(snapshot.model(), start, &setup)?;
        let page = route.current.ok_or(Error::NoPages)?.slide;
        let mut state = Playback {
            snapshot: snapshot.clone(),
            setup,
            mode,
            outputs: Some(targets.isolated()),
            route,
            timeline: None,
            left: None,
            last_ms: now_ms,
            elapsed: 0,
            entered: 0,
            touched: 0,
            visit: 1,
            auto_at: None,
            paused: false,
            interrupted: false,
            black: false,
            laser: None,
            clocks: BTreeMap::new(),
            place: ScorePlace::default(),
            focus: BTreeMap::new(),
            feeds: BTreeMap::new(),
            binding: Arc::new(()),
            lost: None,
            generation: 0,
            withdrawn: 0,
            media: vec![MediaCue::Turn {
                page: Some(page),
                reverse: false,
            }],
        };
        state.timeline = Some(state.open(page)?);
        state.schedule()?;
        state.gather(state.elapsed)?;
        eprintln!(
            "stage=show_start revision={} mode={mode:?} slide={page:?}",
            snapshot.version().revision
        );
        Ok(Self {
            id: ShowId::new()?,
            live: Some(state),
        })
    }

    fn state(&self) -> Result<&Playback> {
        self.live.as_ref().ok_or(Error::Exited)
    }

    pub fn status(&self) -> Status {
        match &self.live {
            None => Status::Exited,
            Some(s) if s.paused => Status::Paused,
            Some(s) if s.route.current.is_none() => Status::End,
            Some(_) => Status::Playing,
        }
    }

    pub fn version(&self) -> Result<Version> {
        Ok(self.state()?.snapshot.version())
    }
    pub fn mode(&self) -> Result<Mode> {
        Ok(self.state()?.mode)
    }
    pub fn targets(&self) -> Result<Option<Targets>> {
        Ok(self.state()?.outputs)
    }
    pub fn current(&self) -> Result<Option<SlideId>> {
        Ok(self.state()?.page())
    }
    /// Hands over what the media tracks have to follow, oldest first.
    pub fn take_media_cues(&mut self) -> Result<Vec<MediaCue>> {
        let live = self.live.as_mut().ok_or(Error::Exited)?;
        Ok(std::mem::take(&mut live.media))
    }
    /// Counts page entries, so entering the same page again is told apart from staying on it.
    pub fn visit(&self) -> Result<u64> {
        Ok(self.state()?.visit)
    }
    pub fn elapsed_ms(&self) -> Result<u64> {
        Ok(self.state()?.elapsed)
    }

    pub fn command(&mut self, command: Command<'_>, now_ms: u64) -> Result<bool> {
        if command == Command::Exit {
            let live = self.live.take().ok_or(Error::Exited)?;
            eprintln!(
                "stage=show_exit revision={} elapsed_ms={}",
                live.snapshot.version().revision,
                live.elapsed
            );
            return Ok(true);
        }
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        let elapsed = state.elapsed;
        let result = state.apply(command, now_ms);
        state.gather(state.elapsed)?;
        if result != Ok(false) || elapsed != state.elapsed {
            state.renew()?;
        }
        result
            .inspect_err(|code| eprintln!("stage=show_input page={:?} code={code:?}", state.page()))
    }
}

impl Playback {
    fn model(&self) -> &Model {
        self.snapshot.model()
    }
    fn renew(&mut self) -> Result<()> {
        self.generation = self.generation.checked_add(1).ok_or(Error::Limit)?;
        Ok(())
    }
    fn page(&self) -> Option<SlideId> {
        self.route.current.map(|p| p.slide)
    }

    fn transition(&self) -> Result<Option<SlideTransition>> {
        if self.left.is_none() {
            return Ok(None);
        }
        self.page()
            .map(|id| {
                self.model()
                    .slide_transition(id)
                    .copied()
                    .map_err(Error::from)
            })
            .transpose()
    }

    fn duration(&self) -> Result<u64> {
        Ok(u64::from(
            self.transition()?
                .and_then(SlideTransition::effective_duration_ms)
                .unwrap_or(0),
        ))
    }

    fn page_time(&self) -> Result<u64> {
        Ok(self.shown_ms(self.elapsed)?.unwrap_or(0))
    }

    /// Time on the page once its transition has ended. None while the transition still runs.
    fn shown_ms(&self, at: u64) -> Result<Option<u64>> {
        Ok((at - self.entered).checked_sub(self.duration()?))
    }

    /// Collects the media calls that the current page made until this show time.
    fn gather(&mut self, at: u64) -> Result<()> {
        let Some(now) = self.shown_ms(at)? else {
            return Ok(());
        };
        let late = self.elapsed - at;
        if let Some(timeline) = &mut self.timeline {
            for due in timeline.take_calls(now) {
                self.media.push(MediaCue::Call {
                    object: due.object,
                    call: due.call,
                    rewind: due.rewind,
                    ago_ms: now - due.at_ms + late,
                });
            }
        }
        Ok(())
    }

    fn apply(&mut self, command: Command<'_>, now: u64) -> Result<bool> {
        if matches!(command, Command::Detach | Command::Bind(_)) {
            self.revoke();
            self.laser = None;
            self.interrupted |= !self.paused;
            if now < self.last_ms {
                self.paused = true;
                self.collect_bells()?;
                return Err(Error::InvalidTime);
            }
            let delta = now - self.last_ms;
            self.last_ms = now;
            let running = !self.paused;
            self.paused = true;
            if running {
                self.elapsed = self.elapsed.checked_add(delta).ok_or(Error::Limit)?;
                self.schedule()?;
            }
            self.collect_bells()?;
            if let Command::Bind(targets) = command {
                self.outputs = Some(targets.isolated());
            }
            return Ok(true);
        }
        let delta = now.checked_sub(self.last_ms).ok_or(Error::InvalidTime)?;
        self.last_ms = now;
        let mut due = false;
        if !self.paused {
            self.elapsed = self.elapsed.checked_add(delta).ok_or(Error::Limit)?;
            due = self.schedule()?;
        }
        match command {
            Command::Tick => return Ok(!self.paused && delta > 0 || due),
            _ if self.kiosk() && !command.kiosk() => {
                return if command == Command::Advance {
                    Ok(false)
                } else {
                    Err(Error::Restricted)
                };
            }
            Command::Resume => {
                if self.outputs.is_none() {
                    return Err(Error::WrongDisplay);
                }
                let changed = self.paused;
                self.paused = false;
                self.interrupted = false;
                return Ok(changed || delta > 0);
            }
            Command::Pause => {
                let changed = !self.paused;
                self.paused = true;
                self.interrupted = false;
                return Ok(changed);
            }
            Command::Black(value) => {
                self.black = value;
                return Ok(true);
            }
            Command::PlaceScores(place) => {
                self.place = place;
                return Ok(true);
            }
            Command::FocusTimer(ahead) => {
                let page = self.page().ok_or(Error::Ended)?;
                if self.model().slide_settings(page)?.timer.is_none() {
                    return Err(Error::NoTimer);
                }
                self.focus.insert(page, ahead);
                return Ok(true);
            }
            _ if self.paused => return Err(Error::Paused),
            _ => {}
        }
        if self.auto_at == Some(self.elapsed)
            && matches!(
                command,
                Command::Advance
                    | Command::NextPage
                    | Command::Action(_)
                    | Command::Object(_)
                    | Command::Bookmark { .. }
            )
        {
            self.auto_at = None;
            return Ok(true);
        }
        self.touched = self.elapsed;
        match command {
            Command::PreviousPage | Command::PreviousStep => {
                let time = self.page_time()?;
                if command == Command::PreviousStep
                    && let Some(timeline) = &mut self.timeline
                    && timeline.previous_step(time)?
                {
                    return Ok(true);
                }
                return self.previous_page();
            }
            Command::Jump(slide) => {
                self.go_to(slide)?;
            }
            Command::Action(action) => return self.perform(action),
            Command::Return => return self.leave_custom(),
            Command::NextPage | Command::Advance => {
                if command == Command::Advance
                    && let Some(page) = self.page()
                {
                    if self.trigger(Trigger::Advance)? {
                        return Ok(true);
                    }
                    if !self.click_turns(page)? {
                        let time = self.page_time()?;
                        let timeline = self.timeline.as_mut().ok_or(Error::Ended)?;
                        return Ok(timeline.release(time)?);
                    }
                }
                self.next_page()?;
            }
            Command::Object(id) => {
                return Ok(self.activate(id)? != Response::Ignored);
            }
            Command::Bookmark { media, name } => {
                self.check_target(media)?;
                return self.trigger(Trigger::Bookmark { media, name });
            }
            Command::Pointer(position) => {
                self.page().ok_or(Error::Ended)?;
                if position.is_some_and(|p| p.into_iter().any(|v| !(0.0..=1.).contains(&v))) {
                    return Err(Error::InvalidPointer);
                }
                self.laser = position;
            }
            Command::ToggleTimer | Command::ResetTimer => {
                let timer = self
                    .model()
                    .slide_settings(self.page().ok_or(Error::Ended)?)?
                    .timer
                    .ok_or(Error::NoTimer)?;
                if command == Command::ResetTimer {
                    self.clocks.remove(&timer.id);
                } else {
                    self.clocks
                        .entry(timer.id)
                        .or_default()
                        .toggle(self.elapsed, timer);
                }
            }
            _ => unreachable!(),
        }
        Ok(true)
    }

    fn trigger(&mut self, event: Trigger<'_>) -> Result<bool> {
        let time = self.page_time()?;
        Ok(self
            .timeline
            .as_mut()
            .ok_or(Error::Ended)?
            .trigger(event, time)?)
    }

    fn check_target(&self, id: ObjectId) -> Result<()> {
        if self.model().slide_of(id)? != Some(self.page().ok_or(Error::Ended)?)
            || !self.model().slide_object_visible(id)?
        {
            return Err(Error::WrongPage);
        }
        Ok(())
    }
}
