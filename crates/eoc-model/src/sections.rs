//! A section hangs on the first paragraph of its text. It stays with the text when that paragraph goes or another one comes before it.
use crate::{HeaderFooter, Model, ModelError, Object, ObjectId, RunningPages, Section};

fn inherit(own: &mut HeaderFooter, before: &HeaderFooter) {
    for (slot, source) in [
        (&mut own.odd, &before.odd),
        (&mut own.even, &before.even),
        (&mut own.first, &before.first),
    ] {
        if slot.is_none() {
            slot.clone_from(source);
        }
    }
}

impl Model {
    pub(crate) fn section(&self, id: ObjectId) -> Option<&Section> {
        let properties = self.objects.get(&id)?.properties.as_deref()?;
        properties.section.as_deref()
    }

    /// Headers and footers whose plain runs an edit replaces. Their blocks no longer say the same.
    pub(crate) fn changed_headers(
        &self,
        id: ObjectId,
        new: Option<&Section>,
    ) -> Result<Vec<(ObjectId, bool, RunningPages)>, ModelError> {
        let old = self.paragraph_properties(id)?.section.as_deref();
        let slots = |section: Option<&Section>| {
            section.map(|s| {
                [&s.header, &s.footer]
                    .map(|part| [&part.odd, &part.even, &part.first].map(Clone::clone))
            })
        };
        let (old, new) = (
            slots(old).unwrap_or_default(),
            slots(new).unwrap_or_default(),
        );
        let mut changed = Vec::new();
        for (footer, (old, new)) in [false, true].into_iter().zip(old.into_iter().zip(new)) {
            let pages = [RunningPages::Odd, RunningPages::Even, RunningPages::First];
            for (pages, (old, new)) in pages.into_iter().zip(old.into_iter().zip(new)) {
                if old != new {
                    changed.push((id, footer, pages));
                }
            }
        }
        Ok(changed)
    }

    /// Mirrored margins and headers of even pages are switches of the whole document in Word 16.0.20625: a change
    /// in one section holds for all, and a new section has them as the document does. Returns what the others get.
    pub(crate) fn shared_switches(
        &self,
        id: ObjectId,
        new: Option<&mut Section>,
    ) -> Result<Option<[bool; 2]>, ModelError> {
        let Some(new) = new.filter(|_| self.has_word_settings()) else {
            return Ok(None);
        };
        let of = |section: &Section| [section.page.mirror, section.different_even];
        let old = self.paragraph_properties(id)?.section.as_deref().map(of);
        if old.is_none() {
            let others = self.order().iter().filter(|&&other| other != id);
            if let Some([mirror, even]) = others
                .filter_map(|&other| self.section(other))
                .map(of)
                .next()
            {
                new.page.mirror |= mirror;
                new.different_even |= even;
            }
        }
        let now = of(new);
        Ok((old != Some(now)).then_some(now))
    }

    pub(crate) fn share_switches(
        &mut self,
        changed: ObjectId,
        [mirror, even]: [bool; 2],
    ) -> Result<(), ModelError> {
        for id in self.order().to_vec() {
            if id != changed
                && let Some(section) = self.section(id)
                && (section.page.mirror, section.different_even) != (mirror, even)
            {
                let mut section = section.clone();
                section.page.mirror = mirror;
                section.different_even = even;
                self.set_section(id, Some(section))?;
            }
        }
        Ok(())
    }

    /// The settings of the page that hold for the text at this position of the body.
    pub fn section_at(&self, index: usize) -> Option<&Section> {
        (0..=index)
            .rev()
            .filter_map(|i| self.body_paragraph(i))
            .find_map(|id| self.section(id))
    }

    pub(crate) fn body_paragraph(&self, index: usize) -> Option<ObjectId> {
        let id = *self.order.get(index)?;
        matches!(self.objects[&id].object.as_ref(), Object::Paragraph(_)).then_some(id)
    }

    fn set_section(&mut self, id: ObjectId, section: Option<Section>) -> Result<(), ModelError> {
        let mut properties = self.paragraph_properties(id)?.clone();
        properties.section = section.map(Box::new);
        self.set_paragraph_properties(id, properties)
    }

