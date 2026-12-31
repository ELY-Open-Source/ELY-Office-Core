use std::sync::Arc;

use super::{MediaKind, MediaSource};
use crate::{Model, ModelError, SlideId, Transaction, comments::valid_text};

/// The sound event of a slide transition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionSound {
    /// Ends every sound that started earlier.
    Stop,
    Play {
        name: String,
        source: MediaSource,
        /// Repeats until the next sound event.
        looped: bool,
    },
}

impl TransitionSound {
    pub fn validate(&self) -> Result<(), ModelError> {
        let Self::Play { name, source, .. } = self else {
            return Ok(());
        };
        if !name.is_empty() && !valid_text(name) {
            return Err(ModelError::InvalidMedia);
        }
        source.validate(MediaKind::Audio)
    }
}

impl Model {
    pub fn slide_sound(&self, id: SlideId) -> Result<Option<&TransitionSound>, ModelError> {
        self.slide_settings(id)?;
        Ok(self.deck.sounds.get(&id).map(Arc::as_ref))
    }

    pub fn record_slide_sound(
        &mut self,
        id: SlideId,
        sound: Option<TransitionSound>,
    ) -> Result<(), ModelError> {
        if self.slide_sound(id)? == sound.as_ref() {
            return Ok(());
        }
        self.check_document_input()?;
        if let Some(sound) = sound {
            sound.validate()?;
            self.deck.sounds.insert(id, Arc::new(sound));
        } else {
            self.deck.sounds.remove(&id);
        }
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_slide_sound(
        &mut self,
        id: SlideId,
        sound: Option<TransitionSound>,
    ) -> Result<(), ModelError> {
        if self.0.slide_sound(id)? != sound.as_ref()
            && let Some(TransitionSound::Play { source, .. }) = &sound
        {
            source.editable()?;
        }
        self.0.record_slide_sound(id, sound)
    }
}
