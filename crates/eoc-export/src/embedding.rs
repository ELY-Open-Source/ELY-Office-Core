//! Replacement of fonts whose license forbids embedding, before the pages are laid out.
use std::collections::{BTreeMap, BTreeSet};

use eoc_doc::{OutputPage, PaginationError, PrintOptions, paginate_for_print};
use eoc_model::{SlideId, Snapshot};
use eoc_render::RenderError;
use eoc_text::{Cluster, FontId, Fonts, LayoutError, LineBox};

use crate::image::PageError;
use crate::pdf::{PdfError, permitted_face};
use crate::sheet::{SheetOptions, SheetOutput, SheetPages};
use crate::{DocumentOutput, OutputError, PageSelection, show};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacedFont {
    pub font: FontId,
    pub names: Vec<String>,
    /// One-based physical pages of the original layout that used this font.
    pub pages: Vec<u32>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EmbeddingReport {
    pub replaced: Vec<ReplacedFont>,
    pub original_pages: u32,
    pub pages: u32,
    /// Pages whose lines break or sit differently, compared by physical page number.
    pub changed: Vec<u32>,
}

/// Line starts, ends and positions without the glyphs that always differ between fonts.
type Lines = Vec<([usize; 2], i64, i64)>;
type Usage = BTreeMap<FontId, BTreeSet<u32>>;

fn used(usage: &mut Usage, clusters: &[Cluster], page: u32) {
    for cluster in clusters.iter().filter(|c| !c.glyphs.is_empty()) {
        usage.entry(cluster.font).or_default().insert(page);
    }
}

fn place(line: &LineBox, x: i64, y: i64) -> ([usize; 2], i64, i64) {
    ([line.bytes.start, line.bytes.end], x, y)
}

fn denied(fonts: &Fonts, usage: &Usage) -> Result<Vec<FontId>, LayoutError> {
    let mut found = Vec::new();
    for &id in usage.keys() {
        match permitted_face(fonts, id) {
            Ok(_) => {}
            Err(PdfError::EmbeddingDenied(id)) => found.push(id),
            Err(PdfError::Font { source, .. }) => return Err(source),
            Err(_) => return Err(LayoutError::InvalidFont),
        }
    }
    Ok(found)
}

#[derive(Default)]
struct Rounds {
    report: EmbeddingReport,
    original: Option<Vec<Lines>>,
}

impl Rounds {
    /// Returns whether another layout is needed.
    fn next(
        &mut self,
        fonts: &mut Fonts,
        usage: &Usage,
        pages: Vec<Lines>,
    ) -> Result<bool, LayoutError> {
        let count = u32::try_from(pages.len()).map_err(|_| LayoutError::ResourceLimit)?;
        self.report.pages = count;
        let denied = denied(fonts, usage)?;
        for &id in &denied {
            self.report.replaced.push(ReplacedFont {
                font: id,
                names: fonts.info(id)?.names.clone(),
                pages: usage[&id].iter().copied().collect(),
            });
            fonts.remove(id);
        }
        let Some(original) = &self.original else {
            self.report.original_pages = count;
            self.original = Some(pages);
            return Ok(!denied.is_empty());
        };
        if denied.is_empty() {
            let last = original.len().max(pages.len());
            self.report.changed = (0..last)
                .filter(|&i| original.get(i) != pages.get(i))
                .map(|i| i as u32 + 1)
                .collect();
        }
        Ok(!denied.is_empty())
    }
}

fn document_usage(pages: &[OutputPage]) -> (Usage, Vec<Lines>) {
    let mut usage = Usage::new();
    let mut lines = Vec::new();
    for page in pages {
        for item in &page.lines {
            used(&mut usage, &item.line.clusters, page.physical);
        }
        for item in &page.equations {
            // The visitor only reports faces, so it never stops early.
            let _: Result<(), std::convert::Infallible> = item.layout.try_for_each_path(|ink| {
                if let Some((font, _)) = ink.glyph {
                    usage.entry(font).or_default().insert(page.physical);
                }
                Ok(())
            });
        }
        lines.push(
            page.lines
                .iter()
                .map(|item| place(&item.line, item.x, item.baseline))
                .collect(),
        );
    }
    (usage, lines)
}

impl<'a> DocumentOutput<'a> {
    /// Removes fonts that forbid embedding from the collection and lays the pages out again.
    /// Preview, print and PDF then share the replaced layout. An empty report means no change.
    pub fn with_embeddable_fonts(
        snapshot: &Snapshot,
        fonts: &'a mut Fonts,
        options: &PrintOptions,
    ) -> Result<(Self, EmbeddingReport), OutputError> {
        let mut rounds = Rounds::default();
        loop {
            let (printed, pages) =
                paginate_for_print(snapshot, fonts, options).map_err(OutputError::Pagination)?;
            let (usage, lines) = document_usage(&pages);
            let again = rounds
                .next(fonts, &usage, lines)
                .map_err(|error| OutputError::Pagination(PaginationError::Layout(error)))?;
            if !again {
                let output = Self::from_pages(printed, fonts, options, pages)?;
                return Ok((output, rounds.report));
            }
        }
    }
}

impl<'a> show::Output<'a> {
    /// Slide counterpart of [`DocumentOutput::with_embeddable_fonts`].
    pub fn with_embeddable_fonts(
        snapshot: &'a Snapshot,
        slides: &[SlideId],
        fonts: &'a mut Fonts,
        options: &show::Options,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(Self, EmbeddingReport), show::Error> {
        let mut rounds = Rounds::default();
        loop {
            let (usage, lines) = {
                let output =
                    show::Output::new_until(snapshot, slides, &mut *fonts, options, cancelled)?;
                let mut usage = Usage::new();
                let mut lines = Vec::new();
                for (index, page) in output.pages().iter().enumerate() {
                    let physical = u32::try_from(index + 1).map_err(|_| show::Error::Limit)?;
                    let mut placed = Lines::new();
                    output.visit_lines(page, &mut |line, x, y| {
                        used(&mut usage, &line.clusters, physical);
                        placed.push(place(line, x, y));
                    });
                    lines.push(placed);
                }
                (usage, lines)
            };
            if !rounds.next(fonts, &usage, lines)? {
                break;
            }
        }
        let output = Self::new_until(snapshot, slides, fonts, options, cancelled)?;
        Ok((output, rounds.report))
    }
}

impl<'a> SheetPages<'a> {
    /// Worksheet counterpart of [`DocumentOutput::with_embeddable_fonts`] for the selected pages.
    pub fn with_embeddable_fonts(
        outputs: &[SheetOutput],
        fonts: &'a mut Fonts,
        options: &SheetOptions,
        selection: &PageSelection,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<(Self, EmbeddingReport), PageError> {
        let mut rounds = Rounds::default();
        loop {
            let (usage, lines) = {
                let output = SheetPages::new(outputs, &mut *fonts, options, selection, cancelled)?;
                let mut usage = Usage::new();
                let mut lines = Vec::new();
                for page in output.pages() {
                    let mut placed = Lines::new();
                    for ([x, y], line) in page.texts.iter().flat_map(|text| &text.lines) {
                        used(&mut usage, &line.clusters, page.physical);
                        placed.push(place(line, *x, *y));
                    }
                    lines.push(placed);
                }
                (usage, lines)
            };
            let again = rounds
                .next(fonts, &usage, lines)
                .map_err(|error| PageError::from(RenderError::from(error)))?;
            if !again {
                break;
            }
        }
        let output = Self::new(outputs, fonts, options, selection, cancelled)?;
        let mut report = rounds.report;
        for page in &mut report.changed {
            *page = output.pages()[*page as usize - 1].physical;
        }
        Ok((output, report))
    }
}
