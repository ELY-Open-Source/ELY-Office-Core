use std::sync::{Arc, LazyLock};

use super::{AnimationDirection, RevealPattern, SlideId};
use crate::{Model, ModelError, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MorphMode {
    Object,
    Word,
    Character,
}

/// How a page takes the place of the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageMove {
    /// Both pages move.
    Push,
    /// The new page moves over the old one.
    Cover,
    /// The old page moves away from the new one.
    Uncover,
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
    /// A move for which there is no preset above. Pages are only pushed along one side.
    Move(PageMove, AnimationDirection),
    /// Shows the new page in a shape for which there is no preset above.
    Reveal(RevealPattern),
    CutThroughBlack,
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

    /// The preset for a move or a shape, if there is one. The model holds no other form of it.
    pub fn preset(self) -> Self {
        use AnimationDirection::{Left, Up};
        match self {
            Self::Move(PageMove::Push, Left) => Self::PushLeft,
            Self::Move(PageMove::Push, Up) => Self::PushUp,
            Self::Move(PageMove::Cover, Left) => Self::CoverLeft,
            Self::Move(PageMove::Uncover, Left) => Self::UncoverLeft,
            Self::Reveal(RevealPattern::Wipe(Left)) => Self::WipeRight,
            Self::Reveal(RevealPattern::Barn {
                vertical: true,
                out: true,
            }) => Self::SplitVerticalOut,
            Self::Reveal(RevealPattern::Dissolve) => Self::Dissolve,
            other => other,
        }
    }

    /// The opposite of `preset`, which spares a painter the special cases.
    pub fn parts(self) -> Self {
        use AnimationDirection::{Left, Up};
        match self {
            Self::PushLeft => Self::Move(PageMove::Push, Left),
            Self::PushUp => Self::Move(PageMove::Push, Up),
            Self::CoverLeft => Self::Move(PageMove::Cover, Left),
            Self::UncoverLeft => Self::Move(PageMove::Uncover, Left),
            Self::WipeRight => Self::Reveal(RevealPattern::Wipe(Left)),
            Self::SplitVerticalOut => Self::Reveal(RevealPattern::Barn {
                vertical: true,
                out: true,
            }),
            Self::Dissolve => Self::Reveal(RevealPattern::Dissolve),
            other => other,
        }
    }

    /// PowerPoint turns blinds and checkerboards in space, which is no reveal.
    fn valid(self) -> bool {
        use AnimationDirection::{Down, Left, Right, Up};
        match self {
            Self::Move(PageMove::Push, way) => matches!(way, Left | Right | Up | Down),
            Self::Reveal(RevealPattern::Blinds { .. } | RevealPattern::Checkerboard { .. }) => {
                false
            }
            Self::Reveal(pattern) => pattern.valid(),
            _ => true,
        }
    }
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
            // PowerPoint 16.0.20625.20254 plays every preset at these speeds.
            _ => Some(self.duration_ms.unwrap_or(match self.speed {
                Some(TransitionSpeed::Slow) => 1000,
                Some(TransitionSpeed::Medium) => 750,
                Some(TransitionSpeed::Fast) | None => 500,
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
        next.effect
            .valid()
            .then_some(())
            .ok_or(ModelError::InvalidTransition)
    }

    fn preset(self) -> Self {
        Self {
            effect: self.effect.preset(),
            ..self
        }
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
        let value = value.preset();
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
        if *self.0.slide_transition(id)? != value {
            self.0.admits(crate::NewContent::Transition(&value))?;
        }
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
        self.0.admits(crate::NewContent::Transition(&value))?;
        let value = value.preset();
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
