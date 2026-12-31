use std::collections::BTreeMap;
use std::sync::Arc;

use crate::timeline::{self, Frame, Timeline, Trigger};
use eoc_model::{
    Comment, CommentId, CommentTarget, CommentThread, Countdown, Model, ModelError, ObjectId,
    SlideId, SlideTransition, Snapshot, Version,
};

mod countdown;
mod cues;
mod output;
mod record;
mod score;
mod screen;
mod state;
use countdown::Clock;
pub use countdown::{Bell, Timer};
pub use cues::MediaCue;
pub use output::{Audience, AudiencePage, Overlay, Presenter, Review, Transition};
pub use record::{Checkpoint, CheckpointError, Restored};
use score::Feed;
pub use score::{
    MAX_SCORE_COLUMNS, MAX_SCORE_ROWS, ScorePlace, ScoreReport, ScoreRequest, ScoreSource,
    ScoreState, Scores,
};
pub use screen::{Cover, Picture, PictureError, Role, Stale, Surface};
pub use state::{ClickGroup, ShowId, ShowState, TimelineState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Model(ModelError),
    Timeline(timeline::Error),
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
    Object(ObjectId),
    Bookmark { media: ObjectId, name: &'a str },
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Playing,
    Paused,
    End,
    Exited,
}

#[derive(Clone, Copy)]
struct Position {
    index: usize,
    slide: SlideId,
}

struct Route {
    order: Vec<SlideId>,
    current: Option<Position>,
    history: Vec<Position>,
}

impl Route {
    fn new(model: &Model, start: Start<'_>) -> Result<Self> {
        let order = match start {
            Start::Custom(name) => model
                .custom_shows()
                .iter()
                .find(|show| show.name == name)
                .ok_or(Error::UnknownShow)?
                .slides
                .clone(),
            _ => model.slides().to_vec(),
        };
        let mut route = Self {
            order,
            current: None,
            history: Vec::new(),
        };
        route.current = Some(match start {
            Start::Current(slide) => {
                model.slide_settings(slide)?;
                Position {
                    index: route
                        .order
                        .iter()
                        .position(|&id| id == slide)
                        .ok_or(Error::WrongPage)?,
                    slide,
                }
            }
            _ => route
                .visible(model, 0..route.order.len())?
                .ok_or(Error::NoPages)?,
        });
        Ok(route)
    }

    fn visible(
        &self,
        model: &Model,
        indices: impl Iterator<Item = usize>,
    ) -> Result<Option<Position>> {
        for index in indices {
            let slide = self.order[index];
            if !model.slide_hidden(slide)? {
                return Ok(Some(Position { slide, index }));
            }
        }
        Ok(None)
    }

    fn next(&self, model: &Model) -> Result<Option<Position>> {
        let Some(current) = self.current else {
            return Ok(None);
        };
        self.visible(model, current.index + 1..self.order.len())
    }

    fn previous(&self, model: &Model) -> Result<Option<Position>> {
        if let Some(&last) = self.history.last() {
            return Ok(Some(last));
        }
        let end = self.current.map_or(self.order.len(), |p| p.index);
        self.visible(model, (0..end).rev())
    }

    fn jump(&self, model: &Model, slide: SlideId) -> Result<Position> {
        model.slide_settings(slide)?;
        let index = self
            .order
            .iter()
            .position(|&p| p == slide)
            .or_else(|| self.current.map(|p| p.index))
            .ok_or(Error::WrongPage)?;
        Ok(Position { index, slide })
    }
}

struct Playback {
    snapshot: Snapshot,
    mode: Mode,
    outputs: Option<Targets>,
    route: Route,
    timeline: Option<Timeline>,
    previous: Option<SlideId>,
    last_ms: u64,
    elapsed: u64,
    entered: u64,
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
    media: cues::Cues,
    visit: u64,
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
        snapshot.model().check_complete()?;
        let route = Route::new(snapshot.model(), start)?;
        let page = route.current.ok_or(Error::NoPages)?.slide;
        let timeline = Timeline::new(snapshot, page)?;
        let mut state = Playback {
            snapshot: snapshot.clone(),
            mode,
            outputs: Some(targets.isolated()),
            route,
            timeline: Some(timeline),
            previous: None,
            last_ms: now_ms,
            elapsed: 0,
            entered: 0,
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
            media: cues::Cues::new(snapshot.model(), page)?,
            visit: 1,
        };
        state.schedule()?;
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
        Ok(self.live.as_mut().ok_or(Error::Exited)?.media.take())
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

    fn change(&mut self, next: Option<Position>, at: u64, back: bool) -> Result<()> {
        let mut timeline = next
            .map(|p| Timeline::new(&self.snapshot, p.slide))
            .transpose()?;
        let clicks = cues::clicks(self.model(), next.map(|p| p.slide))?;
        if back {
            if let Some(time) = &mut timeline {
                time.finish_main_sequence()?;
            }
            self.route.history.pop();
        } else if let Some(current) = self.route.current {
            self.route
                .history
                .try_reserve(1)
                .map_err(|_| Error::Limit)?;
            self.route.history.push(current);
        }
        self.previous = if back { None } else { self.page() };
        self.route.current = next;
        self.visit = self.visit.checked_add(1).ok_or(Error::Limit)?;
        self.media.turn(self.page(), clicks, back);
        self.entered = at;
        self.auto_at = None;
        self.timeline = timeline;
        self.laser = None;
        eprintln!(
            "stage=show_turn slide={:?} elapsed_ms={at} reverse={back}",
            self.page()
        );
        Ok(())
    }

    fn transition(&self) -> Result<Option<SlideTransition>> {
        if self.previous.is_none() {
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
        Ok((self.elapsed - self.entered).saturating_sub(self.duration()?))
    }

    fn schedule(&mut self) -> Result<bool> {
        let mut advanced = false;
        while let (Some(page), Some(timeline)) = (self.page(), &self.timeline) {
            let Some(wait) = self.model().slide_transition(page)?.advance_after_ms else {
                break;
            };
            let Some(end) = timeline.timed_end_ms()? else {
                break;
            };
            let due = self
                .entered
                .checked_add(self.duration()?)
                .and_then(|t| t.checked_add(end))
                .and_then(|t| t.checked_add(u64::from(wait)))
                .ok_or(Error::Limit)?;
            if self.elapsed < due {
                break;
            }
            let next = self.route.next(self.model())?;
            self.change(next, due, false)?;
            self.auto_at = Some(due);
            advanced = true;
        }
        Ok(advanced)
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
                    | Command::Object(_)
                    | Command::Bookmark { .. }
            )
        {
            self.auto_at = None;
            return Ok(true);
        }
        match command {
            Command::PreviousPage | Command::PreviousStep => {
                let time = self.page_time()?;
                if command == Command::PreviousStep && self.media.withdraw() {
                    return Ok(true);
                }
                if command == Command::PreviousStep
                    && let Some(timeline) = &mut self.timeline
                    && timeline.previous_step(time)?
                {
                    return Ok(true);
                }
                let Some(previous) = self.route.previous(self.model())? else {
                    return Ok(false);
                };
                self.change(Some(previous), self.elapsed, true)?;
            }
            Command::Jump(slide) => {
                let pos = self.route.jump(self.model(), slide)?;
                self.change(Some(pos), self.elapsed, false)?;
            }
            Command::NextPage | Command::Advance => {
                let page = self.page().ok_or(Error::Ended)?;
                if command == Command::Advance {
                    if self.trigger(Trigger::Advance)? || self.media.advance() {
                        return Ok(true);
                    }
                    if !self.model().slide_transition(page)?.on_click() {
                        let time = self.page_time()?;
                        let timeline = self.timeline.as_mut().ok_or(Error::Ended)?;
                        return Ok(timeline.release(time)?);
                    }
                }
                self.change(self.route.next(self.model())?, self.elapsed, false)?;
            }
            Command::Object(id) => {
                self.check_target(id)?;
                if self.trigger(Trigger::Object(id))? {
                    return Ok(true);
                }
                let Some(page) = self.model().slide_link(id)? else {
                    return Ok(false);
                };
                self.change(
                    Some(self.route.jump(self.model(), page)?),
                    self.elapsed,
                    false,
                )?;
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
