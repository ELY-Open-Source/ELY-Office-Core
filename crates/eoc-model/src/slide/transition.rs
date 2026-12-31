use std::sync::{Arc, LazyLock};

use super::SlideId;
use crate::{Model, ModelError, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphMode {
    Object,
    Word,
    Character,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TransitionEffect {
    #[default]
    None,
    FadeSmoothly,
    FadeThroughBlack,
    PushLeft,
    PushUp,
    CoverLeft,
    UncoverLeft,
    WipeRight,
    SplitVerticalOut,
    Dissolve,
    Morph(MorphMode),
    Unknown,
}

impl TransitionEffect {
    pub const PRESETS: [Self; 10] = [
        Self::None,
        Self::FadeSmoothly,
        Self::FadeThroughBlack,
        Self::PushLeft,
        Self::PushUp,
        Self::CoverLeft,
        Self::UncoverLeft,
        Self::WipeRight,
        Self::SplitVerticalOut,
        Self::Dissolve,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionSpeed {
    Slow,
    Medium,
    Fast,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlideTransition {
    pub effect: TransitionEffect,
    pub duration_ms: Option<u32>,
    pub speed: Option<TransitionSpeed>,
    pub advance_click: Option<bool>,
    pub advance_after_ms: Option<u32>,
}

impl SlideTransition {
    pub fn on_click(self) -> bool {
        self.advance_click.unwrap_or(true)
    }

    pub fn effective_duration_ms(self) -> Option<u32> {
        match self.effect {
            TransitionEffect::None => Some(0),
            TransitionEffect::Unknown => None,
            // Speed names are relative. Keep these preview defaults out of the source data.
            _ => Some(self.duration_ms.unwrap_or(match self.speed {
                Some(TransitionSpeed::Slow) => 1500,
                Some(TransitionSpeed::Fast) => 500,
                Some(TransitionSpeed::Medium) | None => 1000,
            })),
        }
    }

    fn editing(self, next: Self) -> Result<(), ModelError> {
        if (self.effect == TransitionEffect::Unknown || next.effect == TransitionEffect::Unknown)
            && (self.effect, self.speed, self.duration_ms)
                != (next.effect, next.speed, next.duration_ms)
        {
            return Err(ModelError::InvalidTransition);
        }
        Ok(())
    }
}

impl Model {
    pub fn slide_transition(&self, id: SlideId) -> Result<&SlideTransition, ModelError> {
        static DEFAULT: LazyLock<SlideTransition> = LazyLock::new(SlideTransition::default);
        self.slide_settings(id)?;
        Ok(self
            .deck
            .transitions
            .get(&id)
            .map(Arc::as_ref)
            .unwrap_or(&DEFAULT))
    }

    fn save_transition(&mut self, id: SlideId, value: Option<Arc<SlideTransition>>) {
        if let Some(value) = value {
            self.deck.transitions.insert(id, value);
        } else {
            self.deck.transitions.remove(&id);
        }
    }

    pub fn record_slide_transition(
        &mut self,
        id: SlideId,
        value: SlideTransition,
    ) -> Result<(), ModelError> {
        let current = self.slide_transition(id)?;
        if current != &value {
            self.check_document_input()?;
            self.save_transition(
                id,
                (value != SlideTransition::default()).then(|| Arc::new(value)),
            );
        }
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_slide_transition(
        &mut self,
        id: SlideId,
        value: SlideTransition,
    ) -> Result<(), ModelError> {
        self.0.slide_transition(id)?.editing(value)?;
        self.0.record_slide_transition(id, value)
    }

    /// Replaces an unknown effect with none and keeps the page's advance rules.
    pub fn discard_unknown_transition(&mut self, id: SlideId) -> Result<(), ModelError> {
        let current = *self.0.slide_transition(id)?;
        if current.effect != TransitionEffect::Unknown {
            return Ok(());
        }
        self.0.record_slide_transition(
            id,
            SlideTransition {
                effect: TransitionEffect::None,
                duration_ms: None,
                speed: None,
                ..current
            },
        )
    }

    pub fn set_all_slide_transitions(&mut self, value: SlideTransition) -> Result<(), ModelError> {
        self.0.check_document_input()?;
        self.0.check_complete()?;
        if value.effect == TransitionEffect::Unknown || self.0.slides().is_empty() {
            return Err(ModelError::InvalidTransition);
        }
        for &id in self.0.slides() {
            self.0.slide_transition(id)?.editing(value)?;
        }
        let shared = (value != SlideTransition::default()).then(|| Arc::new(value));
        for i in 0..self.0.slides().len() {
            let id = self.0.slides()[i];
            if self.0.deck.transitions.get(&id) != shared.as_ref() {
                self.0.save_transition(id, shared.clone());
            }
        }
        Ok(())
    }
}
