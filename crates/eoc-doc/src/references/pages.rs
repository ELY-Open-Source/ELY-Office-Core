use std::{collections::BTreeMap, ops::Range};

use eoc_model::{NumberFormat, ObjectId, Section, SectionBreak};

use super::{FieldId, ReferenceError, ReferenceIndex};
use crate::{OutputPage, Shown, lists::number, pages::displayed};

#[derive(Clone, Copy, Debug)]
pub struct FieldPages<'a> {
    pub total: u32,
    /// One-based physical page of each paragraph, including the opening paragraphs of sections.
    pub pages: &'a BTreeMap<ObjectId, u32>,
}

pub(super) struct Layout<'a> {
    pages: FieldPages<'a>,
    spans: BTreeMap<ObjectId, Vec<(Range<usize>, u32)>>,
    output: Option<&'a [OutputPage]>,
    pub visible: BTreeMap<ObjectId, crate::paginate::Content>,
}

impl<'a> Layout<'a> {
    pub fn supplied(pages: FieldPages<'a>) -> Self {
        Self {
            pages,
            spans: BTreeMap::new(),
            output: None,
            visible: BTreeMap::new(),
        }
    }

    pub fn measured(
        output: &'a [OutputPage],
        starts: &'a BTreeMap<ObjectId, u32>,
    ) -> Result<Self, ReferenceError> {
        let total =
            u32::try_from(output.len()).map_err(|_| eoc_model::ModelError::ResourceLimit)?;
        let mut layout = Self::supplied(FieldPages {
            total,
            pages: starts,
        });
        layout.output = Some(output);
        for page in output {
            for line in &page.lines {
                if let Some(range) = &line.source
                    && !line.repeated
                    && line.cell.is_none_or(|cell| cell.table != line.object)
                {
                    layout
                        .spans
                        .entry(line.object)
                        .or_default()
                        .push((range.clone(), page.physical));
                }
            }
            // A paragraph cut off by its cell is still on the page of that cell.
            for hidden in &page.overflow {
                if hidden.cell.is_some_and(|cell| cell.table != hidden.object) {
                    let spans = layout.spans.entry(hidden.object).or_default();
                    spans.push((hidden.bytes.clone(), page.physical));
                }
            }
        }
        for spans in layout.spans.values_mut() {
            spans.sort_by_key(|(range, _)| range.start);
        }
        Ok(layout)
    }

    /// Gives each paragraph of the document its part of the text that a view has joined.
    pub fn relocate(&mut self, shown: &Shown) {
        let mut spans = BTreeMap::new();
        for place in shown.joined() {
            let end = shown
                .pieces(place.shown)
                .map(|piece| piece.at)
                .find(|&at| at > place.at)
                .unwrap_or(usize::MAX);
            let mut own = Vec::new();
            for (range, page) in self.spans.get(&place.shown).into_iter().flatten() {
                if range.start <= end && range.end >= place.at {
                    let start = range.start.max(place.at) - place.at;
                    own.push((start..range.end.min(end) - place.at, *page));
                }
            }
            if own.is_empty() {
                own.extend(self.pages.pages.get(&place.shown).map(|&page| (0..0, page)));
            }
            spans.insert(place.id, own);
        }
        self.spans.extend(spans);
    }

    pub fn project(
        &mut self,
        model: &eoc_model::Model,
        options: &crate::PrintOptions,
        index: &ReferenceIndex,
        selected: &[FieldId],
    ) -> Result<(), crate::PaginationError> {
        let mut targets = std::collections::BTreeSet::new();
        for &id in selected {
            if index.locked(model, id)? {
                continue;
            }
            match super::field(model, id)?.1.code() {
                Some(eoc_model::FieldCode::Reference(_)) => {
                    if let Some(target) = index.destinations.get(&id) {
                        targets.insert(target.paragraph);
                    }
                }
                Some(eoc_model::FieldCode::TableOfContents { first, last, .. }) => {
                    targets.extend(
                        super::update::headings(index, first, last).map(|h| h.target.paragraph),
                    );
                }
                _ => {}
            }
        }
        for id in targets {
            let projection = crate::paginate::Content::paragraph(model, id, options, None, None)?;
            let original = eoc_model::EditTarget::Object(id).text(model)?;
            if projection.bookmark(&(0..original.len())) != original
                || !model.revisions(id)?.is_empty()
            {
                self.visible.insert(id, projection);
            }
        }
        Ok(())
    }

