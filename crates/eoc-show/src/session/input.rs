use super::*;
use crate::media::{Status, Voice};
use crate::timeline::{Action, Passes};
use eoc_render::SlideHitMap;

/// Keys sent by a keyboard or by a presentation remote, which reports itself as a keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Space,
    Enter,
    N,
    Right,
    Down,
    PageDown,
    Backspace,
    P,
    Left,
    Up,
    PageUp,
    Home,
    End,
    B,
    Period,
    Escape,
}

#[derive(Clone, Copy)]
pub struct Click<'a> {
    /// Fractions of the slide width and height.
    pub point: [f32; 2],
    /// The outlines of the current page. Those of another page are refused with `WrongFrame`.
    pub map: &'a SlideHitMap,
    /// Widens thin strokes, as in `SlideHitMap::hit`.
    pub tolerance_emu: f64,
}

#[derive(Clone, Copy)]
pub enum Input<'a> {
    /// A primary click or tap.
    Click(Click<'a>),
    /// The object holding keyboard focus was activated.
    Activate(ObjectId),
    Key(Key),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    Ignored,
    Handled,
    /// Pass this object to `Tracks::toggle`. The click sequence stays where it was.
    Media(ObjectId),
}

impl From<bool> for Response {
    fn from(handled: bool) -> Self {
        if handled {
            Self::Handled
        } else {
            Self::Ignored
        }
    }
}

impl Playback {
    pub(super) fn activate(&mut self, id: ObjectId) -> Result<Response> {
        self.check_target(id)?;
        self.touched = self.elapsed;
        let at = self.page_time()?;
        let timeline = self.timeline.as_mut().ok_or(Error::Ended)?;
        Ok(match timeline.activate(id, at)? {
            None => Response::Ignored,
            Some((id, Action::Media)) => Response::Media(id),
            Some((_, Action::Trigger)) => Response::Handled,
            Some((_, Action::Link(slide))) => {
                self.go_to(slide)?;
                Response::Handled
            }
            // An action without a target still keeps its click from the main sequence.
            Some((_, Action::Perform(action))) => {
                self.perform(&action)?;
                Response::Handled
            }
        })
    }

    /// An input that arrives together with an automatic turn is spent on that turn.
    fn arrive(&mut self, now: u64) -> Result<bool> {
        self.apply(Command::Tick, now)?;
        if self.paused {
            return Err(Error::Paused);
        }
        let tie = self.auto_at == Some(self.elapsed);
        if tie {
            self.auto_at = None;
        }
        Ok(tie)
    }

    fn click(&mut self, click: Click<'_>, now: u64) -> Result<Response> {
        if click.point.into_iter().any(|v| !(0.0..=1.).contains(&v)) {
            return Err(Error::InvalidPointer);
        }
        if self.arrive(now)? {
            return Ok(Response::Handled);
        }
        if !self.black
            && let Some(timeline) = &self.timeline
        {
            let frame = timeline.sample(self.page_time()?)?;
            let point = [
                f64::from(click.point[0]) * frame.size.width_emu as f64,
                f64::from(click.point[1]) * frame.size.height_emu as f64,
            ];
            if let Some(hit) = frame.hit(click.map, point, click.tolerance_emu)? {
                let response = self.activate(hit.id)?;
                if response != Response::Ignored {
                    return Ok(response);
                }
            }
        }
        self.apply(Command::Advance, now).map(Response::from)
    }

    fn pass(&mut self, reached: &[(Voice, Status)]) -> Result<bool> {
        let model = self.snapshot.model();
        let entered_ago = self.elapsed - self.entered;
        let left = self.left.as_ref().map(Left::page);
        let mut here = Vec::new();
        let mut before = Vec::new();
        for (voice, status) in reached {
            let &Voice::Object(media) = voice else {
                continue;
            };
            let page = model.slide_of(media)?;
            let marks = &model
                .slide_media(media)?
                .ok_or(ModelError::InvalidMedia)?
                .bookmarks;
            for crossing in &status.crossings {
                let mark = marks
                    .get(crossing.bookmark)
                    .ok_or(ModelError::InvalidMedia)?;
                let mut passes = Passes {
                    event: Trigger::Bookmark {
                        media,
                        name: &mark.name,
                    },
                    count: crossing.count,
                    ago_ms: crossing.ago_ms,
                    every_ms: crossing.every_ms,
                };
                if page == self.page() && crossing.ago_ms <= entered_ago {
                    here.push(passes);
                } else if page == left && crossing.ago_ms >= entered_ago {
                    passes.ago_ms -= entered_ago;
                    before.push(passes);
                }
            }
        }
        let now = self.page_time()?;
        let mut answered = match &mut self.timeline {
            Some(timeline) => timeline.pass(&here, now)?,
            None => false,
        };
        if let Some(left) = &mut self.left
            && let Some(spent) = left.spent
        {
            // A custom show that returns keeps its own copy of the page it was opened from.
            let caller = self.route.callers.last_mut().map(|caller| &mut caller.left);
            let caller = caller.filter(|c| c.page() == left.page() && c.spent == Some(spent));
            for page in [Some(left), caller].into_iter().flatten() {
                answered |= page.timeline.pass(&before, spent)?;
            }
        }
        Ok(answered)
    }
}

impl Show {
    fn key(&mut self, key: Key, now_ms: u64) -> Result<Response> {
        use Key::*;
        let command = match key {
            Space | Enter | N | Right | Down | PageDown => Command::Advance,
            Backspace | P | Left | Up | PageUp => Command::PreviousStep,
            Home => Command::Action(&ShowAction::First),
            End => Command::Action(&ShowAction::Last),
            B | Period => Command::Black(!self.state()?.black),
            Escape => Command::Exit,
        };
        self.command(command, now_ms).map(Response::from)
    }

    /// Applies one user input. Anything but `Ignored` has been consumed.
    pub fn input(&mut self, input: Input<'_>, now_ms: u64) -> Result<Response> {
        if let Input::Key(key) = input {
            return self.key(key, now_ms);
        }
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        let elapsed = state.elapsed;
        let result = match input {
            Input::Click(click) => state.click(click, now_ms),
            Input::Activate(id) => match state.arrive(now_ms) {
                Ok(true) => Ok(Response::Handled),
                Ok(false) => state.activate(id),
                Err(error) => Err(error),
            },
            Input::Key(_) => unreachable!("keys are handled above"),
        };
        state.gather(state.elapsed)?;
        if result != Ok(Response::Ignored) || elapsed != state.elapsed {
            state.renew()?;
        }
        result
            .inspect_err(|code| eprintln!("stage=show_input page={:?} code={code:?}", state.page()))
    }

    /// Hands over bookmarks that media has passed, to the page they belong to: this one, or the
    /// one just left.
    ///
    /// Pass `Turn::passed` and every status that `Tracks::play`, `recall`, `tick`, `toggle`,
    /// `command` or `report` returned at `now_ms`, once. Each pass counts at the moment it
    /// happened and follows the restart rule of its effects. Skipped bookmarks start nothing,
    /// and no click is spent. True when the page has effects bound to one of them.
    /// Do this before drawing, because it can still change the last frame of the page left.
    pub fn pass_bookmarks(&mut self, reached: &[(Voice, Status)], now_ms: u64) -> Result<bool> {
        self.command(Command::Tick, now_ms)?;
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        let answered = state.pass(reached)?;
        state.gather(state.elapsed)?;
        if answered {
            state.renew()?;
        }
        Ok(answered)
    }
}
