use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    Alignment, Field, HeaderRun, Object, ObjectId, ReferenceKind, Section, SectionBreak,
};

use super::{OutputPage, Pager, PaginationError, Result, emu, runs::Content};
use crate::{PageContext, ReviewView, page_layout, review_text};

impl Pager<'_> {
    pub(super) fn new_page(&mut self) -> Result<()> {
        if !self.pages.is_empty() {
            self.close_region(true)?;
            self.flush_notes(true)?;
        }
        self.charge(size_of::<OutputPage>())?;
        let physical =
            u32::try_from(self.pages.len() + 1).map_err(|_| PaginationError::ResourceLimit)?;
        let page = self.section.page;
        self.layout = page_layout(&self.section, physical)?;
        self.pages.push(OutputPage {
            physical,
            section: self.owner,
            in_section: physical,
            displayed: physical.to_string(),
            parity_blank: false,
            overflow: Vec::new(),
            width: emu(page.width),
            height: emu(page.height),
            lines: Vec::new(),
            rects: Vec::new(),
            images: Vec::new(),
            equations: Vec::new(),
            marker_printer_fallbacks: Vec::new(),
        });
        self.begin_region(emu(self.layout.body_y.start), 0);
        self.pictures.clear();
        self.continue_notes()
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
        if !share {
            let odd = (self.pages.len() + 1) % 2 == 1;
            if section.start == SectionBreak::OddPage && !odd
                || section.start == SectionBreak::EvenPage && odd
            {
                self.new_page()?;
                self.page().parity_blank = true;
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
                self.begin_region(occupied, 0);
            }
        } else {
            self.new_page()?;
        }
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
            } else if section.different_even && page.physical.is_multiple_of(2) {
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
                        match run {
                            HeaderRun::Field(Field::Reference(name)) => {
                                names.insert(name.as_str());
                            }
                            HeaderRun::Field(Field::Date) if self.options.date.is_empty() => {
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

    fn references(&self) -> Result<BTreeMap<String, String>> {
        let names = self.active_fields()?;
        let mut values = BTreeMap::new();
        if names.is_empty() {
            return Ok(values);
        }
        for &id in self.model.order() {
            let Object::Paragraph(text) = self.model.object(id)? else {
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
                let bytes = &reference.bytes;
                let value = if self.options.review == ReviewView::Final {
                    text[bytes.clone()].to_owned()
                } else {
                    if projected.is_none() {
                        projected = Some(review_text(self.model, id, self.options.review)?);
                    }
                    let view = projected.as_ref().ok_or(PaginationError::InvalidGeometry)?;
                    let mut value = String::new();
                    for span in &view.spans {
                        if span.bytes.is_empty() {
                            continue;
                        }
                        if span.source.is_empty() && bytes.contains(&span.source.start) {
                            value.push_str(&view.text[span.bytes.clone()]);
                        } else if span.source.start < bytes.end && span.source.end > bytes.start {
                            let start =
                                span.bytes.start + bytes.start.saturating_sub(span.source.start);
                            let end = span.bytes.end - span.source.end.saturating_sub(bytes.end);
                            value.push_str(&view.text[start..end]);
                        }
                    }
                    value
                };
                if values.insert(name.clone(), value).is_some() {
                    return Err(PaginationError::Unsupported(id));
                }
            }
        }
        Ok(values)
    }

    pub(super) fn running_text(&mut self) -> Result<()> {
        let fields = self.references()?;
        for index in 0..self.pages.len() {
            let Some(owner) = self.pages[index].section else {
                continue;
            };
            let physical = self.pages[index].physical;
            let text = crate::pages::page_details(
                !self.pages[index].parity_blank,
                self.model,
                owner,
                &PageContext {
                    physical,
                    total: self.pages.len() as u32,
                    starts: &self.starts,
                    date: &self.options.date,
                    references: &fields,
                },
            )?;
            self.pages[index].displayed = text.displayed;
            self.pages[index].in_section = text.in_section;
            if self.pages[index].parity_blank {
                continue;
            }
            let default = Section::default();
            let section = self
                .model
                .paragraph_properties(owner)?
                .section
                .as_deref()
                .unwrap_or(&default);
            let paper = page_layout(section, physical)?;
            let x = emu(paper.body_x.start)..emu(paper.body_x.end);
            for (value, header) in [(text.header, true), (text.footer, false)] {
                if value.is_empty() {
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
        }
        Ok(())
    }
}
