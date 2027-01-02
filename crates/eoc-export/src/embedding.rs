//! Replacement of fonts that may not go into a PDF. The pages are laid out again without them.
use std::collections::{BTreeMap, BTreeSet};

use eoc_doc::{PaginationError, PrintOptions, paginate_for_print};
use eoc_model::{Diagnostic, SlideId, Snapshot, UnreadContent};
use eoc_render::RenderError;
use eoc_text::{FontId, FontIssue, Fonts, LayoutError, LineBox};

use crate::image::{PageError, Result};
use crate::pdf::{FontUses, PdfError, PdfFile, PdfOptions, embeddable};
use crate::sheet::{SheetError, SheetOptions, SheetOutput, SheetPages};
use crate::{DocumentOutput, OutputError, PageSelection, PaginationMetrics, show};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedFont {
    pub font: FontId,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplacedFont {
    pub font: FontId,
    pub names: Vec<String>,
    /// The families by which the document asked for this text, where they are known.
    pub requested: Vec<String>,
    /// The fonts that show its text now.
    pub replacements: Vec<NamedFont>,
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
    /// Those of them on which a line or the page itself ends at another character.
    pub rebroken: Vec<u32>,
}

/// Line starts, ends and positions without the glyphs that always differ between fonts.
type Lines = Vec<([usize; 2], i64, i64)>;

/// What a layout can be compared by after its fonts have changed.
#[derive(Default)]
pub(crate) struct Trace {
    pages: BTreeMap<u32, Lines>,
    /// The family that a text asked for, and the font it got instead.
    given: BTreeSet<(Option<String>, FontId)>,
}

impl Trace {
    fn line(&mut self, physical: u32, line: &LineBox, x: i64, y: i64) {
        let ends = [line.bytes.start, line.bytes.end];
        self.pages.entry(physical).or_default().push((ends, x, y));
    }

    fn issue(&mut self, issue: &FontIssue) {
        self.given.insert((issue.requested.clone(), issue.used));
    }

    pub fn document(output: &DocumentOutput<'_>) -> Self {
        let mut trace = Self::default();
        for page in output.preview() {
            trace.pages.entry(page.physical).or_default();
            for item in &page.lines {
                trace.line(page.physical, &item.line, item.x, item.baseline);
                item.issues.iter().for_each(|issue| trace.issue(issue));
            }
        }
        trace
    }

    pub fn sheets(output: &SheetPages<'_>) -> Self {
        let mut trace = Self::default();
        for page in output.pages() {
            trace.pages.entry(page.physical).or_default();
            let texts = page.texts.iter().flat_map(|text| &text.lines);
            for ([x, y], line) in texts.chain(page.marks.iter().flat_map(|mark| &mark.lines)) {
                trace.line(page.physical, line, *x, *y);
            }
        }
        let cells = output.font_issues().iter().map(|(_, issue)| issue);
        let marks = output.mark_issues().map(|(_, issue)| issue);
        let drawings = output.drawing_issues().map(|(_, _, issue)| issue);
        for issue in cells.chain(marks).chain(drawings) {
            trace.issue(issue);
        }
        trace
    }

    /// `number` gives the physical page of each page in the output.
    pub fn slides(output: &show::Output<'_>, number: impl Fn(usize) -> u32) -> Self {
        let mut trace = Self::default();
        for (index, page) in output.pages().iter().enumerate() {
            let physical = number(index);
            trace.pages.entry(physical).or_default();
            output.visit_lines(page, &mut |line, x, y| trace.line(physical, line, x, y));
        }
        let charts = output.chart_issues().map(|(_, _, issue)| issue);
        for issue in output.font_issues().iter().chain(charts) {
            trace.issue(issue);
        }
        trace
    }

    fn count(&self) -> Result<u32> {
        u32::try_from(self.pages.len()).map_err(|_| PageError::Limit)
    }
}

struct Removed {
    font: NamedFont,
    /// The families that this font already stood in for.
    asked: BTreeSet<Option<String>>,
    pages: Vec<u32>,
}

/// The state between the layouts of one output.
#[derive(Default)]
pub(crate) struct Rounds {
    original: Trace,
    /// Fonts and boxes for missing characters of the original layout.
    used: BTreeSet<FontId>,
    boxes: usize,
    removed: Vec<Removed>,
    denied: BTreeSet<FontId>,
    report: EmbeddingReport,
}

impl Rounds {
    /// The finished file, or None when the pages need another layout without some fonts.
    pub fn file(
        &mut self,
        fonts: &Fonts,
        trace: Trace,
        uses: FontUses,
        result: std::result::Result<PdfFile, PdfError>,
    ) -> Result<Option<PdfFile>> {
        match result {
            Err(PdfError::EmbeddingDenied(_)) => {
                self.accept(fonts, trace, uses)?;
                Ok(None)
            }
            Err(error) => Err(error.into()),
            Ok(file) => {
                self.accept(fonts, trace, uses)?;
                Ok(Some(file))
            }
        }
    }

    fn accept(&mut self, fonts: &Fonts, trace: Trace, uses: FontUses) -> Result<bool> {
        if uses.denied.is_empty() {
            self.settle(fonts, trace, &uses)?;
            return Ok(true);
        }
        if self.removed.is_empty() {
            for (&font, pages) in &uses.pages {
                if !uses.denied.contains(&font) {
                    continue;
                }
                let font = named(fonts, font)?;
                let given = trace.given.iter().filter(|(_, used)| *used == font.font);
                let asked = given.map(|(name, _)| name.clone()).collect();
                self.removed.push(Removed {
                    font,
                    asked,
                    pages: pages.iter().copied().collect(),
                });
            }
            self.used = uses.pages.keys().copied().collect();
            self.boxes = uses.boxes;
            self.original = trace;
        }
        self.denied = uses.denied;
        Ok(false)
    }

    fn settle(&mut self, fonts: &Fonts, trace: Trace, uses: &FontUses) -> Result<()> {
        let report = &mut self.report;
        report.pages = trace.count()?;
        report.original_pages = report.pages;
        if self.removed.is_empty() {
            return Ok(());
        }
        let original = std::mem::take(&mut self.original);
        report.original_pages = original.count()?;
        // A repeated header can show an old box on more pages than before.
        let comparable = self.boxes == 0 || report.original_pages == report.pages;
        if uses.boxes > self.boxes && comparable {
            return Err(self.missing());
        }
        let same = |a: &str, b: &str| a.to_lowercase() == b.to_lowercase();
        // A family that was there before and is not now was taken out with one of these fonts.
        let lost: BTreeSet<_> = trace.given.difference(&original.given).cloned().collect();
        let own = |removed: &Removed, name: &Option<String>| {
            let named = |name: &String| removed.font.names.iter().any(|own| same(own, name));
            removed.asked.contains(name) || name.as_ref().is_some_and(named)
        };
        for removed in &self.removed {
            let of = |given: &BTreeSet<_>| -> BTreeSet<_> {
                let mine = given.iter().filter(|(name, _)| own(removed, name));
                mine.cloned().collect()
            };
            // A font that stood in for the same family before did not replace this one.
            let mut found = of(&lost);
            if found.is_empty() {
                found = of(&trace.given);
            }
            if found.is_empty() {
                let free = |name: &Option<String>| !self.removed.iter().any(|r| own(r, name));
                found = lost
                    .iter()
                    .filter(|(name, _)| free(name))
                    .cloned()
                    .collect();
            }
            let mut fonts_now: BTreeSet<_> = found.iter().map(|&(_, used)| used).collect();
            fonts_now.retain(|font| uses.pages.contains_key(font));
            if fonts_now.is_empty() {
                fonts_now = uses.pages.keys().copied().collect();
                fonts_now.retain(|font| !self.used.contains(font));
            }
            let asked = removed
                .asked
                .iter()
                .chain(found.iter().map(|(name, _)| name));
            let requested: BTreeSet<_> = asked.flatten().cloned().collect();
            let replacements = fonts_now.into_iter().map(|font| named(fonts, font));
            report.replaced.push(ReplacedFont {
                font: removed.font.font,
                names: removed.font.names.clone(),
                requested: requested.into_iter().collect(),
                replacements: replacements.collect::<Result<_>>()?,
                pages: removed.pages.clone(),
            });
        }
        let ends = |lines: Option<&Lines>| {
            lines.map(|lines| lines.iter().map(|line| line.0).collect::<Vec<_>>())
        };
        let both: BTreeSet<_> = original.pages.keys().chain(trace.pages.keys()).collect();
        for &page in both {
            let (old, new) = (original.pages.get(&page), trace.pages.get(&page));
            if old != new {
                report.changed.push(page);
            }
            if ends(old) != ends(new) {
                report.rebroken.push(page);
            }
        }
        Ok(())
    }

    fn missing(&self) -> PageError {
        PageError::NoReplacement(self.removed.iter().map(|r| r.font.clone()).collect())
    }

    /// A layout that fails for want of a font after one was taken out fails because of that font.
    fn explain(&self, error: &PageError) -> Option<PageError> {
        (!self.removed.is_empty() && lacks_font(error)).then(|| self.missing())
    }

    /// A family counts as missing once all its faces are gone, so its other forbidden faces go too.
    fn strip(&mut self, fonts: &mut Fonts) {
        let denied = std::mem::take(&mut self.denied);
        let families: BTreeSet<_> = (denied.iter())
            .filter_map(|&font| fonts.info(font).ok())
            .flat_map(|info| info.names.iter().map(|name| name.to_lowercase()))
            .collect();
        let related: Vec<_> = (fonts.faces())
            .filter(|(_, info)| {
                let mut names = info.names.iter().map(|name| name.to_lowercase());
                names.any(|name| families.contains(&name))
            })
            .map(|(font, _)| font)
            .filter(|&font| !embeddable(fonts, font))
            .collect();
        for font in denied.into_iter().chain(related) {
            fonts.remove(font);
        }
    }
}

/// Names of the fonts that refuse a file, for the log.
pub(crate) fn names(fonts: &Fonts, uses: &FontUses) -> Vec<String> {
    let first = |font: &FontId| fonts.info(*font).ok()?.names.first().cloned();
    uses.denied.iter().filter_map(first).collect()
}

fn named(fonts: &Fonts, font: FontId) -> Result<NamedFont> {
    let info = fonts.info(font).map_err(RenderError::from)?;
    Ok(NamedFont {
        font,
        names: info.names.clone(),
    })
}

fn lacks_font(error: &PageError) -> bool {
    let layout = |error: &LayoutError| matches!(error, LayoutError::MissingFont);
    let render = |error: &RenderError| matches!(error, RenderError::Layout(e) if layout(e));
    let pdf = |error: &PdfError| match error {
        PdfError::UnsupportedGlyph { .. } => true,
        PdfError::Font { source, .. } => layout(source),
        _ => false,
    };
    match error {
        PageError::Output(OutputError::Pagination(error)) => match error {
            PaginationError::MissingGlyph { .. } => true,
            PaginationError::Layout(error) => layout(error),
            PaginationError::Render { reason, .. } => render(reason),
            _ => false,
        },
        PageError::Sheet(SheetError::Text(_, error) | SheetError::Geometry(error))
        | PageError::Render(error) => render(error),
        PageError::Show(error) => match error {
            show::Error::Text(error) => layout(error),
            show::Error::Render(error) => render(error),
            show::Error::Pdf(error) => pdf(error),
            _ => false,
        },
        PageError::Pdf(error) => pdf(error),
        _ => false,
    }
}

/// An error that can hold the one of a page output.
pub(crate) trait Failure: From<PageError> {
    fn page(&self) -> Option<&PageError>;
}

impl Failure for PageError {
    fn page(&self) -> Option<&PageError> {
        Some(self)
    }
}

/// Lays out and encodes once. None asks for another round.
type Pass<'a, T, E> = dyn FnMut(&mut Fonts, &mut Rounds) -> std::result::Result<Option<T>, E> + 'a;

/// Repeats `pass` until every font may be embedded. The caller's fonts stay as they are.
pub(crate) fn embed<T, E: Failure>(
    fonts: &mut Fonts,
    pass: &mut Pass<'_, T, E>,
) -> std::result::Result<(T, EmbeddingReport), E> {
    let mut rounds = Rounds::default();
    let mut reduced: Option<Fonts> = None;
    loop {
        let current = match &mut reduced {
            Some(fonts) => fonts,
            None => &mut *fonts,
        };
        match pass(current, &mut rounds) {
            Ok(Some(value)) => return Ok((value, rounds.report)),
            Ok(None) => {}
            Err(error) => {
                let cause = error.page().and_then(|error| rounds.explain(error));
                return Err(cause.map_or(error, E::from));
            }
        }
        rounds.strip(reduced.get_or_insert_with(|| fonts.fork()));
    }
}

/// A text document as PDF, and what its reader has to be told.
#[derive(Clone, Debug)]
pub struct DocumentPdf {
    pub file: PdfFile,
    /// Physical page numbers in output order.
    pub pages: Vec<u32>,
    pub metrics: PaginationMetrics,
    /// Left out after the selection allowed it, or shown as a marked box.
    pub unread: Vec<UnreadContent>,
    /// Shown without some settings of the file.
    pub unfinished: Vec<Diagnostic>,
    pub embedding: EmbeddingReport,
}

impl DocumentPdf {
    /// Fonts that forbid embedding are replaced and reported. `laid_out` learns the number of pages
    /// before each encoding.
    pub fn new(
        snapshot: &Snapshot,
        fonts: &mut Fonts,
        options: &PrintOptions,
        selection: &PageSelection,
        pdf: &PdfOptions,
        laid_out: &mut dyn FnMut(usize),
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        let (mut made, embedding) = embed(fonts, &mut |fonts, rounds| -> Result<Option<Self>> {
            let output = DocumentOutput::new(snapshot, fonts, options)?;
            let job = output.select(selection)?;
            laid_out(job.pages().len());
            let (uses, result) = job.encoded(pdf, cancelled);
            let file = rounds.file(job.fonts(), Trace::document(&output), uses, result)?;
            Ok(file.map(|file| Self {
                file,
                pages: job.pages().iter().map(|page| page.physical).collect(),
                metrics: output.metrics().clone(),
                unread: job.unread().to_vec(),
                unfinished: job.unfinished(),
                embedding: EmbeddingReport::default(),
            }))
        })?;
        made.embedding = embedding;
        Ok(made)
    }
}

impl<'a> DocumentOutput<'a> {
    /// Removes fonts that forbid embedding from the collection and lays the pages out again.
    /// Preview, print and PDF then share the replaced layout. An empty report means no change.
    pub fn with_embeddable_fonts(
        snapshot: &Snapshot,
        fonts: &'a mut Fonts,
        options: &PrintOptions,
    ) -> Result<(Self, EmbeddingReport)> {
        let everything = PageSelection {
            allow_clipping: true,
            allow_omissions: true,
            ..PageSelection::default()
        };
        let mut rounds = Rounds::default();
        loop {
            let explained = |error: PageError| rounds.explain(&error).unwrap_or(error);
            let (printed, pages) = paginate_for_print(snapshot, fonts, options)
                .map_err(|error| explained(OutputError::Pagination(error).into()))?;
            let output = DocumentOutput::from_pages(printed, &*fonts, options, pages)?;
            let job = output.select(&everything)?;
            let (uses, _) = job.encoded(&PdfOptions::default(), &mut || false);
            let done = rounds.accept(job.fonts(), Trace::document(&output), uses)?;
            drop(job);
            let DocumentOutput {
                snapshot: printed,
                pages,
                ..
            } = output;
            if done {
                let output = Self::from_pages(printed, fonts, options, pages)?;
                return Ok((output, rounds.report));
            }
            rounds.strip(fonts);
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
    ) -> Result<(Self, EmbeddingReport)> {
        let mut rounds = Rounds::default();
        loop {
            let output = show::Output::new_until(snapshot, slides, &mut *fonts, options, cancelled)
                .map_err(PageError::from)
                .map_err(|error| rounds.explain(&error).unwrap_or(error))?;
            let (uses, result) = output.encoded(&PdfOptions::default(), cancelled);
            stopped(&result)?;
            let trace = Trace::slides(&output, |index| index as u32 + 1);
            if rounds.accept(output.fonts, trace, uses)? {
                break;
            }
            drop(output);
            rounds.strip(fonts);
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
    ) -> Result<(Self, EmbeddingReport)> {
        let mut rounds = Rounds::default();
        loop {
            let output = SheetPages::new(outputs, &mut *fonts, options, selection, cancelled)
                .map_err(|error| rounds.explain(&error).unwrap_or(error))?;
            let (uses, result) = output.encoded(&PdfOptions::default(), cancelled);
            stopped(&result)?;
            if rounds.accept(output.fonts(), Trace::sheets(&output), uses)? {
                break;
            }
            drop(output);
            rounds.strip(fonts);
        }
        let output = Self::new(outputs, fonts, options, selection, cancelled)?;
        Ok((output, rounds.report))
    }
}

/// Every other error of this trial comes back from the caller's own encoding.
fn stopped(result: &std::result::Result<PdfFile, PdfError>) -> Result<()> {
    match result {
        Err(error @ (PdfError::Cancelled | PdfError::ResourceLimit)) => Err((*error).into()),
        _ => Ok(()),
    }
}
