//! Calls that start, hold or stop media are steps of the animation list.
use std::collections::BTreeSet;
use std::sync::Arc;

use super::{
    AnimationBuild, AnimationClock, AnimationEffect, AnimationEnd, AnimationStart, Result,
    SlideAnimation,
};
use crate::slide::transfer::Steps;
use crate::{MediaStart, Model, ModelError, ObjectId, SlideId, SlideMedia};

/// What an effect asks of the media object it targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCall {
    /// Goes on from where the media stands.
    Play,
    /// Starts at this offset from the trimmed start of the clip.
    PlayFrom(u64),
    Pause,
    Stop,
    /// Pauses media that plays, and plays media that does not.
    Toggle,
}

impl MediaCall {
    pub fn plays(self) -> bool {
        matches!(self, Self::Play | Self::PlayFrom(_))
    }
}

impl AnimationEffect {
    pub fn media_call(&self) -> Option<MediaCall> {
        match self {
            Self::Media(call) => Some(*call),
            _ => None,
        }
    }

    pub fn calls_media(&self) -> bool {
        matches!(self, Self::Media(_) | Self::PlayBookmark(_))
    }

    /// Whether it plays media whatever that does at the moment.
    fn plays_media(&self) -> bool {
        match self {
            Self::Media(call) => call.plays(),
            Self::PlayBookmark(_) => true,
            _ => false,
        }
    }
}

impl SlideMedia {
    /// Where playback from a bookmark starts, counted from the trimmed start of the clip.
    pub fn bookmark_ms(&self, name: &str) -> Option<u64> {
        let mark = self.bookmarks.iter().find(|mark| mark.name == name)?;
        Some(mark.position_ms.saturating_sub(self.trim_start_ms))
    }

    /// How long effects that come after a call that plays wait for it.
    fn call_ms(&self, effect: &AnimationEffect) -> u32 {
        let from = match effect {
            AnimationEffect::Media(MediaCall::PlayFrom(at)) => *at,
            AnimationEffect::PlayBookmark(name) => self.bookmark_ms(name).unwrap_or(0),
            _ => 0,
        };
        self.duration_ms
            .filter(|_| !self.loop_playback)
            .and_then(|length| self.clip_end(length).ok())
            .and_then(|end| u32::try_from((end - self.trim_start_ms).saturating_sub(from)).ok())
            .map_or(1, |rest| rest.max(1))
    }
}

/// The part of the list that each effect belongs to, named after how it is reached.
fn places(items: &[SlideAnimation]) -> impl Iterator<Item = (MediaStart, &SlideAnimation)> {
    items.iter().scan(MediaStart::Automatic, |place, item| {
        match item.start {
            AnimationStart::Click => *place = MediaStart::InSequence,
            AnimationStart::Object(_) | AnimationStart::Bookmark { .. } => {
                *place = MediaStart::OnClick;
            }
            _ => {}
        }
        Some((*place, item))
    })
}

fn starts(item: &SlideAnimation, id: ObjectId) -> bool {
    let toggles = item.effect == AnimationEffect::Media(MediaCall::Toggle);
    item.target == id && (toggles || item.effect.plays_media())
}

fn summary(items: &[SlideAnimation], id: ObjectId) -> MediaStart {
    places(items)
        .find(|(place, item)| *place != MediaStart::OnClick && starts(item, id))
        .map_or(MediaStart::OnClick, |(place, _)| place)
}

fn insert(items: &mut Vec<SlideAnimation>, mut call: SlideAnimation, start: MediaStart) {
    if start == MediaStart::InSequence {
        let end = places(items)
            .enumerate()
            .filter(|(_, (place, _))| *place != MediaStart::OnClick)
            .last()
            .map_or(0, |(index, _)| index + 1);
        call.start = AnimationStart::Click;
        items.insert(end, call);
        return;
    }
    call.start = AnimationStart::WithPrevious;
    let mut at = items
        .iter()
        .take_while(|item| {
            item.start == AnimationStart::WithPrevious
                && item.delay_ms == 0
                && item.effect.calls_media()
        })
        .count();
    if let Some(next) = items
        .get_mut(at)
        .filter(|item| item.start == AnimationStart::AfterPrevious)
    {
        // What came first has waited for nothing, and what follows a call keeps following it.
        match at.checked_sub(1) {
            Some(before) => at = before,
            None => next.start = AnimationStart::WithPrevious,
        }
    }
    items.insert(at, call);
}

impl SlideAnimation {
    pub(super) fn check_call(&self, model: &Model) -> Result<()> {
        if !self.effect.calls_media() {
            return Ok(());
        }
        let plays = self.effect.plays_media();
        let plain = self.build == AnimationBuild::Whole
            && !self.auto_reverse
            && !self.stop_on_click
            && self.repeat_for_ms.is_none()
            && self.accelerate == 0.
            && self.decelerate == 0.;
        let ending = match self.exit {
            AnimationEnd::Hold => plays || self.repeat == Some(1.),
            // The clip goes back to its first picture.
            AnimationEnd::Reset => plays,
            AnimationEnd::Hide | AnimationEnd::HideOnClick => false,
        };
        let media = model.slide_media(self.target)?;
        let found = match &self.effect {
            AnimationEffect::PlayBookmark(name) => {
                media.is_some_and(|media| media.bookmark_ms(name).is_some())
            }
            _ => media.is_some(),
        };
        if plain && ending && found {
            Ok(())
        } else {
            Err(ModelError::InvalidAnimation)
        }
    }
}

