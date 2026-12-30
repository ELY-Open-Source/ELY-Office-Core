use std::collections::BTreeMap;

use eoc_model::{NumberFormat, ObjectId, Section, SectionBreak};

use super::{FieldId, ReferenceError, ReferenceIndex};
use crate::{lists::number, pages::displayed};

#[derive(Clone, Copy, Debug)]
pub struct FieldPages<'a> {
    pub total: u32,
    /// One-based physical page of each paragraph, including the opening paragraphs of sections.
    pub pages: &'a BTreeMap<ObjectId, u32>,
}

impl FieldPages<'_> {
    pub(super) fn physical(
        &self,
        field: FieldId,
        paragraph: ObjectId,
    ) -> Result<u32, ReferenceError> {
        let &page = self
            .pages
            .get(&paragraph)
            .ok_or(ReferenceError::MissingPage { field, paragraph })?;
        if page == 0 || page > self.total {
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

    fn first_page(
        &self,
        pages: &FieldPages<'_>,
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
        pages: &FieldPages<'_>,
        field: FieldId,
        paragraph: ObjectId,
    ) -> Result<String, ReferenceError> {
        let physical = pages.physical(field, paragraph)?;
        let current = self.locations[&paragraph];
        let section = &self.sections[current];
        let (restart, start) = section.restart;
        let origin = self.first_page(pages, field, restart)?;
        let first = self.first_page(pages, field, current)?;
        if physical < first || first < origin {
            return Err(ReferenceError::InvalidPage { field, paragraph });
        }
        Ok(displayed(section.format, start, origin, physical)?)
    }

    pub(super) fn page_count(
        &self,
        pages: &FieldPages<'_>,
        field: FieldId,
        in_section: bool,
    ) -> Result<String, ReferenceError> {
        let paragraph = field.paragraph;
        let current = self.locations[&paragraph];
        let count = if in_section {
            let first = self.first_page(pages, field, current)?;
            let last = if let Some(next) = self.sections.get(current + 1) {
                let page = pages.physical(field, next.paragraph)?;
                if next.shared { page } else { page - 1 }
            } else {
                pages.total
            };
            if last < first {
                return Err(ReferenceError::InvalidPage { field, paragraph });
            }
            last - first + 1
        } else {
            pages.total
        };
        if count == 0 {
            return Err(ReferenceError::InvalidPage { field, paragraph });
        }
        Ok(number(self.sections[current].format, count)?)
    }
}
