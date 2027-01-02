#![forbid(unsafe_code)]

pub mod batch;
mod embedding;
pub mod image;
mod pdf;
pub mod print;
mod range;
pub mod screen;
pub mod sheet;
pub mod show;
mod structure;
pub mod text;

use std::collections::BTreeSet;
use std::num::NonZeroU64;
use std::ops::RangeInclusive;

pub use embedding::{DocumentPdf, EmbeddingReport, NamedFont, ReplacedFont};
use eoc_doc::{
    FieldError, OutputPage, PaginationError, PrintOptions, ReviewView, Statistics,
    paginate_for_print, statistics,
};
use eoc_model::{Diagnostic, DiagnosticKind, ModelError, Snapshot, UnreadContent, UnreadPlace};
use eoc_text::Fonts;
pub use pdf::{PdfError, PdfFile, PdfOptions, PdfPictures, PdfProperties, PdfReport, PdfTime};

#[derive(Debug)]
pub enum OutputError {
    Pagination(PaginationError),
    BodyOverflow {
        physical: u32,
        first: eoc_doc::BodyOverflow,
        /// Every cut on the selected pages comes from the document, not only this first one.
        by_source: bool,
    },
    /// Text or tables of these pages, or before them, that the document model cannot hold.
    Unread(Vec<UnreadContent>),
    InvalidRange,
    /// Editable copies hold final text, so page breaks must be measured without markup.
    ReviewMarkup,
    EmptySelection,
    Limit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PageParity {
    #[default]
    All,
    Odd,
    Even,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PageSelection {
    /// One-based physical pages. No ranges selects the whole document.
    pub ranges: Vec<RangeInclusive<u32>>,
    pub parity: PageParity,
    pub allow_clipping: bool,
    /// Continue without text that could not be read. It stays listed in `PrintJob::unread`.
    pub allow_omissions: bool,
}

impl PageSelection {
    fn indices(
        &self,
        physical: impl ExactSizeIterator<Item = u32>,
    ) -> Result<Vec<usize>, OutputError> {
        let total = u32::try_from(physical.len()).map_err(|_| OutputError::Limit)?;
        let mut ranges = self.ranges.clone();
        if ranges
            .iter()
            .any(|r| *r.start() == 0 || r.is_empty() || *r.end() > total)
        {
            return Err(OutputError::InvalidRange);
        }
        ranges.sort_unstable_by_key(|range| *range.start());
        let mut remaining = ranges.as_slice();
        let mut pages = Vec::new();
        for (index, n) in physical.enumerate() {
            while remaining.first().is_some_and(|r| *r.end() < n) {
                remaining = &remaining[1..];
            }
            if !ranges.is_empty() && !remaining.first().is_some_and(|r| r.contains(&n)) {
                continue;
            }
            if match self.parity {
                PageParity::All => true,
                PageParity::Odd => !n.is_multiple_of(2),
                PageParity::Even => n.is_multiple_of(2),
            } {
                pages.push(index);
            }
        }
        if pages.is_empty() {
            return Err(OutputError::EmptySelection);
        }
        Ok(pages)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PaginationMetrics {
    Document,
    Printer {
        version: NonZeroU64,
        /// Physical pages with incomplete host metrics. These clusters use document metrics.
        substituted: Vec<u32>,
    },
    MissingPrinter,
}

pub struct DocumentOutput<'a> {
    metrics: PaginationMetrics,
    snapshot: Snapshot,
    fonts: &'a Fonts,
    review: ReviewView,
    pages: Vec<OutputPage>,
}

impl<'a> DocumentOutput<'a> {
    pub fn new(
        snapshot: &Snapshot,
        fonts: &'a mut Fonts,
        options: &PrintOptions,
    ) -> Result<Self, OutputError> {
        let (snapshot, pages) = paginate_for_print(snapshot, fonts, options)
            .inspect_err(|code| {
                let revision = snapshot.version().revision;
                match code {
                    PaginationError::Field(FieldError::MissingReference { section, .. }) => {
                        eprintln!("stage=paginate revision={revision} code=MissingReference section={section:?}")
                    }
                    PaginationError::Reference(eoc_doc::ReferenceError::MissingBookmark{field,..}) => {
                        eprintln!("stage=paginate revision={revision} code=MissingBookmark field={field:?}")
                    }
                    PaginationError::Reference(eoc_doc::ReferenceError::DuplicateBookmark{first,duplicate,..}) => {
                        eprintln!("stage=paginate revision={revision} code=DuplicateBookmark first={first:?} duplicate={duplicate:?}")
                    }
                    PaginationError::MissingGlyph { object, physical, bytes, .. } => {
                        eprintln!("stage=paginate revision={revision} code=MissingGlyph object={object:?} physical={physical} bytes={bytes:?}")
                    }
                    _ => eprintln!("stage=paginate revision={revision} code={code:?}"),
                }
            })
            .map_err(OutputError::Pagination)?;
        Self::from_pages(snapshot, fonts, options, pages)
    }

    pub fn from_pagination(
        layout: &eoc_doc::Pagination,
        snapshot: &Snapshot,
        fonts: &'a Fonts,
        options: &PrintOptions,
    ) -> Result<Self, OutputError> {
        if options.update_fields {
            return Err(OutputError::Pagination(PaginationError::StaleLayout));
        }
        let pages = layout
            .complete(snapshot, fonts, options)
            .map_err(OutputError::Pagination)?;
        let shown = layout.shown(snapshot).map_err(OutputError::Pagination)?;
        Self::from_pages(shown.snapshot.clone(), fonts, options, pages.to_vec())
    }

    fn from_pages(
        snapshot: Snapshot,
        fonts: &'a Fonts,
        options: &PrintOptions,
        pages: Vec<OutputPage>,
    ) -> Result<Self, OutputError> {
        if pages.is_empty() {
            return Err(OutputError::EmptySelection);
        }
        u32::try_from(pages.len()).map_err(|_| OutputError::Limit)?;
        let metrics = if !snapshot
            .model()
            .word_settings()
            .enabled("usePrinterMetrics")
        {
            PaginationMetrics::Document
        } else if let Some(printer) = &options.printer {
            let substituted: Vec<_> = pages
                .iter()
                .filter(|page| {
                    !page.marker_printer_fallbacks.is_empty()
                        || page.lines.iter().any(|item| {
                            item.line
                                .clusters
                                .iter()
                                .chain(item.line.ruby.iter().flat_map(|ruby| &ruby.clusters))
                                .any(|c| c.printer_fallback)
                        })
                })
                .map(|page| page.physical)
                .collect();
            let version = printer.version();
            if !substituted.is_empty() {
                eprintln!(
                    "stage=paginate revision={} printer={version} document_metric_pages={}",
                    snapshot.version().revision,
                    substituted.len()
                );
            }
            PaginationMetrics::Printer {
                version,
                substituted,
            }
        } else {
            eprintln!(
                "stage=paginate revision={} printer=missing metrics=document",
                snapshot.version().revision
            );
            PaginationMetrics::MissingPrinter
        };
        Ok(Self {
            metrics,
            snapshot,
            fonts,
            review: options.review_view(),
            pages,
        })
    }

    pub fn metrics(&self) -> &PaginationMetrics {
        &self.metrics
    }

    pub fn statistics(&self) -> Result<Statistics, ModelError> {
        statistics(&self.snapshot, self.review, Some(self.pages.len() as u32))
    }

    pub fn preview(&self) -> &[OutputPage] {
        &self.pages
    }

    pub fn select(&self, selection: &PageSelection) -> Result<PrintJob<'_>, OutputError> {
        let mut pages = Vec::new();
        for index in selection.indices(self.pages.iter().map(|page| page.physical))? {
            let page = &self.pages[index];
            pages.push(page);
        }
        let cut = || {
            pages
                .iter()
                .flat_map(|page| page.overflow.iter().map(|o| (page.physical, o)))
        };
        if let Some((n, first)) = cut().next().filter(|_| !selection.allow_clipping) {
            eprintln!(
                "stage=output revision={} physical={n} code=BodyOverflow object={:?} cause={:?} bytes={:?}",
                self.snapshot.version().revision,
                first.object,
                first.cause,
                first.bytes
            );
            return Err(OutputError::BodyOverflow {
                physical: n,
                first: first.clone(),
                by_source: cut().all(|(_, text)| text.cut_by() == eoc_doc::CutBy::Source),
            });
        }
        let unread = self.unread(&pages);
        // An object that cannot be drawn leaves a marked box, so nothing goes missing without a trace.
        let mut lost = unread.clone();
        lost.retain(|item| !item.kind.is_object());
        if let Some(first) = lost.first().filter(|_| !selection.allow_omissions) {
            eprintln!(
                "stage=output revision={} code=Unread count={} first={first:?}",
                self.snapshot.version().revision,
                lost.len(),
            );
            return Err(OutputError::Unread(lost));
        }
        Ok(PrintJob {
            snapshot: &self.snapshot,
            fonts: self.fonts,
            pages,
            unread,
            marks: false,
        })
    }

    // Body content moves everything after it, so pages behind it are not certain either.
    fn unread(&self, selected: &[&OutputPage]) -> Vec<UnreadContent> {
        let items = self.snapshot.model().unread();
        let Some(last) = selected.last().filter(|_| !items.is_empty()) else {
            return Vec::new();
        };
        let on = |page: &OutputPage, index| page.unread.iter().any(|mark| mark.index == index);
        items
            .iter()
            .enumerate()
            .filter(|&(index, item)| match item.place {
                UnreadPlace::Running { .. } => selected.iter().any(|page| on(page, index)),
                UnreadPlace::After(_) | UnreadPlace::Inside(_) => self
                    .pages
                    .iter()
                    .find(|page| on(page, index))
                    .is_none_or(|page| page.physical <= last.physical),
            })
            .map(|(_, item)| item.clone())
            .collect()
    }
}

/// A grey box with a darker edge for each mark, inside the page.
pub(crate) fn placeholders(
    snapshot: &Snapshot,
    page: &OutputPage,
    all: bool,
) -> Vec<eoc_doc::PrintedRect> {
    let items = snapshot.model().unread();
    let mut out = Vec::new();
    for mark in &page.unread {
        if !all && !items.get(mark.index).is_some_and(|i| i.kind.is_object()) {
            continue;
        }
        let (left, right) = (mark.bounds.left.max(0), mark.bounds.right.min(page.width));
        let (top, bottom) = (mark.bounds.top.max(0), mark.bounds.bottom.min(page.height));
        let (width, height) = (right - left, bottom - top);
        if width <= 0 || height <= 0 {
            continue;
        }
        let edge = eoc_model::EMU_PER_PT.min(width).min(height);
        let mut add = |x, y, width, height, color| {
            out.push(eoc_doc::PrintedRect {
                x,
                y,
                width,
                height,
                color,
            });
        };
        add(left, top, width, height, [238; 3]);
        add(left, top, width, edge, [128; 3]);
        add(left, bottom - edge, width, edge, [128; 3]);
        add(left, top, edge, height, [128; 3]);
        add(right - edge, top, edge, height, [128; 3]);
    }
    out
}

pub struct PrintJob<'a> {
    snapshot: &'a Snapshot,
    fonts: &'a Fonts,
    pages: Vec<&'a OutputPage>,
    unread: Vec<UnreadContent>,
    /// Mark the places of missing text as well, as views do. Missing objects always have a box.
    marks: bool,
}

impl PrintJob<'_> {
    pub fn snapshot(&self) -> &Snapshot {
        self.snapshot
    }

