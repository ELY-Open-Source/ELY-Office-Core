//! A record of progress through one presentation. Pages and objects are stored by position.
use std::collections::VecDeque;

use super::*;
use crate::media::{Player, Point, State};
use crate::timeline::{Mark, Step};
use eoc_model::{
    AnimationBranch, AnimationBuild, AnimationClock, AnimationEffect, AnimationSplit,
    AnimationStart, MediaCall, Object, Shape, ShowKind, ShowPages, SlideAnimation,
    TransitionEffect,
};

const MAGIC: &[u8; 8] = b"EOCSHOW2";
const WORD: usize = size_of::<u64>();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckpointError {
    UnknownFormat,
    Damaged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ClockMark {
    page: u64,
    spent: u64,
    started: Option<u64>,
}

type Place = (u64, u64);

/// Page choices are kept by position. A custom show is its place in the list, never its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PagesMark {
    All,
    Range(u64, Option<u64>),
    Custom(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SetupMark {
    kind: ShowKind,
    pages: PagesMark,
    repeat: bool,
    pause_ms: u32,
    timings: bool,
    animations: bool,
    narration: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LeftMark {
    page: u64,
    spent: Option<u64>,
    timeline: Mark,
}

/// The page that a custom show returns to.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CallerMark {
    order: Vec<u64>,
    at: Place,
    history: Vec<Place>,
    left: LeftMark,
}

/// Holds no document text, path, score or display. It resumes only on matching pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    digest: u64,
    mode: Mode,
    setup: SetupMark,
    /// The pages a loop starts over with. `order` differs inside a custom show.
    home: Vec<u64>,
    order: Vec<u64>,
    current: Option<Place>,
    history: Vec<Place>,
    callers: Vec<CallerMark>,
    viewed: Option<u64>,
    closed: bool,
    left: Option<LeftMark>,
    elapsed: u64,
    entered: u64,
    touched: u64,
    visit: u64,
    auto_at: Option<u64>,
    playing: bool,
    black: bool,
    timeline: Option<Mark>,
    clocks: Vec<ClockMark>,
    place: ScorePlace,
    focus: Vec<(u64, bool)>,
    media: Vec<(u64, Point)>,
}

/// A rebuilt show and its media. Both stay silent until the outputs are bound and resumed.
pub struct Restored {
    pub show: Show,
    pub media: Vec<(ObjectId, Point)>,
}

// FNV-1a stays the same between releases and processes.
struct Digest(u64);

impl Digest {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    fn bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn number(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }

    fn option(&mut self, value: Option<u64>) {
        self.number(value.is_some().into());
        self.number(value.unwrap_or(0));
    }

    fn text(&mut self, text: &str) {
        self.number(text.len() as u64);
        self.bytes(text.as_bytes());
    }

    fn steps(&mut self, build: AnimationBuild, split: AnimationSplit, backwards: bool) {
        use AnimationBuild::*;
        let (kind, first, last) = match build {
            Whole => (1, 0, 0),
            Background => (2, 0, 0),
            Paragraphs => (3, 0, 0),
            Words => (4, 0, 0),
            Characters => (5, 0, 0),
            Paragraph(at) => (6, at, at),
            ParagraphRange { first, last } => (7, first, last),
            TextRange { start, end } => (8, start, end),
            ListLevel(level) => (9, level.into(), 0),
            ChartFrame => (10, 0, 0),
            Series(at) => (11, at, 0),
            Category(at) => (12, at, 0),
            Missing => (13, 0, 0),
        };
        for value in [kind, first, last] {
            self.number(value.into());
        }
        self.number(match split {
            AnimationSplit::None => 0,
            AnimationSplit::Words => 1,
            AnimationSplit::Characters => 2,
        });
        self.number(backwards.into());
    }

    fn object(&mut self, object: &Object) {
        match object {
            Object::Paragraph(text) => {
                self.number(1);
                self.text(text);
            }
            Object::Table(table) => {
                self.number(2);
                for ((row, column), cell) in table.cells().filter(|(_, c)| !c.text.is_empty()) {
                    self.number(row.into());
                    self.number(column.into());
                    self.text(&cell.text);
                }
            }
            Object::Chart(_) => self.number(3),
            Object::Equation(_) => self.number(4),
            Object::Drawing(drawing) => {
                self.number(5);
                if let Shape::TextBox(text) = &drawing.shape {
                    self.text(text);
                }
            }
        }
    }

    fn effect(&mut self, item: &SlideAnimation) {
        match &item.effect {
            // ODF stores a path without the end mark of PresentationML.
            AnimationEffect::Path(path) => {
                self.text(path.trim_end().trim_end_matches(['E', 'e']).trim_end());
                self.number(item.motion.origin as u64);
            }
            AnimationEffect::Media(call) => {
                let (kind, from) = match call {
                    MediaCall::Play => (100, 0),
                    MediaCall::PlayFrom(from) => (101, *from),
                    MediaCall::Pause => (102, 0),
                    MediaCall::Stop => (103, 0),
                    MediaCall::Toggle => (104, 0),
                };
                self.number(kind);
                self.number(from);
            }
            AnimationEffect::PlayBookmark(name) => {
                self.number(106);
                self.text(name);
            }
            // Another build may word this differently, and then refuses the record.
            AnimationEffect::Custom(effect) => {
                self.number(105);
                self.text(&format!("{effect:?}"));
            }
            effect => self.option(
                (0..)
                    .zip(AnimationEffect::PRESETS)
                    .find(|(_, preset)| preset == effect)
                    .map(|(index, _)| index),
            ),
        }
        self.option(item.direction.map(|direction| direction as u64));
        let (restart, next) = item.branch_rules();
        self.number((item.branch == AnimationBranch::Continued).into());
        self.number(restart as u64);
        self.number(next as u64);
        self.option(item.repeat.map(f64::to_bits));
        self.option(item.repeat_for_ms.map(u64::from));
        self.number(item.stop_on_click.into());
        self.number(item.auto_reverse.into());
        self.number(item.exit as u64);
        self.number(item.interval_ms.into());
        self.number(item.accelerate.to_bits());
        self.number(item.decelerate.to_bits());
        self.steps(item.build, item.split, item.backwards);
    }
}

/// Covers page order, custom shows, links, text, notes, steps, transitions and media, which all survive saving and reopening.
fn digest(model: &Model) -> Result<u64> {
    let objects: BTreeMap<_, _> = (0..).zip(model.order()).map(|(i, &id)| (id, i)).collect();
    let place = |id: &ObjectId| objects.get(id).copied().ok_or(Error::WrongPage);
    let numbers: BTreeMap<_, _> = (0..).zip(model.slides()).map(|(i, &id)| (id, i)).collect();
    let at = |id: &SlideId| numbers.get(id).copied().ok_or(Error::WrongPage);
    let pages = model.page_objects()?;
    let mut sum = Digest::new();
    sum.number(model.custom_shows().len() as u64);
    for show in model.custom_shows() {
        sum.text(&show.name);
        sum.number(show.slides.len() as u64);
        for page in &show.slides {
            sum.number(at(page)?);
        }
    }
    sum.number(model.slides().len() as u64);
    for (slide, members) in model.slides().iter().map(|id| (*id, &pages[id])) {
        sum.number(model.slide_hidden(slide)?.into());
        sum.text(model.slide_notes(slide)?);
        sum.option(model.slide_settings(slide)?.timer.map(|t| t.seconds));
        let transition = model.slide_transition(slide)?;
        let effect = transition.effect;
        // Another build may word these differently, and then refuses the record.
        if matches!(
            effect,
            TransitionEffect::Move(..)
                | TransitionEffect::Reveal(_)
                | TransitionEffect::CutThroughBlack
        ) {
            sum.text(&format!("{effect:?}"));
        }
        sum.number(match effect {
            TransitionEffect::Unknown => 0,
            TransitionEffect::Morph(mode) => 1 + mode as u64,
            effect => TransitionEffect::PRESETS
                .iter()
                .position(|preset| *preset == effect)
                .map_or(4, |index| 5 + index as u64),
        });
        sum.option(transition.effective_duration_ms().map(u64::from));
        sum.option(transition.advance_after_ms.map(u64::from));
        sum.number(transition.on_click().into());
        sum.number(members.len() as u64);
        for &id in members {
            sum.object(model.object(id)?);
            sum.option(model.slide_link(id)?.as_ref().map(&at).transpose()?);
            match model.show_action(id)? {
                None => sum.number(0),
                Some(ShowAction::Next) => sum.number(1),
                Some(ShowAction::Previous) => sum.number(2),
                Some(ShowAction::First) => sum.number(3),
                Some(ShowAction::Last) => sum.number(4),
                Some(ShowAction::LastViewed) => sum.number(5),
                Some(ShowAction::End) => sum.number(6),
                Some(ShowAction::Custom { name, returns }) => {
                    sum.number(7 + u64::from(*returns));
                    sum.text(name);
                }
            }
            let media = model.slide_media(id)?;
            sum.option(media.map(|media| media.trim_start_ms));
            sum.option(media.map(|media| media.start as u64));
        }
        let animations = model.slide_animations(slide)?;
        sum.number(animations.len() as u64);
        let mut clock = AnimationClock::default();
        for item in animations {
            let cue = clock.place(item, model.animation_units(item)?)?;
            sum.number(place(&item.target)?);
            sum.effect(item);
            // Saving may restate the start mode, but not the begin inside the block.
            sum.number(cue.offset_ms);
            sum.number(item.duration_ms.into());
            match &item.start {
                AnimationStart::Click => sum.number(1),
                AnimationStart::WithPrevious | AnimationStart::WithBlock => sum.number(2),
                AnimationStart::AfterPrevious => sum.number(3),
                AnimationStart::Object(id) => {
                    sum.number(4);
                    sum.number(place(id)?);
                }
                AnimationStart::Bookmark { media, name } => {
                    sum.number(5);
                    sum.number(place(media)?);
                    sum.text(name);
                }
            }
        }
    }
    Ok(sum.0)
}

#[derive(Default)]
struct Writer(Vec<u8>);

impl Writer {
    fn number(&mut self, value: u64) {
        self.0.extend(value.to_le_bytes());
    }

    fn option(&mut self, value: Option<u64>) {
        self.number(value.is_some().into());
        if let Some(value) = value {
            self.number(value);
        }
    }

    fn list<T>(&mut self, items: &[T], mut put: impl FnMut(&mut Self, &T)) {
        self.number(items.len() as u64);
        for item in items {
            put(self, item);
        }
    }

    fn pair(&mut self, &(a, b): &Place) {
        self.number(a);
        self.number(b);
    }

    fn setup(&mut self, setup: &SetupMark) {
        match setup.kind {
            ShowKind::Presenter => self.number(0),
            ShowKind::Window { scrollbar } => self.number(1 + u64::from(scrollbar)),
            ShowKind::Kiosk { restart_ms } => {
                self.number(3);
                self.number(restart_ms.into());
            }
        }
        match setup.pages {
            PagesMark::All => self.number(0),
            PagesMark::Range(first, last) => {
                self.number(1);
                self.number(first);
                self.option(last);
            }
            PagesMark::Custom(index) => {
                self.number(2);
                self.number(index);
            }
        }
        self.number(setup.pause_ms.into());
        for flag in [
            setup.repeat,
            setup.timings,
            setup.animations,
            setup.narration,
        ] {
            self.number(flag.into());
        }
    }

    fn timeline(&mut self, mark: &Mark) {
        self.number(mark.time);
        self.list(&mark.steps, |out, step| {
            out.option(step.at_ms);
            out.option(step.seek_ms);
            out.list(step.click.as_slice(), |out, &(at, next)| {
                out.number(at);
                out.option(next.map(|index| index as u64));
            });
            out.number(step.completed.into());
        });
        self.list(&mark.fired, |out, &count| out.number(count));
    }

    fn left(&mut self, left: &LeftMark) {
        self.number(left.page);
        self.option(left.spent);
        self.timeline(&left.timeline);
    }
}

type Read<T> = std::result::Result<T, CheckpointError>;

struct Reader<'a>(&'a [[u8; WORD]]);