impl Model {
    /// The list without some of its effects. The others keep their steps and begin times,
    /// except that effects after a missing one move up.
    pub fn animations_without(
        &self,
        slide: SlideId,
        skip: impl Fn(usize, &SlideAnimation) -> bool,
    ) -> Result<Vec<SlideAnimation>> {
        let mut steps = Steps::new(true);
        let mut clock = AnimationClock::default();
        let mut kept = Vec::new();
        for (index, item) in self.slide_animations(slide)?.iter().enumerate() {
            steps.enter(self, item)?;
            if skip(index, item) {
                steps.skip();
                continue;
            }
            let blocked = item.start == AnimationStart::WithBlock;
            let mut item = item.clone();
            steps.keep(&mut item, |head| Some(head.clone()));
            let before = clock.previous().map_or(0, |cue| cue.offset_ms);
            if item.start == AnimationStart::WithBlock
                && !blocked
                && let Ok(before) = u32::try_from(before)
                && let Some(rest) = item.delay_ms.checked_sub(before)
            {
                item.start = AnimationStart::WithPrevious;
                item.delay_ms = rest;
            }
            clock.place(&item, self.animation_units(&item)?)?;
            kept.push(item);
        }
        Ok(kept)
    }

    fn store_animations(&mut self, slide: SlideId, items: Vec<SlideAnimation>) {
        if items.is_empty() {
            self.deck.animations.remove(&slide);
        } else {
            self.deck.animations.insert(slide, items.into());
        }
    }

    /// `SlideMedia::start` sums up the calls, so every change of the list passes through here.
    pub(super) fn follow_calls(&mut self, slide: SlideId, before: &[SlideAnimation]) -> Result<()> {
        let after = self.slide_animations(slide)?;
        let targets: BTreeSet<_> = before
            .iter()
            .chain(after)
            .filter(|item| item.effect.calls_media())
            .map(|item| item.target)
            .collect();
        for id in targets {
            self.sum_up_calls(slide, id)?;
        }
        Ok(())
    }

    pub(in crate::slide) fn sum_up_calls(&mut self, slide: SlideId, id: ObjectId) -> Result<()> {
        let start = summary(self.slide_animations(slide)?, id);
        if let Some(media) = self
            .objects
            .get_mut(&id)
            .and_then(|entry| entry.slide_media.as_mut())
            .filter(|media| media.start != start)
        {
            Arc::make_mut(media).start = start;
        }
        Ok(())
    }

    /// Records a clip that a file starts without any call. A call already in the list wins.
    pub fn record_media_start(&mut self, id: ObjectId, start: MediaStart) -> Result<()> {
        let media = self
            .objects
            .get_mut(&id)
            .and_then(|entry| entry.slide_media.as_mut());
        if let Some(media) = media.filter(|media| media.start == MediaStart::OnClick) {
            Arc::make_mut(media).start = start;
            self.place_media_call(id)?;
        }
        Ok(())
    }

    /// Gives media the call that its `start` stands for.
    pub(crate) fn place_media_call(&mut self, id: ObjectId) -> Result<()> {
        let (Some(slide), Some(media)) = (self.slide_of(id)?, self.slide_media(id)?) else {
            return Ok(());
        };
        let effect = AnimationEffect::Media(MediaCall::PlayFrom(0));
        let (start, length) = (media.start, media.call_ms(&effect));
        if summary(self.slide_animations(slide)?, id) == start {
            return Ok(());
        }
        let old: Vec<_> = places(self.slide_animations(slide)?)
            .map(|(place, item)| place != MediaStart::OnClick && starts(item, id))
            .collect();
        let mut items = self.animations_without(slide, |index, _| old[index])?;
        if start != MediaStart::OnClick {
            let mut call = SlideAnimation::new(id, effect);
            call.duration_ms = length;
            insert(&mut items, call, start);
        }
        super::branch::settle(&mut items);
        self.store_animations(slide, items);
        Ok(())
    }

    /// Keeps the wait behind a play call as long as the clip when its trimming changes.
    pub(in crate::slide) fn resize_media_calls(
        &mut self,
        id: ObjectId,
        before: &SlideMedia,
    ) -> Result<()> {
        let (Some(slide), Some(media)) = (self.slide_of(id)?, self.slide_media(id)?) else {
            return Ok(());
        };
        let resized = |item: &SlideAnimation| {
            let ours = item.target == id && item.effect.plays_media();
            let fitted = ours && item.duration_ms == before.call_ms(&item.effect);
            let length = media.call_ms(&item.effect);
            (fitted && length != item.duration_ms).then_some(length)
        };
        if !self
            .slide_animations(slide)?
            .iter()
            .any(|item| resized(item).is_some())
        {
            return Ok(());
        }
        let mut items = self.slide_animations(slide)?.to_vec();
        for item in &mut items {
            if let Some(length) = resized(item) {
                item.duration_ms = length;
            }
        }
        self.store_animations(slide, items);
        Ok(())
    }

    /// An object that is gone, or no longer media, takes its calls with it.
    pub(crate) fn drop_media_calls(&mut self, slide: SlideId, id: ObjectId) -> Result<()> {
        let called = |item: &SlideAnimation| item.target == id && item.effect.calls_media();
        if !self.deck.animations.contains_key(&slide)
            || !self.slide_animations(slide)?.iter().any(called)
        {
            return Ok(());
        }
        let mut items = self.animations_without(slide, |_, item| called(item))?;
        super::branch::settle(&mut items);
        self.store_animations(slide, items);
        Ok(())
    }
}
