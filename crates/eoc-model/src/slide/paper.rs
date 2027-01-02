use std::{collections::BTreeMap, sync::Arc};

use super::{PlaceholderKind, SlideId, SlideRect, SlideSize};
use crate::{Format, Model, ModelError, Transaction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideSetup {
    pub first_number: i32,
    pub notes_size: Option<SlideSize>,
}

impl Default for SlideSetup {
    fn default() -> Self {
        Self {
            first_number: 1,
            notes_size: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaperPlaceholder {
    pub frame: Option<SlideRect>,
    pub text: Option<String>,
    pub format: Format,
    pub visibility: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlidePaper {
    pub size: Option<SlideSize>,
    pub background: Option<[u8; 3]>,
    pub fields: BTreeMap<PlaceholderKind, PaperPlaceholder>,
    pub thumbnails: Vec<SlideRect>,
}

impl SlidePaper {
    pub fn field(&self, kind: PlaceholderKind) -> Option<&PaperPlaceholder> {
        self.fields
            .get(&kind)
            .filter(|field| field.visibility != Some(false))
    }

    fn validate(&self) -> Result<(), ModelError> {
        if let Some(size) = self.size {
            size.validate_paper()?;
        }
        for frame in self
            .thumbnails
            .iter()
            .copied()
            .chain(self.fields.values().filter_map(|f| f.frame))
        {
            frame.validate()?;
        }
        Ok(())
    }
}

impl SlideSize {
    pub(super) fn validate_paper(self) -> Result<(), ModelError> {
        if self.width_emu == 0
            || self.height_emu == 0
            || self.width_emu.max(self.height_emu) > i64::MAX as u64
        {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }

    pub fn aspect_ratio(self) -> Result<(u64, u64), ModelError> {
        self.validate_paper()?;
        let (mut a, mut b) = (self.width_emu, self.height_emu);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Ok((self.width_emu / a, self.height_emu / a))
    }
}

impl Model {
    pub fn slide_setup(&self) -> SlideSetup {
        self.deck.setup
    }

    pub fn slide_number(&self, slide: SlideId) -> Result<i64, ModelError> {
        let position =
            i64::try_from(self.deck.position(slide)?).map_err(|_| ModelError::ResourceLimit)?;
        i64::from(self.deck.setup.first_number)
            .checked_add(position)
            .ok_or(ModelError::ResourceLimit)
    }

    pub fn set_slide_setup(&mut self, setup: SlideSetup) -> Result<(), ModelError> {
        if self.deck.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(size) = setup.notes_size {
            size.validate_paper()?;
        }
        self.check_document_input()?;
        if self.deck.setup.notes_size != setup.notes_size {
            if self.deck.notes_master.size.is_some() {
                Arc::make_mut(&mut self.deck.notes_master).size = setup.notes_size;
            }
            for (page, original) in self.deck.notes_layouts.clone().iter() {
                if original.size.is_some() {
                    let mut item = original.as_ref().clone();
                    item.size = setup.notes_size;
                    self.record_notes_layout(*page, Arc::new(item))?;
                }
            }
        }
        self.deck.setup = setup;
        Ok(())
    }

    pub fn notes_master(&self) -> &SlidePaper {
        &self.deck.notes_master
    }
    pub fn handout_master(&self) -> &SlidePaper {
        &self.deck.handout_master
    }
    pub fn notes_layout(&self, slide: SlideId) -> Result<&SlidePaper, ModelError> {
        self.slide_settings(slide)?;
        Ok(self
            .deck
            .notes_layouts
            .get(&slide)
            .map_or(self.notes_master(), Arc::as_ref))
    }

    pub fn record_paper_masters(
        &mut self,
        notes: SlidePaper,
        handout: SlidePaper,
    ) -> Result<(), ModelError> {
        notes.validate()?;
        handout.validate()?;
        self.deck.notes_master = Arc::new(notes);
        self.deck.handout_master = Arc::new(handout);
        Ok(())
    }

    pub fn record_notes_layout(
        &mut self,
        slide: SlideId,
        layout: Arc<SlidePaper>,
    ) -> Result<(), ModelError> {
        self.slide_settings(slide)?;
        layout.validate()?;
        if layout == self.deck.notes_master {
            self.deck.notes_layouts.remove(&slide);
        } else {
            self.deck.notes_layouts.insert(slide, layout);
        }
        Ok(())
    }
}

impl Transaction<'_> {
    /// Changes the notes page of the master and of every slide, and then the page for handouts.
    pub fn change_papers(
        &mut self,
        notes: impl Fn(&mut SlidePaper),
        handout: impl Fn(&mut SlidePaper),
    ) -> Result<(), ModelError> {
        let deck = &self.0.deck;
        let (mut master, mut given) = (
            deck.notes_master.as_ref().clone(),
            deck.handout_master.as_ref().clone(),
        );
        let layouts = deck.notes_layouts.clone();
        notes(&mut master);
        handout(&mut given);
        self.0.record_paper_masters(master, given)?;
        for (&page, layout) in layouts.iter() {
            let mut layout = layout.as_ref().clone();
            notes(&mut layout);
            self.0.record_notes_layout(page, Arc::new(layout))?;
        }
        Ok(())
    }

    pub fn set_slide_setup(&mut self, setup: SlideSetup) -> Result<(), ModelError> {
        self.0.set_slide_setup(setup)
    }
}
