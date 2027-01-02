use std::collections::BTreeSet;

use super::{CustomShow, Deck, SlideId};
use crate::{EditTarget, Model, ModelError, ObjectId, Transaction};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShowKind {
    #[default]
    Presenter,
    Window {
        scrollbar: bool,
    },
    Kiosk {
        restart_ms: u32,
    },
}

/// Range positions are one-based. An open end follows the last page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ShowPages {
    #[default]
    All,
    Range {
        first: u32,
        last: Option<u32>,
    },
    Custom(String),
}

impl ShowPages {
    /// Inclusive one-based page numbers, or none for a custom show.
    pub fn bounds(&self, count: u32) -> Option<(u32, u32)> {
        match self {
            Self::All => Some((1, count)),
            Self::Range { first, last } => Some((*first, last.unwrap_or(count))),
            Self::Custom(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowSetup {
    pub kind: ShowKind,
    pub pages: ShowPages,
    pub repeat: bool,
    pub pause_ms: u32,
    pub timings: bool,
    pub animations: bool,
    pub narration: bool,
}

impl Default for ShowSetup {
    fn default() -> Self {
        Self {
            kind: ShowKind::Presenter,
            pages: ShowPages::All,
            repeat: false,
            pause_ms: 0,
            timings: true,
            animations: true,
            narration: true,
        }
    }
}

impl ShowSetup {
    /// Kiosk shows always restart after their last page.
    pub fn repeats(&self) -> bool {
        self.repeat || matches!(self.kind, ShowKind::Kiosk { .. })
    }

    /// Compares playback, treating an explicit last page and an open end alike.
    pub fn equivalent(&self, other: &Self, count: u32) -> bool {
        let same_pages = match (&self.pages, &other.pages) {
            (ShowPages::Custom(a), ShowPages::Custom(b)) => a == b,
            (a, b) => a.bounds(count).is_some() && a.bounds(count) == b.bounds(count),
        };
        same_pages
            && Self {
                pages: ShowPages::All,
                ..self.clone()
            } == Self {
                pages: ShowPages::All,
                ..other.clone()
            }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShowAction {
    Next,
    Previous,
    First,
    Last,
    LastViewed,
    End,
    Custom { name: String, returns: bool },
}

impl Deck {
    pub(super) fn trim_show(&mut self) {
        let count = self.order.len() as u32;
        let setup = match &self.show.pages {
            ShowPages::Range { first, last } => {
                let last = last.map(|n| n.min(count));
                let first = (*first).min(last.unwrap_or(count));
                ShowPages::Range { first, last }
            }
            ShowPages::Custom(name) if !self.shows.iter().any(|show| show.name == *name) => {
                ShowPages::All
            }
            _ => return,
        };
        if setup != self.show.pages {
            std::sync::Arc::make_mut(&mut self.show).pages = setup;
        }
    }
}

impl Model {
    pub fn show_setup(&self) -> &ShowSetup {
        &self.deck.show
    }

    pub fn set_show_setup(&mut self, setup: ShowSetup) -> Result<(), ModelError> {
        self.check_document_input()?;
        let count = self.slides().len() as u32;
        let valid = match &setup.pages {
            ShowPages::All => true,
            ShowPages::Range { first, last } => {
                *first > 0 && *first <= last.unwrap_or(count) && last.unwrap_or(count) <= count
            }
            ShowPages::Custom(name) => self.custom_shows().iter().any(|show| show.name == *name),
        };
        if !valid || count == 0 || setup.pause_ms > 0 && !setup.repeats() {
            return Err(ModelError::InvalidShow);
        }
        self.deck.show = setup.into();
        Ok(())
    }

    pub fn show_action(&self, object: ObjectId) -> Result<Option<&ShowAction>, ModelError> {
        Ok(self.entry(object)?.show_action.as_deref())
    }

    /// An object carries either a page link or a show action.
    pub fn set_show_action(
        &mut self,
        object: ObjectId,
        action: Option<ShowAction>,
    ) -> Result<(), ModelError> {
        if self.slide_of(object)?.is_none() {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(ShowAction::Custom { name, .. }) = &action
            && !self.custom_shows().iter().any(|show| show.name == *name)
        {
            return Err(ModelError::InvalidShow);
        }
        self.check_edit_target(EditTarget::Object(object))?;
        let entry = self
            .objects
            .get_mut(&object)
            .ok_or(ModelError::MissingObject(object))?;
        if action.is_some() {
            entry.slide_link = None;
        }
        entry.show_action = action.map(Into::into);
        Ok(())
    }

    pub(super) fn check_shows_used(
        &self,
        shows: &[CustomShow],
        removed: &BTreeSet<SlideId>,
    ) -> Result<(), ModelError> {
        for (&id, entry) in self.objects.iter() {
            if let Some(ShowAction::Custom { name, .. }) = entry.show_action.as_deref()
                && entry.slide.is_none_or(|slide| !removed.contains(&slide))
                && !shows.iter().any(|show| show.name == *name)
            {
                return Err(ModelError::CustomShowInUse(id));
            }
        }
        Ok(())
    }
}

impl Transaction<'_> {
    pub fn set_show_setup(&mut self, setup: ShowSetup) -> Result<(), ModelError> {
        if setup != *self.0.show_setup() {
            self.0.admits(crate::NewContent::Show(&setup))?;
        }
        self.0.set_show_setup(setup)
    }

    pub fn set_show_action(
        &mut self,
        object: ObjectId,
        action: Option<ShowAction>,
    ) -> Result<(), ModelError> {
        self.0.set_show_action(object, action)
    }
}