    pub fn fonts(&self) -> &Fonts {
        self.fonts
    }

    pub fn pages(&self) -> &[&OutputPage] {
        &self.pages
    }

    /// Text that a cell, a line or the paper cuts off, with the page it belongs to.
    pub fn clipped(&self) -> impl Iterator<Item = (u32, &eoc_doc::BodyOverflow)> {
        let pages = self.pages.iter();
        pages.flat_map(|page| page.overflow.iter().map(|item| (page.physical, item)))
    }

    /// Objects shown as a marked box only, and text left out after the caller allowed it.
    pub fn unread(&self) -> &[UnreadContent] {
        &self.unread
    }

    /// What these pages show without some settings of the file. Settings of text are listed for the
    /// text on these pages and for headers, footers and notes, all other layout for every selection.
    pub fn unfinished(&self) -> Vec<Diagnostic> {
        let lines = self.pages.iter().flat_map(|page| page.lines.iter());
        let printed: BTreeSet<_> = lines.map(|line| line.object).collect();
        let on = |issue: &&Diagnostic| {
            let object = issue.location.object();
            issue.kind == DiagnosticKind::UnknownLayoutOption
                && (issue.setting.is_none() || object.is_none_or(|id| printed.contains(&id)))
        };
        let model = self.snapshot.model();
        model.diagnostics().filter(on).cloned().collect()
    }

    pub fn pdf(&self, cancelled: &mut dyn FnMut() -> bool) -> Result<Vec<u8>, PdfError> {
        Ok(self.pdf_with(&PdfOptions::default(), cancelled)?.bytes)
    }

    /// The report lists what is still missing for assistive technology. A font that forbids embedding
    /// refuses the file. `DocumentPdf` and `with_embeddable_fonts` replace it.
    pub fn pdf_with(
        &self,
        options: &PdfOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<PdfFile, PdfError> {
        let (uses, result) = self.encoded(options, cancelled);
        result.inspect_err(|code| {
            eprintln!(
                "stage=pdf revision={} pages={} fonts={:?} code={code:?}",
                self.snapshot.version().revision,
                self.pages.len(),
                embedding::names(self.fonts, &uses),
            );
        })
    }

    pub(crate) fn encoded(
        &self,
        options: &PdfOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> (pdf::FontUses, Result<PdfFile, PdfError>) {
        pdf::tracked(|uses| {
            pdf::encode(
                self.snapshot,
                self.fonts,
                &self.pages,
                options,
                uses,
                cancelled,
            )
        })
    }
}
