use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{Alignment, Object, ObjectId, ReferenceKind, Section, SectionBreak, Shared};

use super::{
    OutputPage, Pager, PaginationError, Result, columns::Begins, emu, runs::Content,
    spacing::Previous,
};
use crate::pages::{Sections, Value, page_details, value};
use crate::{PageContext, PageText, page_layout};

impl OutputPage {
    pub(super) fn blank(
        physical: u32,
        section: Option<ObjectId>,
        [width, height]: [i64; 2],
    ) -> Self {
        Self {
            physical,
            section,
            in_section: physical,
            displayed: physical.to_string(),
            parity_blank: false,
            overflow: Shared::default(),
            width,
            height,
            lines: Shared::default(),
            flow: Shared::default(),
            fragments: Shared::default(),
            review_area: None,
            balloons: Shared::default(),
            rects: Shared::default(),
            images: Shared::default(),
            equations: Shared::default(),
            unfinished: Shared::default(),
            unread: Shared::default(),
            marker_printer_fallbacks: Shared::default(),
        }
    }
}

impl Pager<'_> {
    pub(super) fn new_page(&mut self) -> Result<()> {
        eoc_model::tasks::checkpoint()?;
        if !self.pages.is_empty() {
            self.close_region(true)?;
            self.flush_notes(true)?;
        }
        self.append_sheet()?;
        self.begin_region(emu(self.layout.body_y.start), 0);
        self.pictures.clear();
        self.continue_notes()
    }

    pub(super) fn append_sheet(&mut self) -> Result<()> {
        self.charge(size_of::<OutputPage>())?;
        let physical =
            u32::try_from(self.pages.len() + 1).map_err(|_| PaginationError::ResourceLimit)?;
        let page = self.section.page;
        self.layout = page_layout(&self.section, physical)?;
        let size = [emu(page.width), emu(page.height)];
        let mut sheet = OutputPage::blank(physical, self.owner, size);
        sheet.review_area = super::review::area(
            &self.section,
            physical,
            self.comments,
            self.options.review_view(),
        );
        self.pages.push(sheet);
        self.make_room()
    }

    pub(super) fn next_column(&mut self) -> Result<()> {
        if self.column + 1 == self.layout.columns.len() {
            self.new_page()
        } else {
            self.close_column()?;
            self.flush_notes(false)?;
            self.enter_column();
            self.continue_notes()
        }
    }

    pub(super) fn fit(&mut self, object: ObjectId, height: i64) -> Result<()> {
        if height < 1 || height > emu(self.layout.body_y.end - self.layout.body_y.start) {
            return Err(PaginationError::Overflow(object));
        }
        while self.y > self.vertical().end - height {
            self.next_column()?;
        }
        Ok(())
    }

    pub(super) fn section(&mut self, id: ObjectId, section: &Section) -> Result<()> {
        if self.owner == Some(id) {
            return Ok(());
        }
        let same_paper = section.page == self.section.page;
        let fresh = !same_paper || self.notes.has_footnotes();
        let continuous = !fresh && section.start == SectionBreak::Continuous;
        let next_column = !fresh
            && section.start == SectionBreak::NextColumn
            && section.columns == self.section.columns
            && self.column + 1 < self.layout.columns.len();
        let occupied = self.region.used.max(self.y);
        let share = next_column || continuous && occupied < emu(self.layout.body_y.end);
        if next_column {
            self.next_column()?;
        } else {
            self.close_region(!share)?;
            if share {
                self.limit_columns(occupied);
            }
        }
        self.balance = None;
        // The spacing around a continuous break is that between two paragraphs. Behind columns it counts
        // from the one that reaches furthest down.
        let joined = share && !next_column && self.model.has_word_settings();
        let after = self.region.spaced.max(occupied) - occupied;
        let previous = match self.previous.filter(|_| joined) {
            Some(previous) => Some(Previous { after, ..previous }),
            None => (joined && after > 0).then(|| Previous {
                after,
                ..Previous::default()
            }),
        };
        if !share {
            let odd = (self.pages.len() + 1) % 2 == 1;
            if section.start == SectionBreak::OddPage && !odd
                || section.start == SectionBreak::EvenPage && odd
            {
                self.new_page()?;
                self.page().parity_blank = true;
                self.page().review_area = None;
            }
        }
        self.owner = Some(id);
        self.section = section.clone();
        if share {
            let mut layout = page_layout(section, self.pages.len() as u32)?;
            if next_column && layout.separators.is_empty() {
                // Identical column geometry can still have a rule ending in an earlier section.
                layout.separators = std::mem::take(&mut self.layout.separators);
            }
            self.layout = layout;
            if !next_column {
                self.make_room()?;
                self.begin_region(occupied, 0);
                self.previous = previous;
                if joined && self.layout.columns.len() > 1 {
                    // All columns begin below that spacing, and the first one takes it from its paragraph.
                    let end = emu(self.layout.body_y.end);
                    // Spacing that the two paragraphs leave out between them moves no column.
                    let style = self.model.object_style(id)?;
                    let left_out = |p: &Previous| p.contextual && p.style == style;
                    let after = previous.filter(|p| !left_out(p)).map_or(0, |p| p.after);
                    self.region.top = self.region.top.saturating_add(after).min(end);
                    self.region.used = self.region.top;
                    self.region.spaced = self.region.top;
                }
            }
        } else {
            self.new_page()?;
        }
        self.region.begins = Begins::Section;
        self.starts.insert(id, self.pages.len() as u32);
        Ok(())
    }

    fn active_fields(&self) -> Result<BTreeSet<&str>> {
        let mut used = BTreeMap::<ObjectId, [bool; 3]>::new();
        for page in &self.pages {
            if page.parity_blank {
                continue;
            }
            let Some(owner) = page.section else { continue };
            let Some(section) = self.model.paragraph_properties(owner)?.section.as_deref() else {
                continue;
            };
            let variant = if section.different_first && self.starts[&owner] == page.physical {
                2
            } else if section.different_even && self.ordinal(owner, page.physical).is_multiple_of(2)
            {
                1
            } else {
                0
            };
            used.entry(owner).or_default()[variant] = true;
        }
        // Resolve links in document order, including continuous sections with no first page of their own.
        let mut inherited = [[None; 3]; 2];
        let mut names = BTreeSet::new();
        for &id in self.model.order() {
            if !self.starts.contains_key(&id) {
                continue;
            }
            let Some(section) = self.model.paragraph_properties(id)?.section.as_deref() else {
                continue;
            };
            for (slots, part) in inherited.iter_mut().zip([&section.header, &section.footer]) {
                for (index, runs) in [&part.odd, &part.even, &part.first].into_iter().enumerate() {
                    if let Some(runs) = runs {
                        slots[index] = Some((id, runs));
                    }
                    if !used.get(&id).is_some_and(|variants| variants[index]) {
                        continue;
                    }
                    let Some((source, runs)) = slots[index] else {
                        continue;
                    };
                    for run in runs {
                        match value(run)? {
                            Value::Reference(name) => {
                                names.insert(name);
                            }
                            Value::Date if self.options.date.is_empty() => {
                                return Err(PaginationError::MissingDate(source));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(names)
    }

    pub(super) fn references(&self) -> Result<BTreeMap<String, String>> {
        let names = self.active_fields()?;
        let mut values = BTreeMap::new();
        if names.is_empty() {
            return Ok(values);
        }
        for id in self.model.walk() {
            let Object::Paragraph(_) = self.model.object(id)? else {
                continue;
            };
            let mut projected = None;
            for reference in &self.model.paragraph_properties(id)?.references {
                let ReferenceKind::Bookmark(name) = &reference.kind else {
                    continue;
                };
                if !names.contains(name.as_str()) {
                    continue;
                }
                if projected.is_none() {
                    projected = Some(Content::paragraph(
                        self.model,
                        id,
                        self.options,
                        None,
                        None,
                    )?);
                }
                let value = projected
                    .as_ref()
                    .ok_or(PaginationError::InvalidGeometry)?
                    .bookmark(&reference.bytes);
                if values.insert(name.clone(), value).is_some() {
                    return Err(PaginationError::Unsupported(id));
                }
            }
        }
        Ok(values)
    }

    /// Header, footer and page number of every page, up to and including the first that fails.
    pub(super) fn running_texts(&self) -> Result<Vec<Option<Result<PageText>>>> {
        let fields = self.references()?;
        let sections = Sections::new(self.model)?;
        let mut end = 0;
        let mut texts = Vec::with_capacity(self.pages.len());
        for (index, page) in self.pages.iter().enumerate() {
            let Some(owner) = page.section else {
                texts.push(None);
                continue;
            };
            // A shared page belongs to its opening section. Both sections count that page.
            if index >= end {
                end =
                    index + self.pages[index..].partition_point(|page| page.section == Some(owner));
            }
            let text = page_details(
                !page.parity_blank,
                sections.through(owner)?,
                &PageContext {
                    physical: page.physical,
                    total: self.pages.len() as u32,
                    starts: &self.starts,
                    date: &self.options.date,
                    references: &fields,
                },
                |_| Ok(self.pages[end - 1].physical),
            );
            let failed = text.is_err();
            texts.push(Some(text.map_err(Into::into)));
            if failed {
                break;
            }
        }
        Ok(texts)
    }

    pub(super) fn running_text(
        &mut self,
        index: usize,
        text: PageText,
        references: &Arc<BTreeMap<String, String>>,
    ) -> Result<()> {
        self.pages[index].displayed = text.displayed;
        self.pages[index].in_section = text.in_section;
        let Some(owner) = self.pages[index]
            .section
            .filter(|_| !self.pages[index].parity_blank)
        else {
            return Ok(());
        };
        let default = Section::default();
        let section = self
            .model
            .paragraph_properties(owner)?
            .section
            .as_deref()
            .unwrap_or(&default);
        let printed = if self.model.has_running_stories() {
            let same = |page: &&OutputPage| page.section == Some(owner);
            let end = self.pages[index..].iter().take_while(same).count() as u32;
            let numbers = super::running::Numbers {
                page: (text.ordinal, section.number_format),
                total: self.pages.len() as u32,
                section: text.in_section + end.saturating_sub(1),
                date: self.options.date.clone(),
                references: Arc::clone(references),
            };
            self.print_stories(index, numbers)?
        } else {
            [false; 2]
        };
        let shown = [
            printed[0] || !text.header.is_empty(),
            printed[1] || !text.footer.is_empty(),
        ];
        self.edge_page(index, section, shown)?;
        let paper = page_layout(section, self.pages[index].physical)?;
        let x = emu(paper.body_x.start)..emu(paper.body_x.end);
        for ((value, header), printed) in [(text.header, true), (text.footer, false)]
            .into_iter()
            .zip(printed)
        {
            if value.is_empty() || printed {
                continue;
            }
            self.charge(value.len())?;
            let mut content = Content::plain(owner, &value);
            self.character_grid(&mut content, section)?;
            let (lines, total) = self.fixed_lines(
                &content,
                x.end - x.start,
                Alignment::Start,
                super::spacing::line_pitch(section),
                None,
            )?;
            let mut y = if header {
                let top = emu(section.page.header);
                if top + total > emu(paper.body_y.start) {
                    return Err(PaginationError::Overflow(owner));
                }
                top
            } else {
                let top = self.pages[index].height - emu(section.page.footer) - total;
                if top < emu(paper.body_y.end) {
                    return Err(PaginationError::Overflow(owner));
                }
                top
            };
            for line in lines {
                let h = line.line.thickness;
                self.emit(index, &content, line, x.clone(), y, Alignment::Start)?;
                y += h;
            }
        }
        Ok(())
    }
}