    pub fn at(
        &self,
        field: FieldId,
        paragraph: ObjectId,
        byte: usize,
    ) -> Result<u32, ReferenceError> {
        if let Some(spans) = self.spans.get(&paragraph) {
            let next = spans.partition_point(|(range, _)| range.start <= byte);
            return Ok(spans[next.saturating_sub(1)].1);
        }
        self.physical(field, paragraph)
    }

    pub(super) fn physical(
        &self,
        field: FieldId,
        paragraph: ObjectId,
    ) -> Result<u32, ReferenceError> {
        let spans = self.spans.get(&paragraph);
        let first = spans.and_then(|spans| spans.first()).map(|(_, page)| page);
        let &page = self
            .pages
            .pages
            .get(&paragraph)
            .or(first)
            .ok_or(ReferenceError::MissingPage { field, paragraph })?;
        if page == 0 || page > self.pages.total {
            return Err(ReferenceError::InvalidPage { field, paragraph });
        }
        Ok(page)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct SectionStart {
    paragraph: ObjectId,
    format: NumberFormat,
    restart: (usize, u32),
    shared: bool,
}

impl ReferenceIndex {
    pub(super) fn record_section(&mut self, paragraph: ObjectId, section: Option<&Section>) {
        if let Some(section) = section {
            let restart = match section.number_start {
                Some(start) => (self.sections.len(), start),
                None => self.sections.last().map_or((0, 1), |s| s.restart),
            };
            self.sections.push(SectionStart {
                paragraph,
                format: section.number_format,
                restart,
                shared: matches!(
                    section.start,
                    SectionBreak::Continuous | SectionBreak::NextColumn
                ),
            });
        } else if self.sections.is_empty() {
            self.sections.push(SectionStart {
                paragraph,
                format: NumberFormat::Decimal,
                restart: (0, 1),
                shared: false,
            });
        }
        self.locations.insert(paragraph, self.sections.len() - 1);
    }

    /// A table in front of the first body paragraph already has the section of that paragraph.
    pub(super) fn record_cell(&mut self, paragraph: ObjectId) {
        let section = self.sections.len().saturating_sub(1);
        self.locations.insert(paragraph, section);
    }

    fn first_page(
        &self,
        pages: &Layout<'_>,
        field: FieldId,
        section: usize,
    ) -> Result<u32, ReferenceError> {
        if section == 0 {
            Ok(1)
        } else {
            pages.physical(field, self.sections[section].paragraph)
        }
    }

    pub(super) fn page_label(
        &self,
        pages: &Layout<'_>,
        field: FieldId,
        paragraph: ObjectId,
        byte: usize,
        format: Option<NumberFormat>,
    ) -> Result<String, ReferenceError> {
        let physical = pages.at(field, paragraph, byte)?;
        let current = self.locations[&paragraph];
        let section = &self.sections[current];
        let (restart, start) = section.restart;
        let origin = self.first_page(pages, field, restart)?;
        let first = self.first_page(pages, field, current)?;
        if physical < first || first < origin {
            return Err(ReferenceError::InvalidPage { field, paragraph });
        }
        Ok(displayed(
            format.unwrap_or(section.format),
            start,
            origin,
            physical,
        )?)
    }

    pub(super) fn page_count(
        &self,
        pages: &Layout<'_>,
        field: FieldId,
        in_section: bool,
        format: Option<NumberFormat>,
    ) -> Result<String, ReferenceError> {
        let paragraph = field.paragraph;
        let current = self.locations[&paragraph];
        let count = if in_section {
            let first = self.first_page(pages, field, current)?;
            let last = if let Some(next) = self.sections.get(current + 1) {
                let page = pages.physical(field, next.paragraph)?;
                let shared = match pages.output {
                    Some(output) => output[page as usize - 1].section != Some(next.paragraph),
                    None => next.shared,
                };
                if shared { page } else { page - 1 }
            } else {
                pages.pages.total
            };
            if last < first {
                return Err(ReferenceError::InvalidPage { field, paragraph });
            }
            last - first + 1
        } else {
            pages.pages.total
        };
        if count == 0 {
            return Err(ReferenceError::InvalidPage { field, paragraph });
        }
        Ok(number(
            format.unwrap_or(self.sections[current].format),
            count,
        )?)
    }
}