impl Reader<'_> {
    fn number(&mut self) -> Read<u64> {
        let (word, rest) = self.0.split_first().ok_or(CheckpointError::Damaged)?;
        self.0 = rest;
        Ok(u64::from_le_bytes(*word))
    }

    fn small<T: TryFrom<u64>>(&mut self) -> Read<T> {
        T::try_from(self.number()?).map_err(|_| CheckpointError::Damaged)
    }

    fn flag(&mut self) -> Read<bool> {
        match self.number()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CheckpointError::Damaged),
        }
    }

    fn option<T>(&mut self, read: impl FnOnce(&mut Self) -> Read<T>) -> Read<Option<T>> {
        self.flag()?.then(|| read(self)).transpose()
    }

    fn list<T>(&mut self, mut read: impl FnMut(&mut Self) -> Read<T>) -> Read<Vec<T>> {
        // Every item takes at least one word, so a forged count cannot reserve more than was sent.
        let count = usize::try_from(self.number()?)
            .ok()
            .filter(|&n| n <= self.0.len())
            .ok_or(CheckpointError::Damaged)?;
        (0..count).map(|_| read(self)).collect()
    }

    fn pair(&mut self) -> Read<Place> {
        Ok((self.number()?, self.number()?))
    }

    fn setup(&mut self) -> Read<SetupMark> {
        let kind = match self.number()? {
            0 => ShowKind::Presenter,
            1 => ShowKind::Window { scrollbar: false },
            2 => ShowKind::Window { scrollbar: true },
            3 => ShowKind::Kiosk {
                restart_ms: self.small()?,
            },
            _ => return Err(CheckpointError::Damaged),
        };
        let pages = match self.number()? {
            0 => PagesMark::All,
            1 => PagesMark::Range(self.number()?, self.option(Self::number)?),
            2 => PagesMark::Custom(self.number()?),
            _ => return Err(CheckpointError::Damaged),
        };
        Ok(SetupMark {
            kind,
            pages,
            pause_ms: self.small()?,
            repeat: self.flag()?,
            timings: self.flag()?,
            animations: self.flag()?,
            narration: self.flag()?,
        })
    }

    fn timeline(&mut self) -> Read<Mark> {
        Ok(Mark {
            time: self.number()?,
            steps: self.list(|input| {
                Ok(Step {
                    at_ms: input.option(Self::number)?,
                    seek_ms: input.option(Self::number)?,
                    click: input
                        .option(|input| Ok((input.number()?, input.option(Self::small)?)))?,
                    completed: input.flag()?,
                })
            })?,
            fired: self.list(Self::number)?,
        })
    }

    fn left(&mut self) -> Read<LeftMark> {
        Ok(LeftMark {
            page: self.number()?,
            spent: self.option(Self::number)?,
            timeline: self.timeline()?,
        })
    }
}

