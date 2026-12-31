//! A record of progress through one presentation. Pages and objects are stored by position.
use super::*;
use crate::media::{Player, Point, State};
use crate::timeline::{Mark, Step};
use eoc_model::{
    AnimationBuild, AnimationClock, AnimationEffect, AnimationStart, Object, Shape, SlideAnimation,
};

const MAGIC: &[u8; 8] = b"EOCSHOW1";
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

/// Holds no document text, path, score or display. It resumes only on matching pages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    digest: u64,
    mode: Mode,
    order: Vec<u64>,
    current: Option<(u64, u64)>,
    history: Vec<(u64, u64)>,
    previous: Option<u64>,
    elapsed: u64,
    entered: u64,
    auto_at: Option<u64>,
    playing: bool,
    black: bool,
    timeline: Option<Mark>,
    clocks: Vec<ClockMark>,
    place: ScorePlace,
    focus: Vec<(u64, bool)>,
    /// Media in the click order that this page has already started.
    clicked: u64,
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
            }
            effect => self.option(
                (0..)
                    .zip(AnimationEffect::PRESETS)
                    .find(|(_, preset)| preset == effect)
                    .map(|(index, _)| index),
            ),
        }
        self.option(item.direction.map(|direction| direction as u64));
        self.option(item.repeat.map(f64::to_bits));
        self.option(item.repeat_for_ms.map(u64::from));
        self.number(item.stop_on_click.into());
        self.number(item.auto_reverse.into());
        self.number(item.exit as u64);
        self.number(item.interval_ms.into());
        self.number(item.accelerate.to_bits());
        self.number(item.decelerate.to_bits());
        let (kind, index) = match item.build {
            AnimationBuild::Whole => (0, 0),
            AnimationBuild::Background => (1, 0),
            AnimationBuild::Paragraphs => (2, 0),
            AnimationBuild::Words => (3, 0),
            AnimationBuild::Characters => (4, 0),
            AnimationBuild::Paragraph(index) => (5, index),
            AnimationBuild::ListLevel(level) => (6, level.into()),
            AnimationBuild::Series(index) => (7, index),
            AnimationBuild::Category(index) => (8, index),
        };
        self.number(kind);
        self.number(index.into());
    }
}

/// Covers page order, text, notes, steps, timing and media, which all survive saving and reopening.
fn digest(model: &Model) -> Result<u64> {
    let objects: BTreeMap<_, _> = (0..).zip(model.order()).map(|(i, &id)| (id, i)).collect();
    let place = |id: &ObjectId| objects.get(id).copied().ok_or(Error::WrongPage);
    let pages = model.page_objects()?;
    let mut sum = Digest::new();
    sum.number(model.slides().len() as u64);
    for (slide, members) in model.slides().iter().map(|id| (*id, &pages[id])) {
        sum.number(model.slide_hidden(slide)?.into());
        sum.text(model.slide_notes(slide)?);
        sum.option(model.slide_settings(slide)?.timer.map(|t| t.seconds));
        let transition = model.slide_transition(slide)?;
        sum.option(transition.effective_duration_ms().map(u64::from));
        sum.option(transition.advance_after_ms.map(u64::from));
        sum.number(transition.on_click().into());
        sum.number(members.len() as u64);
        for &id in members {
            sum.object(model.object(id)?);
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

    fn pair(&mut self, &(a, b): &(u64, u64)) {
        self.number(a);
        self.number(b);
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

    fn pair(&mut self) -> Read<(u64, u64)> {
        Ok((self.number()?, self.number()?))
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
        out.list(&self.order, |out, &page| out.number(page));
        out.list(self.current.as_slice(), Writer::pair);
        out.list(&self.history, Writer::pair);
        out.option(self.previous);
        out.number(self.elapsed);
        out.number(self.entered);
        out.option(self.auto_at);
        out.number(self.playing.into());
        out.number(self.black.into());
        out.list(self.timeline.as_slice(), |out, mark| {
            out.number(mark.time);
            out.list(&mark.steps, |out, step| {
                out.option(step.at_ms);
                out.option(step.seek_ms);
                out.list(step.click.as_slice(), |out, &(at, next)| {
                    out.number(at);
                    out.option(next.map(|index| index as u64));
                });
                out.number(step.completed.into());
            });
        });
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
        out.number(self.clicked);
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
            order: input.list(Reader::number)?,
            current: input.option(Reader::pair)?,
            history: input.list(Reader::pair)?,
            previous: input.option(Reader::number)?,
            elapsed: input.number()?,
            entered: input.number()?,
            auto_at: input.option(Reader::number)?,
            playing: input.flag()?,
            black: input.flag()?,
            timeline: input.option(|input| {
                Ok(Mark {
                    time: input.number()?,
                    steps: input.list(|input| {
                        Ok(Step {
                            at_ms: input.option(Reader::number)?,
                            seek_ms: input.option(Reader::number)?,
                            click: input.option(|input| {
                                Ok((input.number()?, input.option(Reader::small)?))
                            })?,
                            completed: input.flag()?,
                        })
                    })?,
                })
            })?,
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
            clicked: input.number()?,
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

impl Show {
    /// Players are read, never changed. Pass every player the show still holds, as in
    /// `Tracks::players`, after the tracks have followed the last command.
    pub fn checkpoint(&self, players: &[&Player]) -> Result<Checkpoint> {
        let state = self.state()?;
        let model = state.model();
        let pages: BTreeMap<_, _> = (0..).zip(model.slides()).map(|(i, &id)| (id, i)).collect();
        let page = |id: &SlideId| pages.get(id).copied().ok_or(Error::WrongPage);
        let place = |at: &Position| Ok::<_, Error>((at.index as u64, page(&at.slide)?));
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
            order: state.route.order.iter().map(page).collect::<Result<_>>()?,
            current: state.route.current.as_ref().map(place).transpose()?,
            history: state
                .route
                .history
                .iter()
                .map(place)
                .collect::<Result<_>>()?,
            previous: state.previous.as_ref().map(page).transpose()?,
            elapsed: state.elapsed,
            entered: state.entered,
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
            clicked: state.media.done() as u64,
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
        let order = record
            .order
            .iter()
            .map(|&index| item(slides, index))
            .collect::<Result<Vec<_>>>()?;
        let place = |&(index, page): &(u64, u64)| {
            item(&order, index)?;
            Ok::<_, Error>(Position {
                index: index as usize,
                slide: item(slides, page)?,
            })
        };
        let current = record.current.as_ref().map(place).transpose()?;
        let history = record.history.iter().map(place).collect::<Result<_>>()?;
        let elapsed = record.elapsed;
        if record.entered > elapsed
            || record.auto_at.is_some_and(|at| at > elapsed)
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
                order,
                current,
                history,
            },
            timeline: None,
            previous: record.previous.map(|page| item(slides, page)).transpose()?,
            last_ms: now_ms,
            elapsed,
            entered: record.entered,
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
            visit: 1,
            media: cues::Cues::restore(
                model,
                current.map(|at| at.slide),
                usize::try_from(record.clicked).map_err(|_| Error::InvalidCheckpoint)?,
            )?,
        };
        if let (Some(at), Some(mark)) = (current, &record.timeline) {
            let mut timeline = Timeline::new(snapshot, at.slide)?;
            if mark.time > state.page_time()? {
                return Err(Error::InvalidCheckpoint);
            }
            timeline
                .recall(mark)
                .map_err(|_| Error::InvalidCheckpoint)?;
            state.timeline = Some(timeline);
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
