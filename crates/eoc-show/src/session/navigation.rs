//! Page order, history, custom shows that return, restarts and timed turns.
use std::collections::VecDeque;

use super::*;
use eoc_model::{ShowAction, ShowKind, ShowPages};

const HISTORY: usize = 65_536;
const NESTED: usize = 256;

#[derive(Clone, Copy)]
pub(super) struct Position {
    pub index: usize,
    pub slide: SlideId,
}

/// A page exactly as it was left.
#[derive(Clone)]
pub(super) struct Left {
    pub timeline: Timeline,
    /// Time spent on it, or none when its own transition was still running.
    pub spent: Option<u64>,
}

impl Left {
    pub fn page(&self) -> SlideId {
        self.timeline.page()
    }

    pub fn frame(&self) -> Result<Frame> {
        Ok(match self.spent {
            Some(at) => self.timeline.sample(at)?,
            None => self.timeline.opening()?,
        })
    }
}

/// The page that launched a returning custom show, with its place.
pub(super) struct Caller {
    pub order: Arc<[SlideId]>,
    pub position: Position,
    pub history: VecDeque<Position>,
    pub left: Left,
}

pub(super) enum Next {
    Page(Position),
    Caller,
    Restart(Position),
    Rest,
    End,
}

pub(super) struct Route {
    pub home: Arc<[SlideId]>,
    pub order: Arc<[SlideId]>,
    pub current: Option<Position>,
    pub history: VecDeque<Position>,
    pub callers: Vec<Caller>,
    pub viewed: Option<SlideId>,
    pub repeats: bool,
    pub rests: bool,
    pub closed: bool,
}

fn custom(model: &Model, name: &str) -> Result<Arc<[SlideId]>> {
    Ok(model
        .custom_shows()
        .iter()
        .find(|show| show.name == name)
        .ok_or(Error::UnknownShow)?
        .slides
        .as_slice()
        .into())
}

fn visible(
    model: &Model,
    order: &[SlideId],
    indices: impl Iterator<Item = usize>,
) -> Result<Option<Position>> {
    for index in indices {
        let slide = order[index];
        if !model.slide_hidden(slide)? {
            return Ok(Some(Position { slide, index }));
        }
    }
    Ok(None)
}

impl Route {
    pub fn new(model: &Model, start: Start<'_>, setup: &ShowSetup) -> Result<Self> {
        let order = match (start, &setup.pages) {
            (Start::Custom(name), _) => custom(model, name)?,
            (_, ShowPages::Custom(name)) => custom(model, name)?,
            (_, pages) => {
                let count = u32::try_from(model.slides().len()).map_err(|_| Error::Limit)?;
                let (first, last) = pages.bounds(count).ok_or(Error::UnknownShow)?;
                (first as usize)
                    .checked_sub(1)
                    .and_then(|first| model.slides().get(first..last as usize))
                    .ok_or(Error::WrongPage)?
                    .into()
            }
        };
        let current = match start {
            Start::Current(slide) => {
                model.slide_settings(slide)?;
                let index = order
                    .iter()
                    .position(|&id| id == slide)
                    .ok_or(Error::WrongPage)?;
                Position { index, slide }
            }
            _ => visible(model, &order, 0..order.len())?.ok_or(Error::NoPages)?,
        };
        Ok(Self {
            home: Arc::clone(&order),
            order,
            current: Some(current),
            history: VecDeque::new(),
            callers: Vec::new(),
            viewed: None,
            repeats: setup.repeats(),
            rests: setup.pause_ms > 0,
            closed: false,
        })
    }

    fn first(&self, model: &Model) -> Result<Option<Position>> {
        visible(model, &self.order, 0..self.order.len())
    }

    fn last(&self, model: &Model) -> Result<Option<Position>> {
        visible(model, &self.order, (0..self.order.len()).rev())
    }

    pub fn next(&self, model: &Model) -> Result<Next> {
        if self.closed {
            return Ok(Next::End);
        }
        if let Some(current) = self.current {
            let following = current.index + 1..self.order.len();
            if let Some(page) = visible(model, &self.order, following)? {
                return Ok(Next::Page(page));
            }
            if !self.callers.is_empty() {
                return Ok(Next::Caller);
            }
        }
        if !self.repeats {
            return Ok(Next::End);
        }
        Ok(match visible(model, &self.home, 0..self.home.len())? {
            None => Next::End,
            Some(_) if self.current.is_some() && self.rests => Next::Rest,
            Some(page) => Next::Restart(page),
        })
    }

    /// The previous visible page, with the number of history entries it uses up.
    fn previous(&self, model: &Model) -> Result<Option<(Position, usize)>> {
        for (used, &page) in self.history.iter().rev().enumerate() {
            if !model.slide_hidden(page.slide)? {
                return Ok(Some((page, used + 1)));
            }
        }
        let end = self.current.map_or(self.order.len(), |p| p.index);
        Ok(visible(model, &self.order, (0..end).rev())?.map(|page| (page, self.history.len())))
    }