fn checksum(bytes: &[u8]) -> u64 {
    let mut sum = Digest::new();
    sum.bytes(bytes);
    sum.0
}

impl Checkpoint {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Writer(MAGIC.to_vec());
        out.number(self.digest);
        out.number(match self.mode {
            Mode::Fullscreen => 0,
            Mode::Window => 1,
        });
        out.setup(&self.setup);
        out.list(&self.home, |out, &page| out.number(page));
        out.list(&self.order, |out, &page| out.number(page));
        out.list(self.current.as_slice(), Writer::pair);
        out.list(&self.history, Writer::pair);
        out.list(&self.callers, |out, caller| {
            out.list(&caller.order, |out, &page| out.number(page));
            out.pair(&caller.at);
            out.list(&caller.history, Writer::pair);
            out.left(&caller.left);
        });
        out.option(self.viewed);
        out.number(self.closed.into());
        out.list(self.left.as_slice(), Writer::left);
        out.number(self.elapsed);
        out.number(self.entered);
        out.number(self.touched);
        out.number(self.visit);
        out.option(self.auto_at);
        out.number(self.playing.into());
        out.number(self.black.into());
        out.list(self.timeline.as_slice(), Writer::timeline);
        out.list(&self.clocks, |out, clock| {
            out.number(clock.page);
            out.number(clock.spent);
            out.option(clock.started);
        });
        out.number(match self.place {
            ScorePlace::Center => 0,
            ScorePlace::Corner => 1,
            ScorePlace::Full => 2,
            ScorePlace::Off => 3,
        });
        out.list(&self.focus, |out, &(page, ahead)| {
            out.number(page);
            out.number(ahead.into());
        });
        out.list(&self.media, |out, (object, point)| {
            out.number(*object);
            out.number(match point.state {
                State::Stopped => 0,
                State::Playing => 1,
                State::Paused | State::Failed(_) => 2,
                State::Ended => 3,
            });
            out.number(point.position_ms);
            out.number(point.pending_ms);
            out.list(&point.passed, |out, &index| out.number(index as u64));
            out.number(point.cycle);
            out.option(point.caption.map(|n| n as u64));
            out.number(point.volume.into());
            out.number(point.mute.into());
            out.number(point.pages_left.into());
        });
        let sum = checksum(&out.0);
        out.number(sum);
        out.0
    }

    pub fn decode(bytes: &[u8]) -> Read<Self> {
        let body = bytes
            .strip_prefix(MAGIC)
            .ok_or(CheckpointError::UnknownFormat)?;
        let (words, []) = body.as_chunks::<WORD>() else {
            return Err(CheckpointError::Damaged);
        };
        let (sum, words) = words.split_last().ok_or(CheckpointError::Damaged)?;
        if checksum(&bytes[..bytes.len() - WORD]) != u64::from_le_bytes(*sum) {
            return Err(CheckpointError::Damaged);
        }
        let mut input = Reader(words);
        let record = Self {
            digest: input.number()?,
            mode: match input.number()? {
                0 => Mode::Fullscreen,
                1 => Mode::Window,
                _ => return Err(CheckpointError::Damaged),
            },
            setup: input.setup()?,
            home: input.list(Reader::number)?,
            order: input.list(Reader::number)?,
            current: input.option(Reader::pair)?,
            history: input.list(Reader::pair)?,
            callers: input.list(|input| {
                Ok(CallerMark {
                    order: input.list(Reader::number)?,
                    at: input.pair()?,
                    history: input.list(Reader::pair)?,
                    left: input.left()?,
                })
            })?,
            viewed: input.option(Reader::number)?,
            closed: input.flag()?,
            left: input.option(Reader::left)?,
            elapsed: input.number()?,
            entered: input.number()?,
            touched: input.number()?,
            visit: input.number()?,
            auto_at: input.option(Reader::number)?,
            playing: input.flag()?,
            black: input.flag()?,
            timeline: input.option(Reader::timeline)?,
            clocks: input.list(|input| {
                Ok(ClockMark {
                    page: input.number()?,
                    spent: input.number()?,
                    started: input.option(Reader::number)?,
                })
            })?,
            place: match input.number()? {
                0 => ScorePlace::Center,
                1 => ScorePlace::Corner,
                2 => ScorePlace::Full,
                3 => ScorePlace::Off,
                _ => return Err(CheckpointError::Damaged),
            },
            focus: input.list(|input| Ok((input.number()?, input.flag()?)))?,
            media: input.list(|input| {
                Ok((
                    input.number()?,
                    Point {
                        state: match input.number()? {
                            0 => State::Stopped,
                            1 => State::Playing,
                            2 => State::Paused,
                            3 => State::Ended,
                            _ => return Err(CheckpointError::Damaged),
                        },
                        position_ms: input.number()?,
                        pending_ms: input.number()?,
                        passed: input.list(Reader::small)?,
                        cycle: input.number()?,
                        caption: input.option(Reader::small)?,
                        volume: input.small()?,
                        mute: input.flag()?,
                        pages_left: input.small()?,
                    },
                ))
            })?,
        };
        if !input.0.is_empty() {
            return Err(CheckpointError::Damaged);
        }
        Ok(record)
    }
}

