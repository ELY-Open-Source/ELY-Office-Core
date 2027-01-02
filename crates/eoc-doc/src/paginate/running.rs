//! Headers and footers that the document holds as blocks. They are laid out like the text of the body,
//! take their room from it and get their page numbers when all pages are known.
//! Measured in Word 16.0.20625 with 69 documents in modes 12 and 15.
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{FieldCode, Model, ObjectId, ReferenceKind, RunningPages, Section, StoryId};

use super::body::Body;
use super::columns::Begins;
use super::runs::Content;
use super::{OutputPage, Pager, PaginationError, Result, emu};
use crate::lists::number;
use crate::page_layout;

/// The header does not end before the page does. What it takes is counted afterwards.
const ENDLESS: u32 = i32::MAX as u32;
/// Body text keeps at least this room in twips between a tall header and a tall footer.
const LEAST: u32 = 400;

type Key = (ObjectId, bool, RunningPages);

#[derive(Default)]
pub(super) struct Running<'a> {
    sections: Vec<(ObjectId, &'a Section)>,
    heights: BTreeMap<(Key, [u32; 2]), i64>,
    contexts: BTreeMap<Key, Arc<Body>>,
    /// What fields show while a header is laid out. None outside of headers.
    fields: Option<Fields>,
}

/// Numbers of one page. Without them fields keep the result that is stored with them.
#[derive(Clone, Default)]
pub(super) struct Fields {
    known: Option<Numbers>,
}

#[derive(Clone)]
pub(super) struct Numbers {
    pub page: (u32, eoc_model::NumberFormat),
    pub total: u32,
    pub section: u32,
    pub date: String,
    pub references: Arc<BTreeMap<String, String>>,
}

impl Fields {
    fn value(&self, field: &eoc_model::BodyField) -> Result<Option<String>> {
        let Some(known) = self.known.as_ref().filter(|_| !field.locked) else {
            return Ok(None);
        };
        if field.instruction.trim().eq_ignore_ascii_case("DATE") {
            return Ok(Some(known.date.clone()));
        }
        let (ordinal, format) = known.page;
        let format = field.number_format().unwrap_or(format);
        Ok(match field.code() {
            Some(FieldCode::Page) => Some(number(format, ordinal)?),
            Some(FieldCode::NumPages) => Some(number(format, known.total)?),
            Some(FieldCode::SectionPages) => Some(number(format, known.section)?),
            Some(FieldCode::Reference(name)) => known.references.get(name).cloned(),
            _ => None,
        })
    }
}

impl<'a> Running<'a> {
    pub(super) fn new(model: &'a Model) -> Result<Self> {
        let mut result = Self::default();
        for &id in model.order() {
            if matches!(model.object(id)?, eoc_model::Object::Paragraph(_))
                && let Some(section) = model.paragraph_properties(id)?.section.as_deref()
            {
                result.sections.push((id, section));
            }
        }
        Ok(result)
    }