    // A repeated page resolves to its nearest occurrence from here on.
    fn jump(&self, model: &Model, slide: SlideId) -> Result<Position> {
        model.slide_settings(slide)?;
        let here = self.current.map_or(0, |p| p.index);
        let index = (here..self.order.len())
            .chain(0..here)
            .find(|&i| self.order[i] == slide)
            .or(self
                .current
                .or(self.history.back().copied())
                .map(|p| p.index))
            .ok_or(Error::WrongPage)?;
        Ok(Position { index, slide })
    }
}

impl Playback {
    pub(super) fn open(&self, slide: SlideId) -> Result<Timeline> {
        let (animations, narration) = (self.setup.animations, self.setup.narration);
        Ok(Timeline::playing(
            &self.snapshot,
            slide,
            animations,
            narration,
        )?)
    }

    /// Going back starts nothing on the page again.
    fn enter(
        &mut self,
        next: Option<Position>,
        timeline: Option<Timeline>,
        at: u64,
        reverse: bool,
    ) {
        self.route.viewed = self.page().or(self.route.viewed);
        self.route.current = next;
        self.route.closed = false;
        self.entered = at;
        self.auto_at = None;
        self.timeline = timeline;
        self.laser = None;
        self.visit = self.visit.wrapping_add(1);
        self.media.push(MediaCue::Turn {
            page: self.page(),
            reverse,
        });
        eprintln!(
            "stage=show_turn slide={:?} elapsed_ms={at} visit={}",
            self.page(),
            self.visit
        );
    }

    fn leave(&mut self, spent: Option<u64>) {
        self.left = self
            .timeline
            .take()
            .map(|timeline| Left { timeline, spent });
    }

    fn change(&mut self, next: Option<Position>, at: u64) -> Result<()> {
        let timeline = next.map(|p| self.open(p.slide)).transpose()?;
        self.gather(at)?;
        let spent = self.shown_ms(at)?;
        if let Some(current) = self.route.current {
            if self.route.history.len() == HISTORY {
                self.route.history.pop_front();
            }
            self.route.history.push_back(current);
        }
        self.leave(spent);
        self.enter(next, timeline, at, false);
        Ok(())
    }

    pub(super) fn follow(&mut self, next: Next, at: u64) -> Result<()> {
        match next {
            Next::Page(page) => self.change(Some(page), at),
            Next::Caller => self.come_back(at).map(drop),
            Next::Restart(page) => {
                self.change(Some(page), at)?;
                self.route.callers.clear();
                if self.route.order != self.route.home {
                    self.route.history.clear();
                    self.route.order = Arc::clone(&self.route.home);
                }
                Ok(())
            }
            Next::Rest | Next::End => self.change(None, at),
        }
    }

    pub(super) fn go_to(&mut self, slide: SlideId) -> Result<()> {
        let page = self.route.jump(self.model(), slide)?;
        self.change(Some(page), self.elapsed)
    }

    fn come_back(&mut self, at: u64) -> Result<bool> {
        if self.route.callers.is_empty() {
            return Ok(false);
        }
        self.gather(at)?;
        let Some(caller) = self.route.callers.pop() else {
            return Ok(false);
        };
        self.left = None;
        self.enter(
            Some(caller.position),
            Some(caller.left.timeline),
            at.saturating_sub(caller.left.spent.unwrap_or(0)),
            true,
        );
        self.route.order = caller.order;
        self.route.history = caller.history;
        Ok(true)
    }

    pub(super) fn previous_page(&mut self) -> Result<bool> {
        let Some((page, used)) = self.route.previous(self.model())? else {
            return self.come_back(self.elapsed);
        };
        let mut timeline = self.open(page.slide)?;
        timeline.finish_main_sequence()?;
        self.gather(self.elapsed)?;
        let kept = self.route.history.len() - used;
        self.route.history.truncate(kept);
        self.left = None;
        self.enter(Some(page), Some(timeline), self.elapsed, true);
        Ok(true)
    }

    pub(super) fn next_page(&mut self) -> Result<()> {
        let next = self.route.next(self.model())?;
        if self.page().is_none() && matches!(next, Next::End) {
            return Err(Error::Ended);
        }
        self.follow(next, self.elapsed)
    }

    fn custom_show(&mut self, name: &str, returns: bool) -> Result<()> {
        let order = custom(self.model(), name)?;
        let first = visible(self.model(), &order, 0..order.len())?.ok_or(Error::NoPages)?;
        let position = self.route.current.ok_or(Error::Ended)?;
        if returns && self.route.callers.len() == NESTED {
            return Err(Error::Limit);
        }
        let spent = self.shown_ms(self.elapsed)?;
        let timeline = self.open(first.slide)?;
        self.gather(self.elapsed)?;
        self.leave(spent);
        self.enter(Some(first), Some(timeline), self.elapsed, false);
        let history = std::mem::take(&mut self.route.history);
        let order = std::mem::replace(&mut self.route.order, order);
        if returns && let Some(left) = self.left.clone() {
            self.route.callers.push(Caller {
                order,
                position,
                history,
                left,
            });
        }
        Ok(())
    }