fn item<T: Copy>(items: &[T], index: u64) -> Result<T> {
    usize::try_from(index)
        .ok()
        .and_then(|i| items.get(i))
        .copied()
        .ok_or(Error::InvalidCheckpoint)
}

/// Turns recorded positions back into the pages of one model.
struct Pages<'a> {
    snapshot: &'a Snapshot,
    animations: bool,
    narration: bool,
}

impl Pages<'_> {
    fn slide(&self, index: u64) -> Result<SlideId> {
        item(self.snapshot.model().slides(), index)
    }

    fn order(&self, pages: &[u64]) -> Result<Arc<[SlideId]>> {
        pages.iter().map(|&page| self.slide(page)).collect()
    }

    fn place(&self, order: &[SlideId], &(index, page): &Place) -> Result<Position> {
        item(order, index)?;
        Ok(Position {
            index: index as usize,
            slide: self.slide(page)?,
        })
    }

    fn history(&self, order: &[SlideId], places: &[Place]) -> Result<VecDeque<Position>> {
        places.iter().map(|at| self.place(order, at)).collect()
    }

    fn timeline(&self, slide: SlideId, mark: &Mark, spent: u64) -> Result<Timeline> {
        let mut timeline =
            Timeline::playing(self.snapshot, slide, self.animations, self.narration)?;
        if mark.time > spent {
            return Err(Error::InvalidCheckpoint);
        }
        timeline
            .recall(mark)
            .map_err(|_| Error::InvalidCheckpoint)?;
        Ok(timeline)
    }

    fn left(&self, mark: &LeftMark) -> Result<Left> {
        let slide = self.slide(mark.page)?;
        Ok(Left {
            timeline: self.timeline(slide, &mark.timeline, mark.spent.unwrap_or(0))?,
            spent: mark.spent,
        })
    }

    fn caller(&self, mark: &CallerMark) -> Result<Caller> {
        let order = self.order(&mark.order)?;
        let position = self.place(&order, &mark.at)?;
        let left = self.left(&mark.left)?;
        if left.page() != position.slide {
            return Err(Error::InvalidCheckpoint);
        }
        Ok(Caller {
            history: self.history(&order, &mark.history)?,
            order,
            position,
            left,
        })
    }

    fn setup(&self, mark: &SetupMark) -> Result<ShowSetup> {
        let model = self.snapshot.model();
        let small = |n: u64| u32::try_from(n).map_err(|_| Error::InvalidCheckpoint);
        Ok(ShowSetup {
            kind: mark.kind,
            pages: match mark.pages {
                PagesMark::All => ShowPages::All,
                PagesMark::Range(first, last) => ShowPages::Range {
                    first: small(first)?,
                    last: last.map(small).transpose()?,
                },
                PagesMark::Custom(index) => ShowPages::Custom(
                    usize::try_from(index)
                        .ok()
                        .and_then(|index| model.custom_shows().get(index))
                        .ok_or(Error::InvalidCheckpoint)?
                        .name
                        .clone(),
                ),
            },
            repeat: mark.repeat,
            pause_ms: mark.pause_ms,
            timings: mark.timings,
            animations: mark.animations,
            narration: mark.narration,
        })
    }
}