    pub(super) fn sections(&self) -> &[(ObjectId, &'a Section)] {
        &self.sections
    }

    fn through(&self, owner: ObjectId) -> &[(ObjectId, &'a Section)] {
        let last = self.sections.iter().position(|(id, _)| *id == owner);
        last.map_or(&[], |last| &self.sections[..=last])
    }
}

/// Word goes by the printed number of a page for its even headers, not by the sheet.
pub(crate) fn variant(section: &Section, first: bool, ordinal: u32) -> RunningPages {
    if first && section.different_first {
        RunningPages::First
    } else if section.different_even && ordinal.is_multiple_of(2) {
        RunningPages::Even
    } else {
        RunningPages::Odd
    }
}

impl Pager<'_> {
    /// The number of a page before its format, from the sections up to the one that it belongs to.
    pub(super) fn ordinal(&self, owner: ObjectId, physical: u32) -> u32 {
        let (mut origin, mut start) = (1, 1);
        for (index, (id, section)) in self.running.through(owner).iter().enumerate() {
            if let Some(number) = section.number_start {
                start = number;
                origin = if index == 0 {
                    1
                } else {
                    self.starts.get(id).copied().unwrap_or(physical)
                };
            }
        }
        start.saturating_add(physical.saturating_sub(origin))
    }

    /// The header and the footer of a page, where the document holds them as blocks.
    fn running_stories(&self, owner: ObjectId, physical: u32) -> [Option<Key>; 2] {
        let sections = self.running.through(owner);
        let Some((_, section)) = sections.last() else {
            return [None; 2];
        };
        let first = self
            .starts
            .get(&owner)
            .is_none_or(|&start| start == physical);
        let pages = variant(section, first, self.ordinal(owner, physical));
        [false, true].map(|footer| {
            let source = sections.iter().rev().find(|(_, section)| {
                let part = if footer {
                    &section.footer
                } else {
                    &section.header
                };
                match pages {
                    RunningPages::First => part.first.is_some(),
                    RunningPages::Even => part.even.is_some(),
                    RunningPages::Odd => part.odd.is_some(),
                }
            });
            source
                .map(|(id, _)| (*id, footer, pages))
                .filter(|&key| !self.story_blocks(key).is_empty())
        })
    }

    fn story_blocks(&self, (section, footer, pages): Key) -> &[ObjectId] {
        let story = StoryId::Header {
            section,
            footer,
            pages,
        };
        self.model.story(story).unwrap_or_default()
    }

    /// Moves the edges of the body behind a header and footer that reach into it. A negative margin forbids that.
    pub(super) fn make_room(&mut self) -> Result<()> {
        if !self.model.has_running_stories() {
            return Ok(());
        }
        let page = self.page();
        let (physical, height, owner) = (page.physical, page.height, page.section);
        let Some(owner) = owner else { return Ok(()) };
        let stories = self.running_stories(owner, physical);
        let Some((_, section)) = self.running.through(owner).last() else {
            return Ok(());
        };
        let paper = section.page;
        let x = self.layout.body_x.clone();
        let twips = |at: i64| {
            u32::try_from(at.div_euclid(eoc_model::EMU_PER_TWIP).max(0))
                .map_err(|_| PaginationError::ResourceLimit)
        };
        let [header, footer] = stories;
        if let Some(key) = header
            && paper.top >= 0
        {
            let end = emu(paper.header) + self.running_height(key, &x)?;
            let start = twips(end + eoc_model::EMU_PER_TWIP - 1)?;
            self.layout.body_y.start = self.layout.body_y.start.max(start);
        }
        if let Some(key) = footer
            && paper.bottom >= 0
        {
            let top = height - emu(paper.footer) - self.running_height(key, &x)?;
            self.layout.body_y.end = self.layout.body_y.end.min(twips(top)?);
        }
        let body = &mut self.layout.body_y;
        if body.end.saturating_sub(body.start) < LEAST {
            body.end = body.end.max(LEAST);
            body.start = body.start.min(body.end - LEAST);
        }
        Ok(())
    }

    fn running_height(&mut self, key: Key, x: &Range<u32>) -> Result<i64> {
        if let Some(&height) = self.running.heights.get(&(key, [x.start, x.end])) {
            return Ok(height);
        }
        let saved = self.save_position();
        let top = emu(x.start);
        let bottom = self.lay_story(key, x, top, Fields::default())?;
        self.restore_position(&saved);
        let height = bottom - top;
        self.running.heights.insert((key, [x.start, x.end]), height);
        Ok(height)
    }

    /// Lays a header out on the last page and returns where it ends, the spacing after it included.
    fn lay_story(&mut self, key: Key, x: &Range<u32>, y: i64, fields: Fields) -> Result<i64> {
        let context = match self.running.contexts.get(&key) {
            Some(context) => Arc::clone(context),
            None => {
                let blocks = self.story_blocks(key);
                let context = Arc::new(Body::of_story(self.model, blocks)?);
                self.running.contexts.insert(key, Arc::clone(&context));
                context
            }
        };
        let layout = self.layout.clone();
        let (region, column, top) = (self.region, self.column, self.y);
        let (previous, open_box) = (self.previous.take(), self.open_box.take());
        let (first_line, balance) = (self.first_line, self.balance.take());
        let pictures = std::mem::take(&mut self.pictures);
        let notes = std::mem::take(&mut self.notes);
        self.layout.columns = std::iter::once(x.clone()).collect();
        self.layout.body_y.end = ENDLESS;
        self.column = 0;
        self.region.active = false;
        self.region.top = y;
        self.region.begins = Begins::Section;
        self.y = y;
        let outer = self.running.fields.replace(fields);
        let mut result = Ok(());
        for &id in &context.ids {
            result = self.object(id, &context);
            if result.is_err() {
                break;
            }
        }
        self.running.fields = outer;
        let after = self.previous.map_or(0, |previous| previous.after);
        let bottom = self.y.saturating_add(after);
        self.layout = layout;
        (self.region, self.column, self.y) = (region, column, top);
        (self.previous, self.open_box) = (previous, open_box);
        (self.first_line, self.balance) = (first_line, balance);
        self.pictures = pictures;
        self.notes = notes;
        result.map(|()| bottom)
    }

    /// Prints the header and footer of a finished page. Returns which of both the document holds as blocks.
    pub(super) fn print_stories(&mut self, index: usize, numbers: Numbers) -> Result<[bool; 2]> {
        let page = &self.pages[index];
        let (physical, height, owner) = (page.physical, page.height, page.section);
        let size = [page.width, page.height];
        let Some(owner) = owner.filter(|_| !page.parity_blank) else {
            return Ok([false; 2]);
        };
        let stories = self.running_stories(owner, physical);
        let Some(&(_, section)) = self.running.through(owner).last() else {
            return Ok([false; 2]);
        };
        if stories == [None; 2] {
            return Ok([false; 2]);
        }
        // The layout always works on the last page, so this one stands alone for a moment.
        let blank = OutputPage::blank(physical, Some(owner), size);
        let page = std::mem::replace(&mut self.pages[index], blank);
        let pages = std::mem::replace(&mut self.pages, vec![page]);
        let layout = std::mem::replace(&mut self.layout, page_layout(section, physical)?);
        let outer = std::mem::replace(&mut self.section, section.clone());
        let x = self.layout.body_x.clone();
        let mut result = Ok(());
        for key in stories.into_iter().flatten() {
            result = self.print_story(key, &x, height, owner, &numbers);
            if result.is_err() {
                break;
            }
        }
        self.section = outer;
        self.layout = layout;
        let page = std::mem::replace(&mut self.pages, pages).pop();
        self.pages[index] = page.ok_or(PaginationError::InvalidGeometry)?;
        result.map(|()| stories.map(|key| key.is_some()))
    }

    fn print_story(
        &mut self,
        key: Key,
        x: &Range<u32>,
        height: i64,
        owner: ObjectId,
        numbers: &Numbers,
    ) -> Result<()> {
        let y = if key.1 {
            height - emu(self.section.page.footer) - self.running_height(key, x)?
        } else {
            emu(self.section.page.header)
        };
        let page = &self.pages[0];
        let (lines, flow) = (page.lines.len(), page.flow.len());
        let fields = Fields {
            known: Some(numbers.clone()),
        };
        self.lay_story(key, x, y.max(0), fields)?;
        let page = &mut self.pages[0];
        page.flow.truncate(flow);
        // Places in the text of the body never lead into a header.
        for line in &mut page.lines[lines..] {
            line.object = owner;
            line.source = None;
            line.cell = None;
            line.path.clear();
        }
        Ok(())
    }

    pub(super) fn in_header(&self) -> bool {
        self.running.fields.is_some()
    }

    /// Puts the values of this page in the place of stored field results. Breaks mean nothing in a header.
    pub(super) fn show_fields(&self, content: &mut Content) -> Result<()> {
        let Some(fields) = &self.running.fields else {
            return Ok(());
        };
        content.breaks.clear();
        let references = &self.model.paragraph_properties(content.object)?.references;
        for reference in references.iter().rev() {
            let ReferenceKind::Field(field) = &reference.kind else {
                continue;
            };
            if let Some(value) = fields.value(field)?
                && let Some(range) = content.displayed(&reference.bytes)
            {
                content.replace(range, &value);
            }
        }
        Ok(())
    }
}
