use super::*;
use crate::timeline::{Part, Pose};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Transition {
    /// The page entry, as in `ShowState::visit`. A Morph plan stays valid for one visit.
    pub visit: u64,
    pub from: SlideId,
    pub effect: eoc_model::TransitionEffect,
    pub duration_ms: u32,
    pub progress_ms: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudiencePage {
    pub slide: SlideId,
    pub size: eoc_model::SlideSize,
    pub display: eoc_model::SlideDisplay,
    pub fields: Arc<[(eoc_model::SlideRect, eoc_model::ResolvedBox)]>,
    pub layers: BTreeMap<(ObjectId, Part), Pose>,
    pub steps: crate::timeline::Steps,
    pub pointer: Option<[f32; 2]>,
    pub scores: Option<Scores>,
    pub countdown: Option<Timer>,
    pub transition: Option<Transition>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Overlay<'a> {
    Scores(&'a Scores),
    Countdown(Timer),
    Pointer([f32; 2]),
}

impl AudiencePage {
    /// Everything the host draws above the slide, back to front.
    pub fn overlays(&self) -> impl Iterator<Item = Overlay<'_>> {
        self.scores
            .iter()
            .map(Overlay::Scores)
            .chain(self.countdown.map(Overlay::Countdown))
            .chain(self.pointer.map(Overlay::Pointer))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Audience {
    Black,
    End,
    Slide(AudiencePage),
}

#[derive(Debug)]
pub struct Review<'a> {
    pub id: CommentId,
    pub comment: &'a Comment,
    pub thread: &'a CommentThread,
}

#[derive(Debug)]
pub struct Presenter<'a> {
    pub current: Option<Frame>,
    pub next: Option<Frame>,
    pub notes: &'a str,
    pub comments: Vec<Review<'a>>,
    pub scores: Option<ScoreSource<'a>>,
    pub elapsed_ms: u64,
    pub paused: bool,
    pub black: bool,
}

impl Playback {
    fn sample(&self) -> Result<Option<Frame>> {
        let Some(timeline) = &self.timeline else {
            return Ok(None);
        };
        // A click during the transition takes effect once the page has arrived.
        Ok(Some(match self.shown_ms(self.elapsed)? {
            Some(at) => timeline.sample(at)?,
            None => timeline.opening()?,
        }))
    }

    fn entrance(&self) -> Result<Option<Transition>> {
        let (Some(left), Some(transition)) = (&self.left, self.transition()?) else {
            return Ok(None);
        };
        let Some(duration_ms) = transition.effective_duration_ms() else {
            return Ok(None);
        };
        let at = self.elapsed - self.entered;
        if at >= u64::from(duration_ms) {
            return Ok(None);
        }
        Ok(Some(Transition {
            visit: self.visit,
            from: left.page(),
            effect: transition.effect,
            duration_ms,
            progress_ms: at as u32,
        }))
    }
}

impl Show {
    /// Call after each page change or restore, before taking frames, as `Timeline::measure` does.
    /// Surfaces taken earlier become stale.
    pub fn measure(
        &mut self,
        layout: eoc_render::Layout,
        viewport: eoc_render::Viewport,
        fonts: &mut eoc_text::Fonts,
    ) -> Result<()> {
        let state = self.live.as_mut().ok_or(Error::Exited)?;
        if let Some(timeline) = &mut state.timeline {
            timeline
                .measure(layout, viewport, fonts)
                .map_err(Error::Render)?;
            state.renew()?;
        }
        Ok(())
    }

    /// The last frame of the page being left and the first of the page arriving, while both show.
    /// They stay the same for one `Transition::visit`, so `morph::Morph` needs one plan per visit.
    pub fn transition_frames(&self) -> Result<Option<[Frame; 2]>> {
        let state = self.state()?;
        if state.entrance()?.is_none() {
            return Ok(None);
        }
        let (Some(left), Some(timeline)) = (&state.left, &state.timeline) else {
            return Ok(None);
        };
        Ok(Some([left.frame()?, timeline.opening()?]))
    }

    pub fn audience(&self, target: u64) -> Result<(Surface, Audience)> {
        let state = self.state()?;
        if state.outputs.is_none_or(|t| t.audience != target) {
            return Err(Error::WrongDisplay);
        }
        let output = if state.black {
            Audience::Black
        } else if let Some(frame) = state.sample()? {
            Audience::Slide(AudiencePage {
                slide: frame.slide,
                size: frame.size,
                display: frame.display,
                fields: frame.fields,
                layers: frame.layers,
                steps: frame.steps,
                pointer: state.laser,
                scores: state.scores(frame.slide),
                countdown: state.countdown(frame.slide)?,
                transition: state.entrance()?,
            })
        } else {
            Audience::End
        };
        Ok((state.surface(target, Role::Audience), output))
    }

    pub fn presenter(&self, target: u64) -> Result<(Surface, Presenter<'_>)> {
        let state = self.state()?;
        if state.outputs.and_then(|t| t.presenter) != Some(target) {
            return Err(Error::WrongDisplay);
        }
        let model = state.model();
        let mut notes = "";
        let mut comments = Vec::new();
        let mut scores = None;
        if let Some(page) = state.page() {
            notes = model.slide_notes(page)?;
            scores = state.score_source(page)?;
            for (id, comment) in model.comments() {
                if matches!(comment.target, CommentTarget::Slide{slide,..} if slide==page) {
                    comments.push(Review {
                        id,
                        comment,
                        thread: model.comment_thread(id)?,
                    });
                }
            }
        }
        let next = state.upcoming()?;
        Ok((
            state.surface(target, Role::Presenter),
            Presenter {
                current: state.sample()?,
                next,
                notes,
                comments,
                scores,
                elapsed_ms: state.elapsed,
                paused: state.paused,
                black: state.black,
            },
        ))
    }
}