    pub(super) fn perform(&mut self, action: &ShowAction) -> Result<bool> {
        let edge = match action {
            ShowAction::Next => {
                self.next_page()?;
                return Ok(true);
            }
            ShowAction::Previous => return self.previous_page(),
            ShowAction::First => self.route.first(self.model())?,
            ShowAction::Last => self.route.last(self.model())?,
            ShowAction::LastViewed => {
                let Some(slide) = self.route.viewed else {
                    return Ok(false);
                };
                self.go_to(slide)?;
                return Ok(true);
            }
            ShowAction::End => {
                self.page().ok_or(Error::Ended)?;
                self.change(None, self.elapsed)?;
                self.route.closed = true;
                return Ok(true);
            }
            ShowAction::Custom { name, returns } => {
                self.custom_show(name, *returns)?;
                return Ok(true);
            }
        };
        self.change(Some(edge.ok_or(Error::NoPages)?), self.elapsed)?;
        Ok(true)
    }

    pub(super) fn leave_custom(&mut self) -> Result<bool> {
        self.come_back(self.elapsed)
    }

    pub(super) fn kiosk(&self) -> bool {
        matches!(self.setup.kind, ShowKind::Kiosk { .. })
    }

    pub(super) fn click_turns(&self, page: SlideId) -> Result<bool> {
        let rule = self.model().slide_transition(page)?;
        // Ignoring the timer must not strand a page that only the timer could leave.
        Ok(rule.on_click() || !self.setup.timings && rule.advance_after_ms.is_some())
    }

    fn due(&self) -> Result<Option<(u64, Next)>> {
        let next = self.route.next(self.model())?;
        let (Some(page), Some(timeline)) = (self.page(), &self.timeline) else {
            return Ok(match next {
                Next::Restart(_) => self
                    .entered
                    .checked_add(u64::from(self.setup.pause_ms))
                    .map(|at| (at, next)),
                _ => None,
            });
        };
        let settled = if self.kiosk() {
            timeline.unattended_end_ms()?
        } else {
            timeline.timed_end_ms()?
        };
        let wait = self
            .model()
            .slide_transition(page)?
            .advance_after_ms
            .filter(|_| self.setup.timings);
        let begun = self
            .entered
            .checked_add(self.duration()?)
            .ok_or(Error::Limit)?;
        let add = |at: u64, more: u64| at.checked_add(more).ok_or(Error::Limit);
        if let (Some(wait), Some(settled)) = (wait, settled) {
            let at = add(add(begun, settled)?, wait.into())?;
            // Every page lasts, so a loop of zero-length pages cannot spin.
            return Ok(Some((at.max(add(self.entered, 1)?), next)));
        }
        let ShowKind::Kiosk { restart_ms } = self.setup.kind else {
            return Ok(None);
        };
        let Some(first) = visible(self.model(), &self.route.home, 0..self.route.home.len())? else {
            return Ok(None);
        };
        let idle = add(begun, settled.unwrap_or(0))?.max(self.touched);
        Ok(Some((
            add(idle, restart_ms.into())?.max(add(self.entered, 1)?),
            Next::Restart(first),
        )))
    }

    pub(super) fn schedule(&mut self) -> Result<bool> {
        let mut advanced = false;
        let mut lap = None;
        while let Some((at, next)) = self.due()? {
            if self.elapsed < at {
                break;
            }
            let restarted = matches!(next, Next::Restart(_));
            self.follow(next, at)?;
            self.auto_at = Some(at);
            advanced = true;
            if restarted {
                // Unattended laps repeat exactly, so skip whole ones after a long sleep.
                if let Some(before) = lap.replace(at) {
                    let length = at - before;
                    self.entered += (self.elapsed - at) / length * length;
                    lap = None;
                    self.auto_at = Some(self.entered);
                }
            }
        }
        Ok(advanced)
    }
}

impl Show {
    pub fn setup(&self) -> Result<&ShowSetup> {
        Ok(&self.state()?.setup)
    }

    /// Show time of the next turn that needs no input, for waking the host.
    pub fn next_turn_ms(&self) -> Result<Option<u64>> {
        Ok(self.state()?.due()?.map(|(at, _)| at))
    }

    /// How many custom shows will return to the page that opened them.
    pub fn returning(&self) -> Result<usize> {
        Ok(self.state()?.route.callers.len())
    }
}

impl Playback {
    pub(super) fn upcoming(&self) -> Result<Option<Frame>> {
        Ok(match self.route.next(self.model())? {
            Next::Page(page) | Next::Restart(page) => Some(self.open(page.slide)?.sample(0)?),
            Next::Caller => {
                let caller = self.route.callers.last();
                caller.map(|caller| caller.left.frame()).transpose()?
            }
            Next::Rest | Next::End => None,
        })
    }

    pub(super) fn next_slide(&self) -> Result<Option<SlideId>> {
        Ok(match self.route.next(self.model())? {
            Next::Page(page) | Next::Restart(page) => Some(page.slide),
            Next::Caller => self.route.callers.last().map(|caller| caller.left.page()),
            Next::Rest | Next::End => None,
        })
    }
}
