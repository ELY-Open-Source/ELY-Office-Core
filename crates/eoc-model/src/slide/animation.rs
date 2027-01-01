use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

use super::{BoxDesign, SlideId};
use crate::{
    ChangeSet, EditTarget, Model, ModelError, ObjectId, SlideSize, Transaction, VectorPath,
};

mod behavior;
mod branch;
mod formula;
mod media;
mod path;
mod schedule;
mod targets;
mod units;

pub use behavior::{
    AnimatedProperty, AnimatedState, BEHAVIOR_SCALE, Behavior, BehaviorChange, BehaviorKey,
    CustomEffect, EffectClass, PropertyCourse, RevealPattern, TURN_SCALE,
};
pub use branch::{AnimationBranch, AnimationNext, AnimationRestart};
pub use formula::{AnimatedBox, AnimationFormula, FormulaInput};
pub use media::MediaCall;
pub use path::{MotionGuide, MotionOrigin};
pub use schedule::{AnimationClock, AnimationCue};
pub use targets::{AnimationFailure, AnimationFault};

type Result<T> = std::result::Result<T, ModelError>;

fn paragraph_starts<'a>(
    design: Option<&'a BoxDesign>,
    segments: impl Iterator + 'a,
) -> impl Iterator<Item = usize> + 'a {
    let mut breaks = design.into_iter().flat_map(|d| &d.soft_breaks).peekable();
    segments.enumerate().filter_map(move |(index, _)| {
        breaks
            .next_if(|&&mark| mark as usize == index)
            .is_none()
            .then_some(index)
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnimationEffect {
    Appear,
    FadeIn,
    FlyIn,
    WipeIn,
    ZoomIn,
    FloatIn,
    GrowShrink,
    Blink,
    Disappear,
    FadeOut,
    FlyOut,
    WipeOut,
    ZoomOut,
    FloatOut,
    Path(String),
    /// Has no look of its own. Its target must be a media object.
    Media(MediaCall),
    /// Starts its target, a media object, at the bookmark of this name.
    PlayBookmark(String),
    /// Does what its behaviors say. Its duration is theirs.
    Custom(Arc<CustomEffect>),
}

impl AnimationEffect {
    pub const PRESETS: [Self; 14] = [
        Self::Appear,
        Self::FadeIn,
        Self::FlyIn,
        Self::WipeIn,
        Self::ZoomIn,
        Self::FloatIn,
        Self::GrowShrink,
        Self::Blink,
        Self::Disappear,
        Self::FadeOut,
        Self::FlyOut,
        Self::WipeOut,
        Self::ZoomOut,
        Self::FloatOut,
    ];

    pub fn entrance(&self) -> bool {
        matches!(
            self,
            Self::Appear | Self::FadeIn | Self::FlyIn | Self::WipeIn | Self::ZoomIn | Self::FloatIn
        ) || self.class() == Some(EffectClass::Entrance)
    }

    pub fn exit(&self) -> bool {
        matches!(
            self,
            Self::Disappear
                | Self::FadeOut
                | Self::FlyOut
                | Self::WipeOut
                | Self::ZoomOut
                | Self::FloatOut
        ) || self.class() == Some(EffectClass::Exit)
    }

    fn class(&self) -> Option<EffectClass> {
        match self {
            Self::Custom(effect) => Some(effect.class),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationDirection {
    Left,
    Right,
    Up,
    Down,
    UpLeft,
    UpRight,
    DownLeft,
    DownRight,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnimationStart {
    Click,
    WithPrevious,
    /// Shares the delay origin of the previous effect, so it can begin before that effect.
    WithBlock,
    AfterPrevious,
    Object(ObjectId),
    Bookmark {
        media: ObjectId,
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationEnd {
    Hold,
    Reset,
    Hide,
    /// Stays visible until the next click after it started.
    HideOnClick,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimationBuild {
    Whole,
    Background,
    Paragraphs,
    Words,
    Characters,
    Paragraph(u32),
    /// The last paragraph is included and follows the first.
    ParagraphRange {
        first: u32,
        last: u32,
    },
    /// UTF-8 bytes of the object's own text, on grapheme boundaries.
    TextRange {
        start: u32,
        end: u32,
    },
    ListLevel(u8),
    /// The axes, grid lines, titles and legend behind the data.
    ChartFrame,
    Series(u32),
    Category(u32),
    /// An edit removed the content. It cannot be published until the effect is changed or removed.
    Missing,
}

/// How a paragraph, list level or text range is divided when its text appears in steps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AnimationSplit {
    #[default]
    None,
    Words,
    Characters,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SlideAnimation {
    pub target: ObjectId,
    pub effect: AnimationEffect,
    pub direction: Option<AnimationDirection>,
    pub start: AnimationStart,
    /// Anything but the default needs a start on an object or a bookmark.
    pub branch: AnimationBranch,
    pub delay_ms: u32,
    pub duration_ms: u32,
    /// None repeats until stopped.
    pub repeat: Option<f64>,
    /// Stops repeating at this active time even when the count is not reached.
    pub repeat_for_ms: Option<u32>,
    /// The next click ends the effect.
    pub stop_on_click: bool,
    pub auto_reverse: bool,
    pub exit: AnimationEnd,
    pub build: AnimationBuild,
    pub split: AnimationSplit,
    pub interval_ms: u32,
    /// Steps start from the last unit.
    pub backwards: bool,
    pub accelerate: f64,
    pub decelerate: f64,
    pub motion: MotionGuide,
}

impl SlideAnimation {
    pub fn new(target: ObjectId, effect: AnimationEffect) -> Self {
        Self {
            target,
            effect,
            direction: None,
            start: AnimationStart::Click,
            branch: AnimationBranch::Standard,
            delay_ms: 0,
            duration_ms: 500,
            repeat: Some(1.),
            repeat_for_ms: None,
            stop_on_click: false,
            auto_reverse: false,
            exit: AnimationEnd::Hold,
            build: AnimationBuild::Whole,
            split: AnimationSplit::None,
            interval_ms: 0,
            backwards: false,
            accelerate: 0.,
            decelerate: 0.,
            motion: MotionGuide::default(),
        }
    }

    pub fn rebound(&self, ids: &BTreeMap<ObjectId, ObjectId>) -> Result<Self> {
        let lookup = |id: &ObjectId| ids.get(id).copied().ok_or(ModelError::InvalidAnimation);
        let mut copy = self.clone();
        copy.target = lookup(&self.target)?;
        match &mut copy.start {
            AnimationStart::Object(id) | AnimationStart::Bookmark { media: id, .. } => {
                *id = lookup(id)?
            }
            _ => {}
        }
        Ok(copy)
    }

    pub fn validate(&self, model: &Model, slide: SlideId) -> Result<()> {
        let check = |id| Self::on_page(model, id, slide);
        check(self.target)?;
        match &self.start {
            AnimationStart::Object(id) => check(*id)?,
            AnimationStart::Bookmark { media, name } => {
                check(*media)?;
                if !model
                    .slide_media(*media)?
                    .is_some_and(|m| m.bookmark_ms(name).is_some())
                {
                    return Err(ModelError::InvalidAnimation);
                }
            }
            _ => {}
        }
        if !(0.0..=1.0).contains(&self.accelerate)
            || !(0.0..=1.0).contains(&self.decelerate)
            || self.accelerate + self.decelerate > 1.
            || self.repeat.is_some_and(|n| {
                !n.is_finite() || n <= 0. || n * f64::from(self.duration_ms) * 2. >= u64::MAX as f64
            })
            || (self.repeat.is_none() && self.duration_ms == 0)
            || self.repeat_for_ms == Some(0)
            || self.branch != AnimationBranch::Standard && self.start.main()
        {
            return Err(ModelError::InvalidAnimation);
        }
        if let Some(direction) = self.direction {
            use AnimationEffect::*;
            match self.effect {
                FlyIn | FlyOut | FloatIn | FloatOut => {}
                WipeIn | WipeOut
                    if matches!(
                        direction,
                        AnimationDirection::Left
                            | AnimationDirection::Right
                            | AnimationDirection::Up
                            | AnimationDirection::Down
                    ) => {}
                _ => return Err(ModelError::InvalidAnimation),
            }
        }
        let size = model.slide_size().unwrap_or(SlideSize {
            width_emu: 1,
            height_emu: 1,
        });
        if let AnimationEffect::Custom(effect) = &self.effect {
            effect.validate(size)?;
            if u64::from(self.duration_ms) != effect.length_ms() {
                return Err(ModelError::InvalidAnimation);
            }
        }
        if let AnimationEffect::Path(text) = &self.effect {
            VectorPath::motion(text, size)?;
        } else if self.motion != MotionGuide::default() {
            return Err(ModelError::InvalidAnimation);
        }
        self.check_call(model)?;
        use AnimationBuild::*;
        if (self.interval_ms != 0 || self.backwards) && !self.stepped()
            || self.split != AnimationSplit::None
                && !matches!(
                    self.build,
                    Paragraph(_) | ParagraphRange { .. } | TextRange { .. } | ListLevel(_)
                )
        {
            return Err(ModelError::InvalidAnimation);
        }
        self.part_exists(model)?
            .then_some(())
            .ok_or(ModelError::InvalidAnimation)
    }
}

impl Model {
    pub fn animation_paragraphs(
        &self,
        target: ObjectId,
    ) -> Result<impl Iterator<Item = (Range<usize>, u8)> + '_> {
        let lines = self.presented_box(target)?.paragraphs;
        let mut starts = paragraph_starts(self.box_design(target)?, 0..lines.len()).peekable();
        Ok(std::iter::from_fn(move || {
            let first = starts.next()?;
            let end = starts.peek().copied().unwrap_or(lines.len());
            let paragraph = &lines[first];
            Some((
                paragraph.bytes.start..lines[end - 1].bytes.end,
                paragraph.level,
            ))
        }))
    }

    pub fn slide_animations(&self, slide: SlideId) -> Result<&[SlideAnimation]> {
        self.slide_settings(slide)?;
        Ok(self.deck.animations.get(&slide).map_or(&[], |a| a.as_ref()))
    }

    pub fn set_slide_animations(
        &mut self,
        slide: SlideId,
        mut items: Vec<SlideAnimation>,
    ) -> Result<()> {
        branch::settle(&mut items);
        self.slide_settings(slide)?;
        self.check_document_input()?;
        for item in &items {
            item.validate(self, slide)?;
        }
        let before = self.deck.animations.get(&slide).cloned();
        let before = before.as_deref().unwrap_or_default();
        if items.is_empty() {
            self.deck.animations.remove(&slide);
        } else if before != items {
            self.deck.animations.insert(slide, items.into());
        }
        self.follow_calls(slide, before)
    }

    pub(super) fn copy_animations(
        &mut self,
        from: SlideId,
        to: SlideId,
        ids: &BTreeMap<ObjectId, ObjectId>,
    ) -> Result<()> {
        let Some(original) = self.deck.animations.get(&from) else {
            return Ok(());
        };
        let items = original
            .iter()
            .map(|item| item.rebound(ids))
            .collect::<Result<_>>()?;
        self.set_slide_animations(to, items)
    }

    pub(crate) fn validate_animations(&self, page: SlideId) -> Result<()> {
        if let Some(effects) = self.deck.animations.get(&page) {
            for effect in effects.iter() {
                effect.validate(self, page)?;
            }
        }
        Ok(())
    }

    pub(crate) fn check_animation_edits(&self, previous: &Self, changes: &ChangeSet) -> Result<()> {
        if self.deck.animations.is_empty() {
            return Ok(());
        }
        let mut pages = BTreeSet::new();
        for id in &changes.updated {
            if let Some(page) = self.entry(*id)?.slide {
                pages.insert(page);
            }
        }
        for id in &changes.removed {
            // An undo reports the objects of the newer model as removed.
            if let Some(page) = previous.entry(*id).or_else(|_| self.entry(*id))?.slide {
                pages.insert(page);
            }
        }
        pages.extend(changes.slides.iter().copied());
        for page in pages {
            self.validate_animations(page)?;
        }
        Ok(())
    }
}

fn index(at: usize, len: usize) -> Result<()> {
    if at < len {
        Ok(())
    } else {
        Err(ModelError::InvalidPosition { index: at, len })
    }
}

impl Transaction<'_> {
    pub fn set_slide_animations(
        &mut self,
        slide: SlideId,
        items: Vec<SlideAnimation>,
    ) -> Result<()> {
        let before = self.0.slide_animations(slide)?;
        if before == items {
            return Ok(());
        }
        let common = before
            .iter()
            .zip(&items)
            .take_while(|(a, b)| a == b)
            .count();
        let suffix = before[common..]
            .iter()
            .rev()
            .zip(items[common..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        for item in before[common..before.len() - suffix]
            .iter()
            .chain(&items[common..items.len() - suffix])
        {
            self.0.check_edit_target(EditTarget::Object(item.target))?;
        }
        self.0.set_slide_animations(slide, items)
    }

    pub fn insert_animation(
        &mut self,
        slide: SlideId,
        at: usize,
        item: SlideAnimation,
    ) -> Result<()> {
        let mut items = self.0.slide_animations(slide)?.to_vec();
        if at > items.len() {
            return Err(ModelError::InvalidPosition {
                index: at,
                len: items.len(),
            });
        }
        items.insert(at, item);
        self.set_slide_animations(slide, items)
    }

    pub fn replace_animation(
        &mut self,
        slide: SlideId,
        at: usize,
        item: SlideAnimation,
    ) -> Result<()> {
        let mut items = self.0.slide_animations(slide)?.to_vec();
        index(at, items.len())?;
        items[at] = item;
        self.set_slide_animations(slide, items)
    }

    pub fn remove_animation(&mut self, slide: SlideId, at: usize) -> Result<SlideAnimation> {
        let mut items = self.0.slide_animations(slide)?.to_vec();
        index(at, items.len())?;
        let removed = items.remove(at);
        self.set_slide_animations(slide, items)?;
        Ok(removed)
    }

    pub fn move_animation(&mut self, slide: SlideId, from: usize, to: usize) -> Result<()> {
        let mut items = self.0.slide_animations(slide)?.to_vec();
        index(from, items.len())?;
        index(to, items.len())?;
        if from != to {
            let item = items.remove(from);
            items.insert(to, item);
            self.set_slide_animations(slide, items)?;
        }
        Ok(())
    }
}