fn setup_mark(model: &Model, setup: &ShowSetup) -> Result<SetupMark> {
    Ok(SetupMark {
        kind: setup.kind,
        pages: match &setup.pages {
            ShowPages::All => PagesMark::All,
            ShowPages::Range { first, last } => {
                PagesMark::Range((*first).into(), last.map(u64::from))
            }
            ShowPages::Custom(name) => PagesMark::Custom(
                model
                    .custom_shows()
                    .iter()
                    .position(|show| show.name == *name)
                    .ok_or(Error::UnknownShow)? as u64,
            ),
        },
        repeat: setup.repeat,
        pause_ms: setup.pause_ms,
        timings: setup.timings,
        animations: setup.animations,
        narration: setup.narration,
    })
}

impl Show {
    /// Players are read, never changed. Pass every player the show still holds, as in
    /// `Tracks::players`, after the tracks have followed the last command.
    pub fn checkpoint(&self, players: &[&Player]) -> Result<Checkpoint> {
        let state = self.state()?;
        let model = state.model();
        let pages: BTreeMap<_, _> = (0..).zip(model.slides()).map(|(i, &id)| (id, i)).collect();
        let page = |id: &SlideId| pages.get(id).copied().ok_or(Error::WrongPage);
        let place = |at: &Position| Ok::<_, Error>((at.index as u64, page(&at.slide)?));
        let order = |pages: &[SlideId]| pages.iter().map(page).collect::<Result<Vec<_>>>();
        let places = |items: &VecDeque<Position>| items.iter().map(place).collect::<Result<_>>();
        let left = |left: &Left| {
            Ok::<_, Error>(LeftMark {
                page: page(&left.page())?,
                spent: left.spent,
                timeline: left.timeline.mark(),
            })
        };
        let mut clocks = Vec::new();
        for id in model.slides() {
            if let Some(timer) = model.slide_settings(*id)?.timer
                && let Some(clock) = state.clocks.get(&timer.id)
            {
                clocks.push(ClockMark {
                    page: page(id)?,
                    spent: clock.spent,
                    started: clock.started,
                });
            }
        }
        let mut media = Vec::new();
        for player in players {
            let id = player.object();
            let index = model.order().iter().position(|&other| other == id);
            if model.slide_media(id)?.is_none() {
                return Err(Error::WrongPage);
            }
            media.push((index.ok_or(Error::WrongPage)? as u64, player.point()));
        }
        Ok(Checkpoint {
            digest: digest(model)?,
            mode: state.mode,
            setup: setup_mark(model, &state.setup)?,
            home: order(&state.route.home)?,
            order: order(&state.route.order)?,
            current: state.route.current.as_ref().map(place).transpose()?,
            history: places(&state.route.history)?,
            callers: state
                .route
                .callers
                .iter()
                .map(|caller| {
                    Ok(CallerMark {
                        order: order(&caller.order)?,
                        at: place(&caller.position)?,
                        history: places(&caller.history)?,
                        left: left(&caller.left)?,
                    })
                })
                .collect::<Result<_>>()?,
            viewed: state.route.viewed.as_ref().map(page).transpose()?,
            closed: state.route.closed,
            left: state.left.as_ref().map(left).transpose()?,
            elapsed: state.elapsed,
            entered: state.entered,
            touched: state.touched,
            visit: state.visit,
            auto_at: state.auto_at,
            playing: !state.paused || state.interrupted,
            black: state.black,
            timeline: state.timeline.as_ref().map(Timeline::mark),
            clocks,
            place: state.place,
            focus: state
                .focus
                .iter()
                .map(|(id, &ahead)| Ok((page(id)?, ahead)))
                .collect::<Result<_>>()?,
            media,
        })
    }