    /// The paragraph with the settings of the text that ends before a position.
    fn section_start(&self, index: usize) -> Option<ObjectId> {
        let mut paragraphs = (0..index).rev().filter_map(|i| self.body_paragraph(i));
        let last = paragraphs.next()?;
        if self.section(last).is_some() {
            return Some(last);
        }
        let mut first = last;
        paragraphs
            .find(|&id| {
                first = id;
                self.section(id).is_some()
            })
            .or(Some(first))
    }

    /// Two sections become one at `owner`, with the page settings of the second. Headers that it took from the first one stay.
    fn join_sections(
        &mut self,
        [first, second]: [ObjectId; 2],
        owner: ObjectId,
    ) -> Result<(), ModelError> {
        let mut section = self.section(second).cloned().unwrap_or_default();
        let kept = section.clone();
        if let Some(before) = self.section(first) {
            inherit(&mut section.header, &before.header);
            inherit(&mut section.footer, &before.footer);
        }
        self.set_section(first, None)?;
        self.set_section(second, None)?;
        self.set_section(owner, Some(section))?;
        let free = |footer: bool, pages: RunningPages| {
            let side = if footer { &kept.footer } else { &kept.header };
            let own = match pages {
                RunningPages::Odd => &side.odd,
                RunningPages::Even => &side.even,
                RunningPages::First => &side.first,
            };
            own.is_none()
        };
        self.move_running(first, owner, free);
        self.move_headers(first, owner, free)?;
        self.move_running(second, owner, |_, _| true);
        self.move_headers(second, owner, |_, _| true)?;
        Ok(())
    }

    /// The end of the section before this paragraph goes away. The text before it takes the settings that begin here.
    pub(crate) fn join_section_at(&mut self, second: ObjectId) -> Result<(), ModelError> {
        if self.section(second).is_none() {
            return Ok(());
        }
        let index = self.index(second)?;
        match self.section_start(index) {
            Some(start) => self.join_sections([start, second], start),
            None => Ok(()),
        }
    }

    /// Before a paragraph leaves the text for good.
    pub(crate) fn release_section(&mut self, id: ObjectId, index: usize) -> Result<(), ModelError> {
        if self.body_paragraph(index) != Some(id) {
            return Ok(());
        }
        let next = (index + 1..self.order.len()).find_map(|i| self.body_paragraph(i));
        let opens = self.section(id).is_some();
        match next {
            Some(next) if opens && self.section(next).is_none() => self.pass_section(id, next),
            Some(next) if opens => self.join_sections([id, next], next),
            // In Word the break stands in the paragraph that goes. ODF starts the pages with the next one, which stays.
            Some(next) if self.section(next).is_some() && self.has_word_settings() => {
                self.join_section_at(next)
            }
            None if opens => self.move_headers(id, id, |_, _| false),
            _ => Ok(()),
        }
    }

    /// The first paragraph of a section moves elsewhere. `next` is where the text behind it begins.
    pub(crate) fn leave_section(&mut self, id: ObjectId, next: usize) -> Result<(), ModelError> {
        if self.section(id).is_some()
            && let Some(next) = (next..self.order.len()).find_map(|i| self.body_paragraph(i))
            && self.section(next).is_none()
        {
            self.pass_section(id, next)?;
        }
        Ok(())
    }

    /// A paragraph that now stands before the first one of a section begins it.
    pub(crate) fn enter_section(&mut self, id: ObjectId) -> Result<(), ModelError> {
        let index = self
            .order
            .index_of(&id)
            .ok_or(ModelError::MissingObject(id))?;
        if self.body_paragraph(index) == Some(id)
            && self.section(id).is_none()
            && let Some(next) = (index + 1..self.order.len()).find_map(|i| self.body_paragraph(i))
            && self.section(next).is_some()
        {
            self.pass_section(next, id)?;
        }
        Ok(())
    }

    /// Gives the settings of one paragraph to another that now stands first in the section.
    fn pass_section(&mut self, from: ObjectId, to: ObjectId) -> Result<(), ModelError> {
        if let Some(section) = self.section(from).cloned() {
            self.set_section(from, None)?;
            self.set_section(to, Some(section))?;
            self.move_running(from, to, |_, _| true);
            self.move_headers(from, to, |_, _| true)?;
        }
        Ok(())
    }
}
