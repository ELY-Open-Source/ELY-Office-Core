use std::fmt::Write;
use std::sync::Arc;

use super::{Copy, Result, SlideLossKind};
use crate::{
    AnimationClock, AnimationEffect, AnimationStart, BehaviorChange, Model, ModelError, Segment,
    SlideAnimation, SlideId, SlideSize, VectorPath,
};

// Motion paths are fractions of the page, so another page size needs other numbers.
fn motion(path: &str, from: SlideSize, to: SlideSize) -> Result<String> {
    let mut text = String::new();
    let mut add = |command: char, points: &[[i64; 2]]| -> Result<()> {
        text.push(command);
        for [x, y] in points {
            write!(
                text,
                " {} {}",
                *x as f64 / to.width_emu as f64,
                *y as f64 / to.height_emu as f64
            )
            .map_err(|_| ModelError::ResourceLimit)?;
        }
        text.push(' ');
        Ok(())
    };
    for segment in VectorPath::motion(path, from)?.segments {
        match segment {
            Segment::Move(a) => add('M', &[a])?,
            Segment::Line(a) => add('L', &[a])?,
            Segment::Cubic(a, b, c) => add('C', &[a, b, c])?,
            Segment::Close => add('Z', &[])?,
            Segment::Quadratic(..) => return Err(ModelError::InvalidAnimation),
        }
    }
    Ok(text.trim_end().to_owned())
}

fn resize(effect: &mut AnimationEffect, from: SlideSize, to: SlideSize) -> Result<()> {
    match effect {
        AnimationEffect::Path(path) => *path = motion(path, from, to)?,
        AnimationEffect::Custom(custom) => {
            for item in &mut Arc::make_mut(custom).behaviors {
                if let BehaviorChange::Move { path, .. } = &mut item.change {
                    *path = motion(path, from, to)?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// How an effect has to change when effects before it are missing.
#[derive(Clone, Copy)]
enum Link {
    Keep,
    /// The step lost its first effects.
    Start,
    /// The preceding effect is missing. The offset in the block still gives the same time.
    Block(u32),
    /// The block lost its first effect.
    After(u32),
    /// The effect now follows an earlier one.
    Shift,
}

/// Follows the click steps of a list while some of its effects are left out.
pub(in crate::slide) struct Steps {
    clock: AnimationClock,
    head: Option<AnimationStart>,
    link: Link,
    alive: bool,
    block: bool,
    gap: bool,
}

impl Steps {
    /// An effect without a step of its own may only open an empty list.
    pub(in crate::slide) fn new(empty: bool) -> Self {
        Self {
            clock: AnimationClock::default(),
            head: None,
            link: Link::Keep,
            alive: empty,
            block: empty,
            gap: false,
        }
    }

    pub(in crate::slide) fn enter(&mut self, model: &Model, effect: &SlideAnimation) -> Result<()> {
        let cue = self.clock.place(effect, model.animation_units(effect)?)?;
        let offset = u32::try_from(cue.offset_ms).map_err(|_| ModelError::ResourceLimit)?;
        self.link = if !effect.start.follows() {
            self.head = Some(effect.start.clone());
            self.alive = false;
            Link::Keep
        } else if !self.alive {
            Link::Start
        } else if effect.start == AnimationStart::AfterPrevious {
            if self.gap { Link::Shift } else { Link::Keep }
        } else if !self.block {
            Link::After(offset)
        } else if self.gap && effect.start == AnimationStart::WithPrevious {
            Link::Block(offset)
        } else {
            Link::Keep
        };
        if !matches!(
            effect.start,
            AnimationStart::WithPrevious | AnimationStart::WithBlock
        ) {
            self.block = false;
        }
        Ok(())
    }

    /// Records a kept effect and reports whether its place in the show changed.
    pub(in crate::slide) fn keep(
        &mut self,
        value: &mut SlideAnimation,
        rebind: impl FnOnce(&AnimationStart) -> Option<AnimationStart>,
    ) -> bool {
        self.alive = true;
        self.block = true;
        self.gap = false;
        match self.link {
            Link::Keep => return false,
            Link::Shift => {}
            Link::Start => {
                value.start = self
                    .head
                    .as_ref()
                    .and_then(rebind)
                    .unwrap_or(AnimationStart::Click);
            }
            Link::Block(offset) => {
                value.start = AnimationStart::WithBlock;
                value.delay_ms = offset;
                return false;
            }
            Link::After(offset) => {
                value.start = AnimationStart::AfterPrevious;
                value.delay_ms = offset;
            }
        }
        true
    }

    pub(in crate::slide) fn skip(&mut self) {
        self.gap = true;
    }
}

impl Copy<'_> {
    pub(super) fn effects(
        &mut self,
        model: &mut Model,
        page: SlideId,
        to: SlideId,
        effects: &[SlideAnimation],
        all: bool,
    ) -> Result<()> {
        let mut result = model.slide_animations(to)?.to_vec();
        let count = result.len();
        let mut steps = Steps::new(result.is_empty());
        let sizes = self.source.slide_size().zip(model.slide_size());
        for (index, effect) in effects.iter().enumerate() {
            steps.enter(self.source, effect)?;
            let target = self.ids.get(&effect.target);
            let known = target.is_some();
            let silent = match target {
                Some(&id) if effect.effect.calls_media() => model.slide_media(id)?.is_none(),
                _ => false,
            };
            if !known || silent || self.how.limits.effects.contains(&(page, index)) {
                if known {
                    self.lose(page, Some(effect.target), SlideLossKind::Animation(index));
                } else if all {
                    self.lose(page, None, SlideLossKind::AnimationTarget(effect.target));
                }
                steps.skip();
                continue;
            }
            let trigger = match &effect.start {
                AnimationStart::Object(id) | AnimationStart::Bookmark { media: id, .. } => {
                    Some(*id)
                }
                _ => None,
            };
            let copied = match effect.rebound(&self.ids) {
                Ok(mut value) => {
                    if let Some((from, size)) = sizes
                        && from != size
                    {
                        resize(&mut value.effect, from, size)?;
                    }
                    Some(value)
                }
                Err(ModelError::InvalidAnimation) if trigger.is_some() => None,
                Err(error) => return Err(error),
            };
            let Some(mut value) =
                copied.filter(|value| trigger.is_none() || value.validate(model, to).is_ok())
            else {
                self.lose(
                    page,
                    Some(effect.target),
                    SlideLossKind::AnimationTrigger(trigger.ok_or(ModelError::InvalidAnimation)?),
                );
                steps.skip();
                continue;
            };
            let ids = &self.ids;
            let moved = steps.keep(&mut value, |head| {
                let mut probe = effect.clone();
                probe.start = head.clone();
                let probe = probe.rebound(ids).ok()?;
                probe.validate(model, to).is_ok().then_some(probe.start)
            });
            if moved {
                self.lose(page, Some(effect.target), SlideLossKind::AnimationSequence);
            }
            result.push(value);
        }
        if result.len() != count {
            model.set_slide_animations(to, result)?;
        }
        for &id in self.ids.values() {
            if model.objects.get(&id).is_some_and(|e| e.slide == Some(to)) {
                model.sum_up_calls(to, id)?;
            }
        }
        Ok(())
    }
}
