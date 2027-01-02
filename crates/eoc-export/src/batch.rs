//! Output of many files. Each item succeeds, fails or stops on its own.
use std::collections::BTreeSet;
use std::io::{self, Write};
use std::ops::Range;

use eoc_doc::{OutputPage, Pagination, PrintOptions};
use eoc_model::{
    CellAddress, Diagnostic, Location, Model, Object, ObjectId, SheetVisibility, SlideId, Snapshot,
    Version,
};
use eoc_table::eval::Context;
use eoc_table::format::Locale;
use eoc_table::grid::ColumnMetrics;
use eoc_table::print::Ruler;
use eoc_table::rules::SkippedRule;
use eoc_text::{FontIssue, FontIssueKind, Fonts};

use crate::embedding::{Failure, Rounds, Trace, embed};
use crate::image::{Format, ImageOptions, PageError, PageInfo, PageSet};
use crate::print::{PrintPlan, Ticket};
use crate::sheet::{SheetError, SheetOptions, SheetOutput, SheetPages, WaitingCells};
use crate::{
    DocumentOutput, EmbeddingReport, PageSelection, PaginationMetrics, PdfFile, PdfOptions, show,
};

/// Pages laid out between two cancellation checks.
const PAGE_STEP: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Document,
    /// One-based physical page.
    Page(u32),
    Side {
        sheet: u64,
        back: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct File {
    pub item: usize,
    pub part: Part,
}

/// Host storage. Files of an item stay unpublished until `commit` accepts all of them.
pub trait Sink {
    type Stream: Write;
    type Error;

    fn open(&mut self, file: File) -> Result<Self::Stream, Self::Error>;

    /// The file is complete. Flush it, but keep it unpublished.
    fn close(&mut self, stream: Self::Stream) -> Result<(), Self::Error>;

    /// Publish every closed file of the item. An error leaves the outcome to the sink.
    fn commit(&mut self, item: usize) -> Result<(), Self::Error>;

    /// Remove every file of the item. Its open stream has already been dropped.
    fn discard(&mut self, item: usize) -> Result<(), Self::Error>;
}

pub enum Content {
    Document {
        options: PrintOptions,
    },
    Workbook {
        /// Empty selects every visible worksheet in tab order.
        sheets: Vec<ObjectId>,
        locale: Locale,
        context: Context,
        page_limit: usize,
        options: SheetOptions,
    },
    Slides {
        slides: Vec<SlideId>,
        options: show::Options,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Pdf(PdfOptions),
    Images {
        options: ImageOptions,
        format: Format,
    },
    /// One image for each sheet side of the ticket.
    Print {
        ticket: Ticket,
        dpi: u32,
        format: Format,
    },
}

pub struct Item {
    pub snapshot: Snapshot,
    pub fonts: Fonts,
    pub content: Content,
    pub selection: PageSelection,
    pub target: Target,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Loading,
    Layout {
        pages: u32,
    },
    Encoding,
    /// Finished files of a known total.
    Files {
        done: u64,
        total: u64,
    },
    Committing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub item: usize,
    pub items: usize,
    pub stage: Stage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Continue,
    CancelItem,
    CancelAll,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Notice {
    Metrics(PaginationMetrics),
    /// The device cannot mark part of this side's page.
    ClippedSide {
        sheet: u64,
        back: bool,
    },
    TruncatedCell {
        physical: u32,
        cell: CellAddress,
    },
    Omitted(Location),
    /// Text of a document that a cell, a line or the paper cuts off on this page.
    Clipped {
        physical: u32,
        text: eoc_doc::BodyOverflow,
    },
    /// The cells of this conditional format are shown without it.
    SkippedRule(SkippedRule),
    /// Formulas without a confirmed result, shown with their last value or empty.
    WaitingCells(WaitingCells),
    CellFont(CellAddress, FontIssue),
    SlideFont(FontIssue),
    ChartFont {
        /// The chart on a slide, or the cells below it on a worksheet.
        place: Location,
        /// Name of the drawing on a worksheet, title of the chart on a slide.
        chart: String,
        label: String,
        /// UTF-8 range in the label.
        issue: FontIssue,
    },
    /// The document states this font for its text as a whole, as every new one does, and it is not installed.
    /// It is named once and has no place: nothing in the file is wrong.
    DefaultFont(FontIssue),
    DocumentFont {
        physical: u32,
        object: ObjectId,
        /// UTF-8 range in the stored paragraph. None for generated text such as list labels.
        bytes: Option<Range<usize>>,
        issue: FontIssue,
    },
    /// A link of this object leads outside the output.
    OmittedLink(ObjectId),
    /// Shown without some settings of the file, such as an effect that cannot be played or a mark
    /// at letters that is not drawn.
    Unfinished(Diagnostic),
    /// Text of this object leaves its box or its slide.
    OverflowingText(ObjectId),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Receipt {
    pub version: Version,
    /// Selected one-based physical pages.
    pub pages: Vec<u32>,
    pub files: u64,
    pub bytes: u64,
    pub notices: Vec<Notice>,
    /// Fonts replaced because they may not go into a PDF.
    pub embedding: EmbeddingReport,
}

#[derive(Debug)]
pub enum Cause<E, X> {
    Load(E),
    Output(PageError),
    Sink(X),
    /// The sink alone knows whether the files were published.
    Commit(X),
}

#[derive(Debug)]
pub enum Outcome<E, X> {
    Written(Receipt),
    /// A cleanup error means unfinished files may remain in the sink.
    Failed {
        cause: Cause<E, X>,
        cleanup: Option<X>,
    },
    Cancelled {
        cleanup: Option<X>,
    },
}

enum Fault<X> {
    Output(PageError),
    Sink(X),
}

impl<X, T: Into<PageError>> From<T> for Fault<X> {
    fn from(error: T) -> Self {
        Self::Output(error.into())
    }
}

impl<X> Failure for Fault<X> {
    fn page(&self) -> Option<&PageError> {
        match self {
            Self::Output(error) => Some(error),
            Self::Sink(_) => None,
        }
    }
}

enum Written {
    /// Encoded, but not yet handed to the sink.
    Pdf(PdfFile),
    Files,
}

struct Monitor<'a> {
    poll: &'a mut dyn FnMut(Progress) -> Signal,
    progress: Progress,
    signal: Signal,
}

impl Monitor<'_> {
    fn stopped(&mut self) -> bool {
        if self.signal == Signal::Continue {
            self.signal = (self.poll)(self.progress);
        }
        self.signal != Signal::Continue
    }

    fn enter(&mut self, stage: Stage) -> Result<(), PageError> {
        self.progress.stage = stage;
        if self.stopped() {
            Err(PageError::Cancelled)
        } else {
            Ok(())
        }
    }
}

struct Counter<'a, W> {
    out: &'a mut W,
    bytes: u64,
}

impl<W: Write> Write for Counter<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let count = self.out.write(data)?;
        self.bytes += count as u64;
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

struct Job<'a, 'b, S> {
    item: usize,
    sink: &'a mut S,
    monitor: &'a mut Monitor<'b>,
    receipt: Receipt,
}

/// Load, lay out and write one item at a time. The result has one outcome for each item, in order.
pub fn run<S: Sink, E>(
    items: usize,
    mut load: impl FnMut(usize) -> Result<Item, E>,
    sink: &mut S,
    poll: &mut dyn FnMut(Progress) -> Signal,
) -> Vec<Outcome<E, S::Error>> {
    let mut monitor = Monitor {
        poll,
        progress: Progress {
            item: 0,
            items,
            stage: Stage::Loading,
        },
        signal: Signal::Continue,
    };
    let mut outcomes = Vec::with_capacity(items);
    for index in 0..items {
        if monitor.signal != Signal::CancelAll {
            monitor.signal = Signal::Continue;
            monitor.progress.item = index;
        }
        let outcome = one(index, &mut load, sink, &mut monitor);
        if let Outcome::Failed { cause, cleanup } = &outcome {
            let code = match cause {
                Cause::Load(_) => "Load".to_owned(),
                Cause::Output(error) => format!("{error:?}"),
                Cause::Sink(_) => "Sink".to_owned(),
                Cause::Commit(_) => "Commit".to_owned(),
            };
            eprintln!(
                "stage=batch item={index} code={code} uncleaned={}",
                cleanup.is_some()
            );
        }
        outcomes.push(outcome);
    }
    outcomes
}

fn one<S: Sink, E>(
    index: usize,
    load: &mut impl FnMut(usize) -> Result<Item, E>,
    sink: &mut S,
    monitor: &mut Monitor<'_>,
) -> Outcome<E, S::Error> {
    if monitor.enter(Stage::Loading).is_err() {
        return Outcome::Cancelled { cleanup: None };
    }
    let item = match load(index) {
        Ok(item) => item,
        Err(error) => {
            return Outcome::Failed {
                cause: Cause::Load(error),
                cleanup: None,
            };
        }
    };
    let mut job = Job {
        item: index,
        receipt: Receipt {
            version: item.snapshot.version(),
            pages: Vec::new(),
            files: 0,
            bytes: 0,
            notices: Vec::new(),
            embedding: EmbeddingReport::default(),
        },
        sink,
        monitor,
    };
    let result = job
        .write(item)
        .and_then(|()| Ok(job.monitor.enter(Stage::Committing)?));
    let Job { sink, receipt, .. } = job;
    match result {
        Ok(()) => match sink.commit(index) {
            Ok(()) => Outcome::Written(receipt),
            Err(error) => Outcome::Failed {
                cause: Cause::Commit(error),
                cleanup: None,
            },
        },
        Err(fault) => {
            let cleanup = sink.discard(index).err();
            match fault {
                Fault::Output(PageError::Cancelled) => Outcome::Cancelled { cleanup },
                Fault::Output(error) => Outcome::Failed {
                    cause: Cause::Output(error),
                    cleanup,
                },
                Fault::Sink(error) => Outcome::Failed {
                    cause: Cause::Sink(error),
                    cleanup,
                },
            }
        }
    }
}

impl<S: Sink> Job<'_, '_, S> {
    fn write(&mut self, item: Item) -> Result<(), Fault<S::Error>> {
        let Item {
            snapshot,
            mut fonts,
            content,
            selection,
            target,
        } = item;
        self.monitor.enter(Stage::Layout { pages: 0 })?;
        let (file, report) = embed(&mut fonts, &mut |fonts, rounds| {
            // Another round reports everything again.
            self.receipt.notices.clear();
            self.lay_out(&snapshot, fonts, &content, &selection, &target, rounds)
        })?;
        self.receipt.embedding = report;
        match file {
            Written::Pdf(file) => self.file(Part::Document, |out, _| {
                out.write_all(&file.bytes).map_err(PageError::Io)
            }),
            Written::Files => Ok(()),
        }
    }

    /// None asks for another round without the fonts that `rounds` found.
    fn lay_out(
        &mut self,
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        content: &Content,
        selection: &PageSelection,
        target: &Target,
        rounds: &mut Rounds,
    ) -> Result<Option<Written>, Fault<S::Error>> {
        match content {
            Content::Document { options } => {
                let shown = eoc_doc::Shown::new(snapshot, options)
                    .map_err(|error| crate::OutputError::Pagination(error.into()))
                    .map_err(PageError::from)?;
                let output = self.document(&shown.snapshot, fonts, &shown.options)?;
                if output.metrics() != &PaginationMetrics::Document {
                    self.receipt
                        .notices
                        .push(Notice::Metrics(output.metrics().clone()));
                }
                let pages = PageSet::document(&output, selection)?;
                let unread = pages.unread().iter();
                self.receipt
                    .notices
                    .extend(unread.map(|item| Notice::Omitted(item.location())));
                let clipped = pages.clipped().map(|(physical, text)| {
                    let mut text = text.clone();
                    (text.object, text.bytes) = shown.origin(text.object, text.bytes);
                    Notice::Clipped { physical, text }
                });
                self.receipt.notices.extend(clipped);
                let unfinished = pages.unfinished().into_iter().map(Notice::Unfinished);
                self.receipt.notices.extend(unfinished);
                self.document_fonts(output.preview(), &pages.pages(), (snapshot.model(), &shown));
                let trace = matches!(target, Target::Pdf(_)).then(|| Trace::document(&output));
                self.pages(pages, target, rounds, trace)
            }
            Content::Workbook {
                sheets,
                locale,
                context,
                page_limit,
                options,
            } => {
                let sheets = if sheets.is_empty() {
                    let model = snapshot.model();
                    let visible = |id: &&ObjectId| {
                        model
                            .sheet(**id)
                            .is_none_or(|s| s.visibility == SheetVisibility::Visible)
                    };
                    model.order().iter().filter(visible).copied().collect()
                } else {
                    sheets.clone()
                };
                let model = snapshot.model();
                let metrics = ColumnMetrics::paper(model, fonts, &options.style, options.screen)
                    .map_err(|error| PageError::Sheet(SheetError::Geometry(error)))?;
                let mut outputs = Vec::new();
                let mut count = 0;
                for sheet in sheets {
                    self.monitor.enter(Stage::Layout { pages: count })?;
                    let output = SheetOutput::measured(
                        snapshot,
                        sheet,
                        *locale,
                        context,
                        &mut Ruler {
                            metrics: &metrics,
                            fonts,
                            style: &options.style,
                        },
                        page_limit.saturating_sub(count as usize),
                        &mut || self.monitor.stopped(),
                    )?;
                    count = u32::try_from(output.preview().len())
                        .ok()
                        .and_then(|n| count.checked_add(n))
                        .ok_or(PageError::Limit)?;
                    outputs.push(output);
                }
                self.monitor.enter(Stage::Layout { pages: count })?;
                let pages = SheetPages::new(&outputs, fonts, options, selection, &mut || {
                    self.monitor.stopped()
                })?;
                let notices = &mut self.receipt.notices;
                notices.extend(pages.omissions().iter().cloned().map(Notice::Omitted));
                let rules = pages.skipped_rules().iter().cloned();
                notices.extend(rules.map(Notice::SkippedRule));
                notices.extend(pages.waiting().iter().copied().map(Notice::WaitingCells));
                notices.extend(
                    pages
                        .truncated()
                        .iter()
                        .map(|&(physical, cell)| Notice::TruncatedCell { physical, cell }),
                );
                notices.extend(
                    pages
                        .font_issues()
                        .iter()
                        .map(|(cell, issue)| Notice::CellFont(*cell, issue.clone())),
                );
                notices.extend(pages.drawing_issues().map(|(drawing, label, issue)| {
                    Notice::ChartFont {
                        place: Location::Cells(drawing.cells),
                        chart: drawing.name.clone(),
                        label: label.to_owned(),
                        issue: issue.clone(),
                    }
                }));
                self.pages(PageSet::sheets(pages)?, target, rounds, None)
            }
            Content::Slides { slides, options } => {
                let output =
                    show::Output::new_until(snapshot, slides, fonts, options, &mut || {
                        self.monitor.stopped()
                    })?;
                let notices = &mut self.receipt.notices;
                notices.extend(output.font_issues().iter().cloned().map(Notice::SlideFont));
                for (id, label, issue) in output.chart_issues() {
                    let Object::Chart(chart) =
                        snapshot.model().object(id).map_err(show::Error::Model)?
                    else {
                        return Err(show::Error::UnsupportedObject(id).into());
                    };
                    notices.push(Notice::ChartFont {
                        place: Location::Object(id),
                        chart: chart.title.clone(),
                        label: label.to_owned(),
                        issue: issue.clone(),
                    });
                }
                notices.extend(output.omitted_links().map(Notice::OmittedLink));
                notices.extend(output.unfinished().cloned().map(Notice::Unfinished));
                notices.extend(output.overflowing_text().map(Notice::OverflowingText));
                self.pages(PageSet::slides(output, selection)?, target, rounds, None)
            }
        }
    }

    fn document<'f>(
        &mut self,
        snapshot: &Snapshot,
        fonts: &'f mut Fonts,
        options: &PrintOptions,
    ) -> Result<DocumentOutput<'f>, PageError> {
        if options.update_fields {
            return Ok(DocumentOutput::new(snapshot, fonts, options)?);
        }
        let mut layout = Pagination::default();
        let mut through = PAGE_STEP;
        loop {
            let progress = layout
                .through(snapshot, fonts, options, through)
                .map_err(crate::OutputError::Pagination)?;
            self.monitor.enter(Stage::Layout {
                pages: progress.confirmed,
            })?;
            if progress.total.is_some() {
                break;
            }
            through = progress.confirmed.saturating_add(PAGE_STEP);
        }
        Ok(DocumentOutput::from_pagination(
            &layout, snapshot, fonts, options,
        )?)
    }

    fn document_fonts(
        &mut self,
        pages: &[OutputPage],
        selected: &[PageInfo],
        (model, shown): (&Model, &eoc_doc::Shown),
    ) {
        let defaults = model.default_families();
        let mut named = BTreeSet::new();
        let mut selected = selected.iter().map(|info| info.physical).peekable();
        for page in pages {
            if selected.next_if_eq(&page.physical).is_none() {
                continue;
            }
            for line in page.lines.iter().filter(|line| !line.repeated) {
                let start = line.line.bytes.start;
                let mut own = Vec::new();
                for issue in &line.issues {
                    match &issue.requested {
                        Some(family)
                            if issue.kind == FontIssueKind::MissingFont
                                && defaults.iter().any(|known| known == family) =>
                        {
                            if named.insert(family.clone()) {
                                let notice = Notice::DefaultFont(issue.clone());
                                self.receipt.notices.push(notice);
                            }
                        }
                        _ => own.push(issue),
                    }
                }
                let notices = own.into_iter().map(|issue| {
                    let bytes = line.source.as_ref().map(|source| {
                        source.start + issue.bytes.start - start
                            ..source.start + issue.bytes.end - start
                    });
                    // The host knows the paragraphs of its document only.
                    let (object, bytes) = match bytes {
                        Some(bytes) => {
                            let (object, bytes) = shown.origin(line.object, bytes);
                            (object, Some(bytes))
                        }
                        None => (line.object, None),
                    };
                    Notice::DocumentFont {
                        physical: page.physical,
                        object,
                        bytes,
                        issue: issue.clone(),
                    }
                });
                self.receipt.notices.extend(notices);
            }
        }
    }

    fn pages(
        &mut self,
        mut pages: PageSet<'_>,
        target: &Target,
        rounds: &mut Rounds,
        document: Option<Trace>,
    ) -> Result<Option<Written>, Fault<S::Error>> {
        self.receipt.pages = pages.pages().iter().map(|info| info.physical).collect();
        match target {
            Target::Pdf(options) => {
                self.monitor.enter(Stage::Encoding)?;
                let file =
                    pages.embedded(options, rounds, document, &mut || self.monitor.stopped())?;
                return Ok(file.map(Written::Pdf));
            }
            Target::Images { options, format } => {
                let infos = pages.pages();
                let total = infos.len() as u64;
                for (index, info) in infos.iter().enumerate() {
                    self.monitor.enter(Stage::Files {
                        done: index as u64,
                        total,
                    })?;
                    let image = pages.image(index, options, &mut || self.monitor.stopped())?;
                    self.file(Part::Page(info.physical), |out, monitor| {
                        image.encode(*format, out, &mut || monitor.stopped())
                    })?;
                }
            }
            Target::Print {
                ticket,
                dpi,
                format,
            } => {
                let two_sided = ticket.duplex != crate::print::Duplex::Simplex;
                let plan = PrintPlan::new(&pages, ticket.clone())?;
                let total = plan.sheet_count() * if two_sided { 2 } else { 1 };
                for (index, side) in plan.sides().enumerate() {
                    self.monitor.enter(Stage::Files {
                        done: index as u64,
                        total,
                    })?;
                    let output =
                        plan.render(&mut pages, &side, *dpi, &mut || self.monitor.stopped())?;
                    if output.clipped {
                        self.receipt.notices.push(Notice::ClippedSide {
                            sheet: side.sheet,
                            back: side.back,
                        });
                    }
                    let part = Part::Side {
                        sheet: side.sheet,
                        back: side.back,
                    };
                    self.file(part, |out, monitor| {
                        output.image.encode(*format, out, &mut || monitor.stopped())
                    })?;
                }
            }
        }
        Ok(Some(Written::Files))
    }

    fn file(
        &mut self,
        part: Part,
        body: impl FnOnce(&mut dyn Write, &mut Monitor<'_>) -> Result<(), PageError>,
    ) -> Result<(), Fault<S::Error>> {
        let file = File {
            item: self.item,
            part,
        };
        let mut stream = self.sink.open(file).map_err(Fault::Sink)?;
        let mut counter = Counter {
            out: &mut stream,
            bytes: 0,
        };
        body(&mut counter, self.monitor)?;
        self.receipt.bytes += counter.bytes;
        self.sink.close(stream).map_err(Fault::Sink)?;
        self.receipt.files += 1;
        Ok(())
    }
}
