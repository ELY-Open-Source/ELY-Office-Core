use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use perennial::{OrdMap, OrdSet, Vector};

mod animation;
mod arrange;
mod design;
mod form;
mod media;
mod pages;
mod paper;
mod resize;
mod show;
mod structured;
mod transfer;
mod transition;
mod visit;
pub use animation::*;
pub use arrange::*;
pub use design::*;
pub use form::*;
pub use media::*;
pub use pages::*;
pub use paper::*;
pub use resize::*;
pub use show::*;
pub use transfer::*;
pub use transition::*;

use crate::{ChangeSet, Model, ModelError, NEXT_ID, ObjectId, allocate};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SlideId(u64);

crate::numbered!(SlideId);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scoreboard {
    pub path: Option<String>,
    pub name: String,
    pub sheet: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerSpot {
    Top,
    Center,
    Bottom,
    Corner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerEnding {
    None,
    Flash,
    Confetti,
    Balloons,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimerSound {
    None,
    Bell,
    Alarm,
    Fanfare,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Countdown {
    pub id: u64,
    pub seconds: u64,
    pub spot: TimerSpot,
    pub at: Option<[f32; 2]>,
    pub ahead: bool,
    pub ending: TimerEnding,
    pub sound: TimerSound,
}

impl Countdown {
    pub fn validate(&self) -> Result<(), ModelError> {
        if !(1..u64::MAX).contains(&self.id) || !(1..=86_400).contains(&self.seconds) {
            return Err(ModelError::InvalidTimer);
        }
        if self
            .at
            .is_some_and(|point| point.iter().any(|v| !(0.0..=1.0).contains(v)))
        {
            return Err(ModelError::InvalidLocation);
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SlideSettings {
    pub score: Option<Scoreboard>,
    pub timer: Option<Countdown>,
}

impl SlideId {
    pub(super) fn fresh() -> Result<Self, ModelError> {
        allocate(&NEXT_ID).map(Self)
    }
}

#[derive(Clone, Default)]
pub(super) struct Deck {
    origin: Option<SlideId>,
    order: Vector<SlideId>,
    cache: Arc<OnceLock<Box<[SlideId]>>>,
    settings: OrdMap<SlideId, SlideSettings>,
    transitions: OrdMap<SlideId, Arc<SlideTransition>>,
    sounds: OrdMap<SlideId, Arc<TransitionSound>>,
    notes: OrdMap<SlideId, Arc<str>>,
    animations: OrdMap<SlideId, Arc<[SlideAnimation]>>,
    timers: OrdMap<u64, SlideId>,
    guides: OrdMap<SlideId, Arc<[SlideGuide]>>,
    design: Arc<SlideDesign>,
    page_designs: OrdMap<SlideId, Arc<PageDesign>>,
    hidden: OrdSet<SlideId>,
    size: Option<SlideSize>,
    setup: SlideSetup,
    notes_master: Arc<SlidePaper>,
    handout_master: Arc<SlidePaper>,
    notes_layouts: OrdMap<SlideId, Arc<SlidePaper>>,
    sections: Arc<[SlideSection]>,
    shows: Arc<[CustomShow]>,
    show: Arc<ShowSetup>,
    sources: OrdMap<SlideId, SlideId>,
}

impl Deck {
    pub(super) fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub(super) fn last(&self) -> Option<SlideId> {
        self.order.last().copied()
    }

    pub(super) fn same_content(&self, other: &Self) -> bool {
        self.notes == other.notes && self.same_structure(other)
    }

    pub(super) fn same_structure(&self, other: &Self) -> bool {
        (self.order.ptr_eq(&other.order) || self.order == other.order)
            && self.settings == other.settings
            && self.transitions == other.transitions
            && self.sounds == other.sounds
            && self.animations == other.animations
            && self.guides == other.guides
            && self.design == other.design
            && self.page_designs == other.page_designs
            && self.hidden == other.hidden
            && self.size == other.size
            && self.setup == other.setup
            && self.notes_master == other.notes_master
            && self.handout_master == other.handout_master
            && self.notes_layouts == other.notes_layouts
            && self.sections == other.sections
            && self.shows == other.shows
            && self.show == other.show
            && self.sources == other.sources
    }

    fn edit_order(&mut self) -> &mut Vector<SlideId> {
        if let Some(cache) = Arc::get_mut(&mut self.cache) {
            cache.take();
        } else {
            self.cache = Arc::default();
        }
        &mut self.order
    }

    fn position(&self, id: SlideId) -> Result<usize, ModelError> {
        self.order.index_of(&id).ok_or(ModelError::MissingSlide(id))
    }

    pub(super) fn append(&mut self, chunk: &Self) -> Result<(), ModelError> {
        for id in chunk.order.iter() {
            if self.settings.contains_key(id) {
                return Err(ModelError::WrongDocument);
            }
        }
        for id in chunk.timers.keys() {
            if self.timers.contains_key(id) {
                return Err(ModelError::DuplicateTimer(*id));
            }
        }
        self.append_properties(chunk)?;
        self.origin = self.origin.or(chunk.origin);
        self.settings = self.settings.clone().union(chunk.settings.clone());
        self.timers = self.timers.clone().union(chunk.timers.clone());
        self.edit_order().append(chunk.order.clone());
        Ok(())
    }
}

impl Model {
    pub fn begin_slide(&mut self) -> Result<SlideId, ModelError> {
        if self.deck.is_empty() && !self.objects.is_empty() {
            return Err(ModelError::WrongDocument);
        }
        self.check_document_input()?;
        let id = SlideId::fresh()?;
        self.deck.origin.get_or_insert(id);
        self.deck.edit_order().push_back(id);
        self.deck.settings.insert(id, SlideSettings::default());
        Ok(id)
    }

    pub fn same_presentation(&self, other: &Self) -> bool {
        self.deck.origin.is_some() && self.deck.origin == other.deck.origin
    }

    pub fn slides(&self) -> &[SlideId] {
        self.deck
            .cache
            .get_or_init(|| self.deck.order.iter().copied().collect())
    }

    pub fn slide_notes(&self, id: SlideId) -> Result<&str, ModelError> {
        self.slide_settings(id)?;
        Ok(self.deck.notes.get(&id).map_or("", Arc::as_ref))
    }

    pub fn set_slide_notes(&mut self, id: SlideId, text: String) -> Result<(), ModelError> {
        let previous = self.slide_notes(id)?;
        self.check_slide_review_input()?;
        if !crate::comments::xml_text(&text) {
            return Err(ModelError::InvalidSlideNotes);
        }
        if previous != text {
            if text.is_empty() {
                self.deck.notes.remove(&id);
            } else {
                self.deck.notes.insert(id, text.into());
            }
        }
        Ok(())
    }

    pub fn slide_settings(&self, id: SlideId) -> Result<&SlideSettings, ModelError> {
        self.deck
            .settings
            .get(&id)
            .ok_or(ModelError::MissingSlide(id))
    }

    pub fn slide_of(&self, id: ObjectId) -> Result<Option<SlideId>, ModelError> {
        Ok(self.entry(id)?.slide)
    }

    pub fn page_objects(&self) -> Result<BTreeMap<SlideId, Vec<ObjectId>>, ModelError> {
        let mut pages = BTreeMap::new();
        let mut order = self.order.iter().copied().peekable();
        for &slide in self.slides() {
            let mut members = Vec::new();
            while let Some(&id) = order.peek() {
                if self.slide_of(id)?.ok_or(ModelError::WrongDocument)? != slide {
                    break;
                }
                members.push(id);
                order.next();
            }
            pages.insert(slide, members);
        }
        if order.next().is_some() {
            return Err(ModelError::InvalidLocation);
        }
        Ok(pages)
    }

    pub(super) fn intact_slide_objects(&self, other: &Self) -> bool {
        if self.order.ptr_eq(&other.order) {
            return true;
        }
        let (Ok(mut before), Ok(mut after)) = (self.page_objects(), other.page_objects()) else {
            return false;
        };
        before.retain(|id, _| other.deck.settings.contains_key(id));
        after.retain(|id, _| self.deck.settings.contains_key(id));
        before == after
    }

    pub fn set_slide_settings(
        &mut self,
        id: SlideId,
        settings: SlideSettings,
    ) -> Result<(), ModelError> {
        let previous = self.slide_settings(id)?.timer;
        self.check_document_input()?;
        if let Some(timer) = settings.timer {
            timer.validate()?;
            if self
                .deck
                .timers
                .get(&timer.id)
                .is_some_and(|owner| *owner != id)
            {
                return Err(ModelError::DuplicateTimer(timer.id));
            }
        }
        if let Some(timer) = previous {
            self.deck.timers.remove(&timer.id);
        }
        if let Some(timer) = settings.timer {
            self.deck.timers.insert(timer.id, id);
        }
        self.deck.settings.insert(id, settings);
        Ok(())
    }

    fn publish_deck(&mut self, next: Self) -> Result<(), ModelError> {
        self.check_changes(&next, &ChangeSet::between(self, &next))?;
        *self = next;
        Ok(())
    }

    pub fn move_slide(&mut self, id: SlideId, index: usize) -> Result<(), ModelError> {
        let old = self.deck.position(id)?;
        let len = self.deck.order.len();
        if index >= len {
            return Err(ModelError::InvalidPosition { index, len });
        }
        self.check_document_input()?;
        if old == index {
            return Ok(());
        }
        let mut next = self.fork();
        let pages = next.deck.edit_order();
        pages.remove(old);
        pages.insert(index, id);
        self.publish_reordered(next)
    }

    fn publish_reordered(&mut self, mut next: Self) -> Result<(), ModelError> {
        let mut groups = self.page_objects()?;
        let mut order = Vector::new();
        for &slide in next.deck.order.iter() {
            let members = groups
                .remove(&slide)
                .ok_or(ModelError::MissingSlide(slide))?;
            order.extend(members);
        }
        *next.edit_order() = order;
        next.deck.sort_sections();
        self.publish_deck(next)
    }

    pub fn remove_slide(&mut self, id: SlideId) -> Result<(), ModelError> {
        let position = self.deck.position(id)?;
        self.check_document_input()?;
        if self.deck.order.len() == 1 {
            return Err(ModelError::LastSlide);
        }
        let mut next = self.without_slides(&BTreeSet::from([id]))?;
        next.deck.edit_order().remove(position);
        next.deck.trim_show();
        if self.objects.len() != next.objects.len() {
            *next.edit_order() = self
                .order
                .iter()
                .copied()
                .filter(|key| next.objects.contains_key(key))
                .collect();
        }
        self.publish_deck(next)
    }

    fn without_slides(&self, deleted: &BTreeSet<SlideId>) -> Result<Self, ModelError> {
        if deleted.is_empty() {
            return Ok(self.fork());
        }
        self.comments
            .check_slide_removal(|id| deleted.contains(&id))?;
        let mut removed = BTreeSet::new();
        for (&id, item) in self.objects.iter() {
            if item.slide.is_some_and(|slide| deleted.contains(&slide)) {
                removed.insert(id);
            } else if let Some(target) = item.slide_link
                && deleted.contains(&target)
            {
                return Err(ModelError::SlideInUse { target, source: id });
            }
        }
        for &target in &removed {
            if let Some(source) = self.dependents(target)?.find(|key| !removed.contains(key)) {
                return Err(ModelError::ObjectInUse { target, source });
            }
        }
        let mut next = self.fork();
        next.deck.remove_properties(deleted)?;
        self.check_shows_used(next.custom_shows(), deleted)?;
        if let Some(issues) = next.issues.get_mut(&None) {
            issues.retain(|issue| issue.source_slide.is_none_or(|id| !deleted.contains(&id)));
            if issues.is_empty() {
                next.issues.remove(&None);
            }
        }
        for object in removed {
            next.detach(object)?;
        }
        Ok(next)
    }
}

impl crate::Transaction<'_> {
    /// Keeps a nonempty selection in the given order, preserving slide and object identities.
    pub fn retain_slides(&mut self, ids: &[SlideId]) -> Result<(), ModelError> {
        if ids.is_empty() {
            return Err(ModelError::LastSlide);
        }
        let model: &mut Model = self.0;
        let mut kept = BTreeSet::new();
        for &id in ids {
            model.slide_settings(id)?;
            if !kept.insert(id) {
                return Err(ModelError::InvalidLocation);
            }
        }
        model.check_document_input()?;
        if model.slides() == ids {
            return Ok(());
        }
        let deleted = model
            .slides()
            .iter()
            .copied()
            .filter(|id| !kept.contains(id))
            .collect();
        let mut next = model.without_slides(&deleted)?;
        *next.deck.edit_order() = ids.iter().copied().collect();
        next.deck.trim_show();
        model.publish_reordered(next)
    }
}

impl ChangeSet {
    pub(super) fn slide_changes(&mut self, before: &Model, after: &Model) {
        let old = &before.deck;
        let new = &after.deck;
        self.slides.extend(
            old.settings
                .diff(&new.settings)
                .map(super::changes::changed_key),
        );
        self.slide_property_changes(before, after);
        if old.order.ptr_eq(&new.order) {
            return;
        }
        let kept = old.order.iter().filter(|id| new.settings.contains_key(*id));
        let current = new.order.iter().filter(|id| old.settings.contains_key(*id));
        let moved: BTreeSet<_> = kept
            .zip(current)
            .filter_map(|(a, b)| (a != b).then_some(*b))
            .collect();
        if !moved.is_empty() {
            self.invalidated
                .extend(after.objects.iter().filter_map(|(&id, entry)| {
                    entry
                        .slide
                        .filter(|slide| moved.contains(slide))
                        .map(|_| id)
                }));
            self.slides.extend(moved);
        }
    }
}
