use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{Deck, SlideId, arrange};
use crate::{
    ChangeSet, CommentTarget, EditTarget, Model, ModelError, NEXT_ID, Object, ObjectId,
    Transaction, allocate, changes::changed_key,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideSize {
    pub width_emu: u64,
    pub height_emu: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlideSection {
    pub name: String,
    pub first: SlideId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomShow {
    pub name: String,
    pub slides: Vec<SlideId>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlideNavigation {
    pub sections: Vec<SlideSection>,
    pub shows: Vec<CustomShow>,
    pub links: BTreeMap<ObjectId, SlideId>,
}

impl Deck {
    pub(super) fn append_properties(&mut self, chunk: &Self) -> Result<(), ModelError> {
        if self.size.is_some() && chunk.size.is_some() && self.size != chunk.size {
            return Err(ModelError::WrongDocument);
        }
        if !chunk.sections.is_empty() || !chunk.shows.is_empty() {
            return Err(ModelError::WrongDocument);
        }
        if self.design != chunk.design && *chunk.design != Default::default() {
            if *self.design != Default::default() {
                return Err(ModelError::WrongDocument);
            }
            self.design = chunk.design.clone();
        }
        self.size = self.size.or(chunk.size);
        self.hidden = self.hidden.clone().union(chunk.hidden.clone());
        self.page_designs = self.page_designs.clone().union(chunk.page_designs.clone());
        self.guides = self.guides.clone().union(chunk.guides.clone());
        self.transitions = self.transitions.clone().union(chunk.transitions.clone());
        self.animations = self.animations.clone().union(chunk.animations.clone());
        self.sources = self.sources.clone().union(chunk.sources.clone());
        Ok(())
    }

    pub(super) fn sort_sections(&mut self) {
        if self.sections.len() > 1 {
            let order: BTreeMap<_, _> = self.order.iter().copied().zip(0..).collect();
            Arc::make_mut(&mut self.sections).sort_by_key(|section| order[&section.first]);
        }
    }

    pub(super) fn remove_properties(&mut self, id: SlideId, position: usize) {
        self.page_designs.remove(&id);
        self.transitions.remove(&id);
        self.animations.remove(&id);
        self.guides.remove(&id);
        self.hidden.remove(&id);
        self.sources.remove(&id);
        if let Some(index) = self.sections.iter().position(|s| s.first == id) {
            let mut sections = self.sections.to_vec();
            match self.order.get(position) {
                Some(&next) if !sections.iter().any(|s| s.first == next) => {
                    sections[index].first = next;
                }
                _ => {
                    sections.remove(index);
                }
            }
            self.sections = sections.into();
        }
        if self.shows.iter().any(|s| s.slides.contains(&id)) {
            let mut shows = self.shows.to_vec();
            for show in &mut shows {
                show.slides.retain(|&slide| slide != id);
            }
            shows.retain(|s| !s.slides.is_empty());
            self.shows = shows.into();
        }
    }
}

impl ChangeSet {
    pub(super) fn slide_property_changes(&mut self, before: &Model, after: &Model) {
        let a = &before.deck;
        let b = &after.deck;
        if a.is_empty() && b.is_empty() {
            return;
        }
        let all = a.size != b.size || a.design != b.design;
        if all || a.sections != b.sections || a.shows != b.shows {
            self.slides.extend(b.order.iter().copied());
        }
        self.slides
            .extend(a.page_designs.diff(&b.page_designs).map(changed_key));
        self.slides
            .extend(a.guides.diff(&b.guides).map(changed_key));
        self.slides
            .extend(a.transitions.diff(&b.transitions).map(changed_key));
        self.slides
            .extend(a.animations.diff(&b.animations).map(changed_key));
        if a.hidden != b.hidden {
            self.slides.extend(
                b.order
                    .iter()
                    .filter(|&id| a.hidden.contains(id) != b.hidden.contains(id))
                    .copied(),
            );
        }
        if all || a.page_designs != b.page_designs || a.hidden != b.hidden {
            self.invalidated
                .extend(after.objects.iter().filter_map(|(&id, entry)| {
                    let page = entry.slide?;
                    (all || a.page_designs.get(&page) != b.page_designs.get(&page)
                        || a.hidden.contains(&page) != b.hidden.contains(&page))
                    .then_some(id)
                }));
        }
    }
}

impl Model {
    pub fn record_slide_navigation(
        &mut self,
        navigation: &SlideNavigation,
    ) -> Result<(), ModelError> {
        if navigation.links.is_empty()
            && navigation.sections.is_empty()
            && navigation.shows.is_empty()
        {
            return Ok(());
        }
        if self.deck.is_empty() || !self.deck.sections.is_empty() || !self.deck.shows.is_empty() {
            return Err(ModelError::InvalidLocation);
        }
        let mut copy = self.fork();
        copy.set_slide_sections(navigation.sections.clone())?;
        copy.set_custom_shows(navigation.shows.clone())?;
        for (&id, &page) in &navigation.links {
            copy.slide_settings(page)?;
            let entry = copy
                .objects
                .get_mut(&id)
                .ok_or(ModelError::MissingObject(id))?;
            if entry.slide.is_none() || entry.slide_link.is_some() {
                return Err(ModelError::InvalidLocation);
            }
            entry.slide_link = Some(page);
        }
        *self = copy;
        Ok(())
    }

    pub fn slide_size(&self) -> Option<SlideSize> {
        self.deck.size
    }

    pub fn set_slide_size(&mut self, size: SlideSize) -> Result<(), ModelError> {
        if size.width_emu == 0
            || size.height_emu == 0
            || size.width_emu.max(size.height_emu) > i64::MAX as u64
            || self.deck.is_empty()
        {
            return Err(ModelError::InvalidLocation);
        }
        self.check_document_input()?;
        self.deck.size = Some(size);
        Ok(())
    }

    pub fn slide_hidden(&self, id: SlideId) -> Result<bool, ModelError> {
        self.slide_settings(id)?;
        Ok(self.deck.hidden.contains(&id))
    }

    pub fn set_slide_hidden(&mut self, id: SlideId, hidden: bool) -> Result<(), ModelError> {
        self.slide_settings(id)?;
        self.check_document_input()?;
        if hidden {
            self.deck.hidden.insert(id);
        } else {
            self.deck.hidden.remove(&id);
        }
        Ok(())
    }

    pub fn slide_link(&self, object: ObjectId) -> Result<Option<SlideId>, ModelError> {
        Ok(self.entry(object)?.slide_link)
    }

    pub fn set_slide_link(
        &mut self,
        object: ObjectId,
        target: Option<SlideId>,
    ) -> Result<(), ModelError> {
        if self.slide_of(object)?.is_none() {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(id) = target {
            self.slide_settings(id)?;
        }
        self.check_edit_target(EditTarget::Object(object))?;
        self.objects
            .get_mut(&object)
            .ok_or(ModelError::MissingObject(object))?
            .slide_link = target;
        Ok(())
    }

    pub fn slide_sections(&self) -> &[SlideSection] {
        &self.deck.sections
    }

    pub fn set_slide_sections(&mut self, sections: Vec<SlideSection>) -> Result<(), ModelError> {
        self.check_document_input()?;
        let pages = self.slides();
        let mut next = pages.iter();
        for section in &sections {
            self.slide_settings(section.first)?;
            if !crate::comments::valid_text(&section.name) || !next.any(|&id| id == section.first) {
                return Err(ModelError::InvalidLocation);
            }
        }
        self.deck.sections = sections.into();
        Ok(())
    }

    pub fn custom_shows(&self) -> &[CustomShow] {
        &self.deck.shows
    }

    pub fn set_custom_shows(&mut self, shows: Vec<CustomShow>) -> Result<(), ModelError> {
        self.check_document_input()?;
        let mut names = BTreeSet::new();
        for show in &shows {
            if show.slides.is_empty() || !crate::comments::valid_text(&show.name) {
                return Err(ModelError::InvalidLocation);
            }
            if !names.insert(show.name.to_lowercase()) {
                return Err(ModelError::NameConflict);
            }
            for &page in &show.slides {
                self.slide_settings(page)?;
            }
        }
        self.deck.shows = shows.into();
        Ok(())
    }

    pub fn insert_slide(&mut self, index: usize) -> Result<SlideId, ModelError> {
        let count = self.deck.order.len();
        if index > count {
            return Err(ModelError::InvalidPosition { index, len: count });
        }
        let shared = self
            .deck
            .order
            .front()
            .and_then(|id| self.deck.guides.get(id))
            .filter(|lines| {
                self.deck
                    .order
                    .iter()
                    .all(|id| self.deck.guides.get(id) == Some(*lines))
            })
            .cloned();
        let id = self.begin_slide()?;
        if let Some(lines) = shared {
            self.deck.guides.insert(id, lines);
        }
        if index < count {
            let pages = self.deck.edit_order();
            pages.pop_back();
            pages.insert(index, id);
        }
        Ok(id)
    }

    pub fn slide_source(&self, page: SlideId) -> Option<SlideId> {
        self.deck.sources.get(&page).copied()
    }

    pub fn duplicate_slide(&mut self, page: SlideId) -> Result<SlideId, ModelError> {
        let position = self.deck.position(page)?;
        let members = self
            .page_objects()?
            .remove(&page)
            .ok_or(ModelError::MissingSlide(page))?;
        let mut copy = self.fork();
        let dest = copy.insert_slide(position + 1)?;
        copy.deck
            .sources
            .insert(dest, self.slide_source(page).unwrap_or(page));
        if self.deck.hidden.contains(&page) {
            copy.deck.hidden.insert(dest);
        }
        if let Some(design) = self.deck.page_designs.get(&page) {
            copy.deck.page_designs.insert(dest, design.clone());
        }
        if let Some(guides) = self.deck.guides.get(&page) {
            copy.deck.guides.insert(dest, guides.clone());
        }
        let mut settings = self.slide_settings(page)?.clone();
        if let Some(timer) = &mut settings.timer {
            loop {
                timer.id = allocate(&NEXT_ID)?;
                if !self.deck.timers.contains_key(&timer.id) {
                    break;
                }
            }
        }
        copy.set_slide_settings(dest, settings)?;
        for (_, comment) in self.comments() {
            if let CommentTarget::Slide {
                slide,
                x_emu,
                y_emu,
            } = comment.target
                && slide == page
            {
                let mut duplicate = comment.clone();
                duplicate.target = CommentTarget::Slide {
                    slide: dest,
                    x_emu,
                    y_emu,
                };
                copy.record_comment(duplicate, Default::default())?;
            }
        }
        let mut ids = BTreeMap::new();
        for &id in &members {
            self.check_copy(id)?;
            self.comments.check_object(id, None)?;
            ids.insert(id, ObjectId(allocate(&NEXT_ID)?));
        }
        let offset = self
            .order
            .iter()
            .rposition(|id| self.objects[id].slide == Some(page))
            .map_or(0, |i| i + 1);
        for (index, &source) in members.iter().enumerate() {
            let id = ids[&source];
            let mut entry = self.entry(source)?.clone();
            crate::review::check_structure(&entry)?;
            entry.slide = Some(dest);
            entry.source = Some(entry.source.unwrap_or(source));
            if entry.slide_link == Some(page) {
                entry.slide_link = Some(dest);
            }
            if let Some((owner, at)) = entry.picture_anchor {
                let parent = ids
                    .get(&owner)
                    .copied()
                    .ok_or(ModelError::InvalidLocation)?;
                entry.picture_anchor = Some((parent, at));
                copy.incoming.insert((parent, id));
            }
            match entry.object.as_ref() {
                Object::Drawing(_) | Object::Chart(_) => match Arc::make_mut(&mut entry.object) {
                    Object::Drawing(draw) => arrange::remap_slide_shape(&mut draw.shape, &ids),
                    Object::Chart(chart) => {
                        for series in &mut chart.series {
                            let rebind = |id: &mut ObjectId| {
                                if let Some(copy) = ids.get(id) {
                                    *id = *copy;
                                }
                            };
                            rebind(&mut series.values.table);
                            if let Some(range) = &mut series.categories {
                                rebind(&mut range.table);
                            }
                            if let Some(at) = &mut series.name_cell {
                                rebind(&mut at.table);
                            }
                        }
                    }
                    _ => unreachable!(),
                },
                Object::Table(table) => {
                    if !table.structured_tables().is_empty() || !table.pivots().is_empty() {
                        return Err(ModelError::InvalidLocation);
                    }
                    if !table.annotations().is_empty() {
                        let mut table = table.clone();
                        table.rebind_annotations(source, id);
                        entry.object = Arc::new(Object::Table(table));
                    }
                }
                _ => {}
            }
            copy.incoming
                .extend(entry.object.relations().map(|link| (link.target(), id)));
            copy.objects.insert(id, entry);
            copy.edit_order().insert(offset + index, id);
            copy.copy_diagnostics(source, id);
        }
        if let Some(transition) = self.deck.transitions.get(&page) {
            copy.deck.transitions.insert(dest, transition.clone());
        }
        copy.copy_animations(page, dest, &ids)?;
        if let Some(rows) = self.issues.get(&None) {
            for issue in rows.iter().filter(|d| d.source_slide == Some(page)) {
                copy.report_slide(dest, issue.kind, issue.location.clone())?;
            }
        }
        self.publish_deck(copy)?;
        Ok(dest)
    }
}

impl Transaction<'_> {
    pub fn insert_slide(&mut self, index: usize) -> Result<SlideId, ModelError> {
        self.0.insert_slide(index)
    }

    pub fn duplicate_slide(&mut self, id: SlideId) -> Result<SlideId, ModelError> {
        self.0.duplicate_slide(id)
    }

    pub fn set_slide_size(&mut self, size: SlideSize) -> Result<(), ModelError> {
        self.0.set_slide_size(size)
    }

    pub fn set_slide_hidden(&mut self, id: SlideId, hidden: bool) -> Result<(), ModelError> {
        self.0.set_slide_hidden(id, hidden)
    }

    pub fn set_slide_link(
        &mut self,
        id: ObjectId,
        target: Option<SlideId>,
    ) -> Result<(), ModelError> {
        self.0.set_slide_link(id, target)
    }

    pub fn set_slide_sections(&mut self, sections: Vec<SlideSection>) -> Result<(), ModelError> {
        self.0.set_slide_sections(sections)
    }

    pub fn set_custom_shows(&mut self, shows: Vec<CustomShow>) -> Result<(), ModelError> {
        self.0.set_custom_shows(shows)
    }
}
