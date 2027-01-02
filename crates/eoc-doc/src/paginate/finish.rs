//! Running text, column alignment and review marks, redone only for pages they can change on.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::{ObjectId, Section};
use eoc_text::{FontId, Fonts};

use super::edging::Numbers;
use super::{OutputPage, Pager, PaginationError, PrintedUnread, Result};
use crate::PageText;

/// What a finished page was made from. Equal inputs give an equal page.
struct Source {
    body: OutputPage,
    text: Option<PageText>,
    paper: Option<Arc<Section>>,
    /// Places of unread content in the header and footer.
    running: Vec<PrintedUnread>,
    numbers: Numbers,
    cost: usize,
    fonts: Arc<[FontId]>,
}

#[derive(Default)]
pub(super) struct Finished {
    sources: Vec<Source>,
    pages: Vec<OutputPage>,
}

pub(super) fn used_fonts(page: &OutputPage) -> BTreeSet<FontId> {
    let mut used = BTreeSet::new();
    let mut last = None;
    for cluster in page.lines.iter().flat_map(|line| &line.line.clusters) {
        if last != Some(cluster.font) {
            last = Some(cluster.font);
            used.insert(cluster.font);
        }
    }
    used
}

impl Finished {
    pub(super) fn truncate(&mut self, count: usize) {
        self.sources.truncate(count);
        self.pages.truncate(count);
    }

    /// Every font drawn on the first `count` pages can still be read.
    pub(super) fn check_fonts(&self, count: usize, fonts: &Fonts) -> Result<()> {
        let used: BTreeSet<_> = self
            .sources
            .iter()
            .take(count)
            .flat_map(|source| source.fonts.iter())
            .collect();
        for &font in used {
            fonts.bytes(font)?;
        }
        Ok(())
    }
}

impl Pager<'_> {
    fn paper(&self, owner: Option<ObjectId>) -> Result<Option<Section>> {
        let Some(owner) = owner else { return Ok(None) };
        let section = self.model.paragraph_properties(owner)?.section.as_deref();
        Ok(Some(section.cloned().unwrap_or_default()))
    }

    fn mark(&mut self, kept: &[bool], costs: &mut [usize]) -> Result<()> {
        self.align_columns()?;
        self.order_images()?;
        self.review_output(kept, costs)
    }

    /// Turn the laid out pages into output pages, taking unchanged ones from `finished`.
    /// Returns how many had to be made.
    /// The caller has checked that fonts, options and document settings are the same.
    pub(super) fn finish(&mut self, finished: &mut Finished) -> Result<usize> {
        if self.comments {
            // Balloons can continue on added pages, which count in the running text.
            let count = self.pages.len();
            self.mark(&vec![false; count], &mut vec![0; count])?;
        }
        let texts = self.running_texts()?;
        let running = self.unread_running(&texts)?;
        let numbers = self.count_lines()?;
        let count = self.pages.len();
        let mut papers: Vec<Option<Arc<Section>>> = Vec::with_capacity(count);
        for index in 0..count {
            let owner = self.pages[index].section;
            let paper = if index > 0 && self.pages[index - 1].section == owner {
                papers[index - 1].clone()
            } else {
                self.paper(owner)?.map(|section| {
                    let known = finished.sources.get(index).and_then(|s| s.paper.as_ref());
                    match known.filter(|known| ***known == section) {
                        Some(known) => known.clone(),
                        None => Arc::new(section),
                    }
                })
            };
            papers.push(paper);
        }
        let mut kept = vec![false; count];
        if !self.comments {
            for (index, source) in finished.sources.iter().enumerate().take(count) {
                let text = match texts.get(index) {
                    Some(Some(Ok(text))) => Some(text),
                    Some(None) => None,
                    Some(Some(Err(_))) | None => break,
                };
                kept[index] = source.text.as_ref() == text
                    && source.paper == papers[index]
                    && source.running == running[index]
                    && source.numbers == numbers[index]
                    // The order of pictures and the shift of columns also depend on other state.
                    && self.pages[index].images.len() < 2
                    && source.body == self.pages[index];
            }
            for column in &self.closed {
                kept[column.page] = false;
            }
        }
        let references = Arc::new(if self.model.has_running_stories() {
            self.references()?
        } else {
            BTreeMap::new()
        });
        let bodies = self.pages.clone();
        let mut costs = vec![0; count];
        if !self.comments {
            self.mark(&kept, &mut costs)?;
        }
        let mut sources = Vec::with_capacity(count);
        for ((((index, body), paper), running), numbers) in (bodies.into_iter().enumerate())
            .zip(papers)
            .zip(running)
            .zip(numbers)
        {
            if kept[index] {
                self.charge(finished.sources[index].cost)?;
                self.pages[index] = finished.pages[index].clone();
                sources.push(None);
                continue;
            }
            let text = texts
                .get(index)
                .ok_or(PaginationError::InvalidGeometry)?
                .clone()
                .transpose()?;
            let before = self.budget;
            if let Some(text) = &text {
                self.running_text(index, text.clone(), &references)?;
                self.print_numbers(index, &numbers)?;
            }
            for mark in &running {
                self.mark_unread(index, mark.index, mark.bounds)?;
            }
            let page = &mut self.pages[index];
            if !page.marker_printer_fallbacks.is_empty() {
                page.marker_printer_fallbacks.sort_unstable();
                page.marker_printer_fallbacks.dedup();
            }
            sources.push(Some(Source {
                body,
                text,
                paper,
                running,
                numbers,
                cost: costs[index] + (before - self.budget),
                fonts: used_fonts(&self.pages[index]).into_iter().collect(),
            }));
        }
        for (index, source) in sources.into_iter().enumerate() {
            let Some(source) = source else { continue };
            let page = self.pages[index].clone();
            if index < finished.sources.len() {
                finished.sources[index] = source;
                finished.pages[index] = page;
            } else {
                finished.sources.push(source);
                finished.pages.push(page);
            }
        }
        Ok(kept.iter().filter(|kept| !**kept).count())
    }
}