    /// Rebuilds what was visible, paused and without outputs or allowed scores.
    pub fn restore(snapshot: &Snapshot, record: &Checkpoint, now_ms: u64) -> Result<Restored> {
        let model = snapshot.model();
        model.check_complete()?;
        if digest(model)? != record.digest {
            return Err(Error::WrongCheckpoint);
        }
        let slides = model.slides();
        let pages = Pages {
            snapshot,
            animations: record.setup.animations,
            narration: record.setup.narration,
        };
        let setup = pages.setup(&record.setup)?;
        let order = pages.order(&record.order)?;
        let current = record
            .current
            .as_ref()
            .map(|at| pages.place(&order, at))
            .transpose()?;
        let callers = record
            .callers
            .iter()
            .map(|mark| pages.caller(mark))
            .collect::<Result<Vec<_>>>()?;
        let elapsed = record.elapsed;
        if record.entered > elapsed
            || record.touched > elapsed
            || callers
                .iter()
                .any(|caller| caller.left.spent.is_some_and(|spent| spent > elapsed))
            || record.auto_at.is_some_and(|at| at > elapsed)
            || record.closed && current.is_some()
            || current.is_some() != record.timeline.is_some()
        {
            return Err(Error::InvalidCheckpoint);
        }
        let mut clocks = BTreeMap::new();
        for mark in &record.clocks {
            let timer = model
                .slide_settings(item(slides, mark.page)?)?
                .timer
                .ok_or(Error::InvalidCheckpoint)?;
            if mark.started.is_some_and(|at| at > elapsed) {
                return Err(Error::InvalidCheckpoint);
            }
            let mut clock = Clock {
                spent: mark.spent,
                started: mark.started,
                rung: false,
            };
            clock.rung = clock.finished(elapsed, timer);
            clocks.insert(timer.id, clock);
        }
        let mut state = Playback {
            snapshot: snapshot.clone(),
            mode: record.mode,
            outputs: None,
            route: Route {
                home: pages.order(&record.home)?,
                current,
                history: pages.history(&order, &record.history)?,
                order,
                callers,
                viewed: record.viewed.map(|page| pages.slide(page)).transpose()?,
                repeats: setup.repeats(),
                rests: setup.pause_ms > 0,
                closed: record.closed,
            },
            timeline: None,
            left: record
                .left
                .as_ref()
                .map(|mark| pages.left(mark))
                .transpose()?,
            last_ms: now_ms,
            elapsed,
            entered: record.entered,
            touched: record.touched,
            visit: record.visit,
            auto_at: record.auto_at,
            paused: true,
            interrupted: record.playing,
            black: record.black,
            laser: None,
            clocks,
            place: record.place,
            focus: record
                .focus
                .iter()
                .map(|&(page, ahead)| Ok((item(slides, page)?, ahead)))
                .collect::<Result<_>>()?,
            feeds: BTreeMap::new(),
            binding: Arc::new(()),
            lost: None,
            generation: 0,
            withdrawn: 0,
            // Nothing is started again. The tracks get their players back from the record.
            media: Vec::new(),
            setup,
        };
        if let (Some(at), Some(mark)) = (current, &record.timeline) {
            state.timeline = Some(pages.timeline(at.slide, mark, state.page_time()?)?);
        }
        let media = record
            .media
            .iter()
            .map(|(index, point)| {
                let id = item(model.order(), *index)?;
                model.slide_media(id)?.ok_or(Error::InvalidCheckpoint)?;
                Ok((id, point.clone()))
            })
            .collect::<Result<_>>()?;
        eprintln!(
            "stage=show_restore revision={} slide={:?} elapsed_ms={elapsed}",
            snapshot.version().revision,
            state.page()
        );
        Ok(Restored {
            show: Self {
                id: ShowId::new()?,
                live: Some(state),
            },
            media,
        })
    }
}
