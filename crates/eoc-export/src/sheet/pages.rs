//! Worksheet text placed once in page EMUs, so every resolution shows the same characters.
mod banner;
pub use banner::{BannerValues, MarkKind, PlacedMark};

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eoc_model::memory::Scope;
use eoc_model::{
    BannerItem, CalculatedValue, CellAddress, CellHorizontal, CellRange, DiagnosticKind,
    DrawingAnchor, Location, ObjectId, RuleBorders, RuleLook, Snapshot, Table, TextFormat, Version,
};
use eoc_render::chart::ChartForm;
use eoc_render::{
    CellScene, CellSurface, DevicePoint, GlyphCanvas, ImagePage, LineRules, MAX_EMU, Medium, Rect,
    Rotation, text_style,
};
use eoc_table::CellOverlay;
use eoc_table::drawings::{Artwork, Piece, reach};
use eoc_table::format::{DateSystem, Formatted, NumberFormat, ValueKind, general, round_number};
use eoc_table::grid::{
    CellFrame, CellText, Margins, TextFrame, centered_columns, check_boxes, digit_width, is_empty,
    line_rules, place, shape_cell, stands_right,
};
use eoc_table::print::{PrintPage, PrintRect, heading_format};
use eoc_table::rules::SkippedRule;
use eoc_table::workbook::table;
use eoc_text::{FontIssue, Fonts, LineBox, Paragraph, TextStyle};

use super::{PrintedCell, PrintedPage, SheetError, SheetOutput, WaitingCells, shown};
use crate::image::{PageError, Resolution, Result, checkpoint, snap};
use crate::{PageSelection, PdfError, PdfFile, PdfOptions};

const QUARTER: i32 = 90 * 60_000;
/// Side margin of headers and footers that do not follow the page margins, 0.7 inches.
const DEFAULT_SIDE: i64 = 640_080;

#[derive(Clone, Debug, PartialEq)]
pub struct SheetOptions {
    pub style: TextStyle,
    /// Pixels per inch of the screen. Excel rounds column widths to it, also for paper.
    pub screen: u32,
    /// Print without content that has no printed form. It is listed in `omissions`. Otherwise it is
    /// an error.
    pub allow_omissions: bool,
    /// Printed by headers and footers that ask for them.
    pub values: BannerValues,
}

impl Default for SheetOptions {
    fn default() -> Self {
        Self {
            style: TextStyle::default(),
            screen: 96,
            allow_omissions: true,
            values: BannerValues::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedText {
    pub address: CellAddress,
    /// Displayed characters, after fitting a number to its column.
    pub text: String,
    /// Baseline origin of each shaped line in page EMUs.
    pub lines: Vec<([i64; 2], LineBox)>,
    pub angle: i32,
    /// Scale of the shaped lines.
    pub percent: u16,
    pub color: [u8; 3],
    pub runs: Vec<TextFormat>,
    /// See `TextFrame::underline_space`.
    pub space: Option<[i64; 2]>,
    /// Present only when the text exceeds the space available to it.
    pub clip: Option<PrintRect>,
    /// A part of a text whose cell is on another page.
    pub passing: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlacedPage {
    /// One-based across all worksheets of the output.
    pub physical: u32,
    pub sheet: ObjectId,
    pub width: u64,
    pub height: u64,
    /// The print range behind this page, including its repeated titles.
    pub source: PrintPage,
    /// Columns run from right to left, which also mirrors diagonal borders.
    pub rtl: bool,
    /// Cell fills and borders in page EMUs, painted first.
    pub cells: CellScene,
    /// Text highlights between the cells and the text.
    pub fills: Vec<(PrintRect, [u8; 3])>,
    pub texts: Vec<PlacedText>,
    /// Headers, footers and the labels of the row and column headings.
    pub marks: Vec<PlacedMark>,
    /// Drawings above the text, from back to front.
    pub drawings: Vec<PlacedDrawing>,
}

#[derive(Clone)]
pub struct PlacedDrawing {
    pub name: String,
    pub alt_text: String,
    pub cells: CellRange,
    /// Page EMUs. Content outside the clip belongs to another page.
    pub frame: Rect,
    pub clip: Rect,
    art: Arc<Artwork>,
    reach: Rect,
}

impl std::fmt::Debug for PlacedDrawing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlacedDrawing")
            .field("cells", &self.cells)
            .field("frame", &self.frame)
            .finish_non_exhaustive()
    }
}

impl PartialEq for PlacedDrawing {
    fn eq(&self, other: &Self) -> bool {
        (&self.name, &self.alt_text, &self.cells) == (&other.name, &other.alt_text, &other.cells)
            && (self.frame, self.clip) == (other.frame, other.clip)
            && Arc::ptr_eq(&self.art, &other.art)
    }
}

impl PlacedDrawing {
    /// The visible area and the pieces behind it in page EMUs, or nothing outside the clip.
    pub(crate) fn pieces(&self, percent: u16) -> Option<(Rect, Vec<Piece<'_>>)> {
        let (reach, clip) = (&self.reach, &self.clip);
        let area = Rect {
            left: reach.left.max(clip.left).max(0.),
            top: reach.top.max(clip.top).max(0.),
            right: reach.right.min(clip.right),
            bottom: reach.bottom.min(clip.bottom),
        };
        (area.left < area.right && area.top < area.bottom)
            .then(|| (area, self.art.pieces(self.frame, f64::from(percent) / 100.)))
    }

    /// The visible part at this many pixels per EMU, with its top left in whole pixels.
    pub(crate) fn raster(
        &self,
        scale: f64,
        percent: u16,
        fonts: &Fonts,
        medium: Medium,
    ) -> Result<Option<(GlyphCanvas, [u32; 2])>> {
        let part = |a: f64, b: f64, low: f64, high: f64| {
            let first = (a.max(low).max(0.) * scale).round();
            (first, (b.min(high) * scale).round() - first)
        };
        let (reach, clip) = (&self.reach, &self.clip);
        let (left, width) = part(reach.left, reach.right, clip.left, clip.right);
        let (top, height) = part(reach.top, reach.bottom, clip.top, clip.bottom);
        if width < 1. || height < 1. {
            return Ok(None);
        }
        let mut canvas = GlyphCanvas::filled(width as u32, height as u32, [0; 4])?;
        let frame = Rect {
            left: self.frame.left * scale - left,
            top: self.frame.top * scale - top,
            right: self.frame.right * scale - left,
            bottom: self.frame.bottom * scale - top,
        };
        let line = scale * f64::from(percent) / 100.;
        self.art.paint(&mut canvas, frame, line, fonts, medium)?;
        Ok(Some((canvas, [left as u32, top as u32])))
    }
}

/// Selected pages of one or more worksheets from a single snapshot.
pub struct SheetPages<'a> {
    snapshot: Snapshot,
    scope: Option<Scope>,
    fonts: &'a Fonts,
    pages: Vec<PlacedPage>,
    issues: Vec<(CellAddress, FontIssue)>,
    truncated: Vec<(u32, CellAddress)>,
    omissions: Vec<Location>,
    skipped: Vec<SkippedRule>,
    waiting: Vec<WaitingCells>,
}

struct Placer<'f, 's> {
    fonts: &'f mut Fonts,
    style: &'s TextStyle,
    values: &'s BannerValues,
    total: u32,
    allow_omissions: bool,
    omissions: Vec<Location>,
    issues: Vec<(CellAddress, FontIssue)>,
    truncated: Vec<(u32, CellAddress)>,
}

fn scaled(value: i64, percent: u16) -> i64 {
    (value * i64::from(percent) + 50).div_euclid(100)
}

fn natural(text: &CellText) -> i64 {
    text.layout
        .lines
        .iter()
        .map(|line| line.advance)
        .max()
        .unwrap_or(0)
}

fn printed(page: &PrintedPage, range: &CellRange) -> bool {
    let overlaps = |first: u32, count: u32, printed: &std::ops::Range<u32>| {
        first < printed.end && printed.start < first.saturating_add(count)
    };
    page.page.regions().any(|region| {
        overlaps(range.first_row, range.row_count, &region.rows)
            && overlaps(range.first_column, range.column_count, &region.columns)
    })
}

fn omissions(output: &SheetOutput, data: &Table, pages: &[&PrintedPage]) -> Vec<Location> {
    let sheet = output.sheet;
    let sparklines = output.sparks.lost.iter().cloned();
    // A cell that holds a drawing is read-only in ODS. The drawing itself reports what it lacks.
    let holds_drawing = |location: &Location| {
        let Location::Cells(range) = location else {
            return false;
        };
        (range.row_count, range.column_count) == (1, 1)
            && data.drawings().iter().any(|drawing| {
                let (DrawingAnchor::Cells([from, _]) | DrawingAnchor::Cell { from, .. }) =
                    &drawing.anchor
                else {
                    return false;
                };
                (from.row, from.column) == (range.first_row, range.first_column)
            })
    };
    let unsupported = output
        .snapshot
        .model()
        .diagnostics()
        .filter(|d| {
            // Page settings that could not be read belong to the sheet as a whole. Stored settings of a
            // printer have a place of their own, since no reader misses them.
            let settings = d.kind == DiagnosticKind::UnknownLayoutOption
                && d.location == Location::Object(sheet);
            settings
                || d.kind == DiagnosticKind::UnsupportedObject && d.location.object() == Some(sheet)
        })
        .filter(move |d| !holds_drawing(&d.location))
        .map(|d| d.location.clone());
    let unformatted = output.unformatted.iter().map(|at| {
        Location::Cells(CellRange {
            table: sheet,
            first_row: at.row,
            first_column: at.column,
            row_count: 1,
            column_count: 1,
        })
    });
    let looks = output.snapshot.model().table_looks(data);
    let unstyled = looks
        .unknown()
        .iter()
        .map(|table| Location::Cells(table.range(sheet)))
        .chain(looks.unknown_pivots(sheet).map(Location::Cells));
    sparklines
        .chain(unformatted)
        .chain(unstyled)
        .chain(unsupported)
        .filter(|location| match location {
            Location::Cells(range) => pages.iter().any(|page| printed(page, range)),
            _ => true,
        })
        .collect()
}

impl<'a> SheetPages<'a> {
    /// Pages are numbered through the worksheets in the given order before selecting them.
    pub fn new(
        outputs: &[SheetOutput],
        fonts: &'a mut Fonts,
        options: &SheetOptions,
        selection: &PageSelection,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Self> {
        checkpoint(cancelled)?;
        let snapshot = &outputs
            .first()
            .ok_or(crate::OutputError::EmptySelection)?
            .snapshot;
        let version = snapshot.version();
        if outputs.iter().any(|o| o.snapshot.version() != version) {
            return Err(SheetError::MixedVersions.into());
        }
        let total: usize = outputs.iter().map(|o| o.pages.len()).sum();
        let total = u32::try_from(total).map_err(|_| PageError::Limit)?;
        let picks = selection.indices((1..=total).collect::<Vec<_>>().into_iter())?;
        let mut picks = picks.into_iter().peekable();
        let mut placer = Placer {
            fonts,
            style: &options.style,
            values: &options.values,
            total,
            allow_omissions: options.allow_omissions,
            omissions: Vec::new(),
            issues: Vec::new(),
            truncated: Vec::new(),
        };
        let mut pages = Vec::new();
        let mut missing = Vec::new();
        let mut skipped = Vec::new();
        let mut unconfirmed = Vec::new();
        let mut first = 0;
        let mut number = 1;
        for output in outputs {
            let end = first + output.pages.len();
            let data = table(output.snapshot.model(), output.sheet).map_err(SheetError::Model)?;
            if let Some(start) = data.print_settings().first_page {
                number = i64::from(start);
            }
            let mut chosen = Vec::new();
            while let Some(index) = picks.next_if(|&i| i < end) {
                chosen.push(index - first);
            }
            if !chosen.is_empty() {
                let sources: Vec<_> = chosen.iter().map(|&i| &output.pages[i]).collect();
                let lost = omissions(output, data, &sources);
                if !options.allow_omissions
                    && let Some(location) = lost.first()
                {
                    return Err(SheetError::Unsupported(location.clone()).into());
                }
                missing.extend(lost);
                let shown = output
                    .skipped
                    .iter()
                    .filter(|rule| sources.iter().any(|page| printed(page, &rule.range)));
                skipped.extend(shown.cloned());
                let held = output.waiting.iter().map(|(&at, &last)| (at, last));
                unconfirmed.extend(super::waiting(held.filter(|(at, _)| {
                    let cell = CellRange {
                        table: at.table,
                        first_row: at.row,
                        first_column: at.column,
                        row_count: 1,
                        column_count: 1,
                    };
                    sources.iter().any(|page| printed(page, &cell))
                })));
                let mut art = BTreeMap::new();
                for index in chosen {
                    let physical = (first + index) as u32 + 1;
                    let mut page = placer.page(output, data, index, physical, cancelled)?;
                    placer.marks(output, data, index, number + index as i64, &mut page)?;
                    placer.drawings(output, data, index, &mut art, &mut page)?;
                    pages.push(page);
                }
            }
            number += output.pages.len() as i64;
            first = end;
        }
        let Placer {
            fonts,
            issues,
            truncated,
            omissions: pictures,
            ..
        } = placer;
        missing.extend(pictures);
        Ok(Self {
            snapshot: snapshot.clone(),
            scope: snapshot.scope(),
            fonts,
            pages,
            issues,
            truncated,
            omissions: missing,
            skipped,
            waiting: unconfirmed,
        })
    }

    pub fn version(&self) -> Version {
        self.snapshot.version()
    }

    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    pub(crate) fn scope(&self) -> Option<&Scope> {
        self.scope.as_ref()
    }

    pub fn fonts(&self) -> &Fonts {
        self.fonts
    }

    pub fn pages(&self) -> &[PlacedPage] {
        &self.pages
    }

    pub fn font_issues(&self) -> &[(CellAddress, FontIssue)] {
        &self.issues
    }

    /// Physical pages whose headers, footers or headings miss a font or a character.
    pub fn mark_issues(&self) -> impl Iterator<Item = (u32, &FontIssue)> {
        self.pages.iter().flat_map(|page| {
            let issues = page.marks.iter().flat_map(|mark| &mark.issues);
            issues.map(move |issue| (page.physical, issue))
        })
    }

    /// Charts on these pages with the labels that miss a font or a character, each chart once.
    pub fn drawing_issues(&self) -> impl Iterator<Item = (&PlacedDrawing, &str, &FontIssue)> {
        let mut seen = BTreeSet::new();
        self.pages
            .iter()
            .flat_map(|page| &page.drawings)
            .filter(move |drawing| seen.insert(Arc::as_ptr(&drawing.art)))
            .flat_map(|drawing| {
                let issues = drawing.art.label_issues();
                issues.map(move |(label, issue)| (drawing, label, issue))
            })
    }

    /// Physical pages and cells whose text does not fit, including numbers replaced by hash signs.
    pub fn truncated(&self) -> &[(u32, CellAddress)] {
        &self.truncated
    }

    pub fn omissions(&self) -> &[Location] {
        &self.omissions
    }

    /// Conditional formats that these pages are shown without.
    pub fn skipped_rules(&self) -> &[SkippedRule] {
        &self.skipped
    }

    /// Cells on these pages whose formula has no confirmed result.
    pub fn waiting(&self) -> &[WaitingCells] {
        &self.waiting
    }

    pub fn pdf(
        &self,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> std::result::Result<Vec<u8>, PdfError> {
        Ok(self.pdf_with(&PdfOptions::default(), cancelled)?.bytes)
    }

    /// The report lists what is still missing for assistive technology.
    pub fn pdf_with(
        &self,
        options: &PdfOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> std::result::Result<PdfFile, PdfError> {
        let (uses, result) = self.encoded(options, cancelled);
        result.inspect_err(|code| {
            eprintln!(
                "stage=pdf version={:?} pages={} fonts={:?} code={code:?}",
                self.version(),
                self.pages.len(),
                crate::embedding::names(self.fonts, &uses),
            );
        })
    }

    pub(crate) fn encoded(
        &self,
        options: &PdfOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> (crate::pdf::FontUses, std::result::Result<PdfFile, PdfError>) {
        crate::pdf::tracked(|uses| crate::pdf::sheet::encode(self, options, uses, cancelled))
    }

    pub(crate) fn render(
        &self,
        index: usize,
        resolution: Resolution,
        (background, medium): ([u8; 4], Medium),
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        let page = self.pages.get(index).ok_or(PageError::InvalidPage)?;
        let (width, height) = resolution.page([page.width, page.height])?;
        let scale = resolution.scale();
        let mut canvas = GlyphCanvas::filled(width, height, background)?;
        let surface = CellSurface {
            scale,
            emu: scale * f64::from(page.source.percent) / 100.,
            mirror: page.rtl,
        };
        if !canvas.cells(&page.cells, &surface, &mut *cancelled)? {
            return Err(PageError::Cancelled);
        }
        let edges = |r: &PrintRect| [r.x, r.y, r.width, r.height].map(|v| v as f64);
        for (index, (rect, color)) in page.fills.iter().enumerate() {
            if index.is_multiple_of(256) {
                checkpoint(cancelled)?;
            }
            if let Some(area) = snap(&canvas, scale, edges(rect)) {
                canvas.fill(area, *color)?;
            }
        }
        for item in &page.texts {
            checkpoint(cancelled)?;
            let clip = match &item.clip {
                Some(rect) => match snap(&canvas, scale, edges(rect)) {
                    Some(area) => Some(area),
                    None => continue,
                },
                None => None,
            };
            let mut strip = clip
                .map(|area| GlyphCanvas::filled(area.width, area.height, [0; 4]))
                .transpose()?;
            let [left, top] = clip.map_or([0.; 2], |area| [f64::from(area.x), f64::from(area.y)]);
            let [r, g, b] = item.color;
            for (number, ([x, y], line)) in item.lines.iter().enumerate() {
                let target = strip.as_mut().unwrap_or(&mut canvas);
                target.set_line_rules(line_rules(item.space, number + 1 == item.lines.len()));
                target.styled_line(
                    self.fonts,
                    line,
                    DevicePoint {
                        x: *x as f64 * scale - left,
                        y: *y as f64 * scale - top,
                    },
                    [scale * f64::from(item.percent) / 100.; 2],
                    item.angle,
                    [r, g, b, 255],
                    &item.runs,
                )?;
            }
            if let (Some(strip), Some(area)) = (strip, clip) {
                canvas.place(&strip, area.x, area.y)?;
            }
        }
        for drawing in &page.drawings {
            checkpoint(cancelled)?;
            if let Some((ink, [x, y])) =
                drawing.raster(scale, page.source.percent, self.fonts, medium)?
            {
                canvas.place(&ink, x, y)?;
            }
        }
        for mark in &page.marks {
            checkpoint(cancelled)?;
            for (rect, color) in &mark.rules {
                if let Some(area) = snap(&canvas, scale, edges(rect)) {
                    canvas.fill(area, *color)?;
                }
            }
            canvas.set_line_rules(LineRules::SHEET);
            for ([x, y], line) in &mark.lines {
                canvas.styled_line(
                    self.fonts,
                    line,
                    DevicePoint {
                        x: *x as f64 * scale,
                        y: *y as f64 * scale,
                    },
                    [scale * f64::from(mark.percent) / 100.; 2],
                    0,
                    [0, 0, 0, 255],
                    &mark.runs,
                )?;
            }
        }
        checkpoint(cancelled)?;
        Ok(canvas.into_image())
    }
}

impl Placer<'_, '_> {
    fn page(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        index: usize,
        physical: u32,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<PlacedPage> {
        let source = &output.pages[index];
        let mut rules: BTreeMap<_, _> = source
            .cells
            .iter()
            .filter(|cell| {
                let look = &cell.conditional;
                look.fill.is_some() || look.borders != RuleBorders::default() || cell.mark.is_some()
            })
            .map(|cell| {
                let at = cell.address;
                let overlay = CellOverlay {
                    fill: cell.conditional.fill.clone(),
                    borders: cell.conditional.borders,
                    ..cell.mark.clone().unwrap_or_default()
                };
                ((at.row, at.column), overlay)
            })
            .collect();
        for (&at, spark) in &output.sparks.shown {
            let overlay: &mut CellOverlay = rules.entry(at).or_default();
            overlay.spark = Some(spark.clone());
        }
        let shown = source
            .cells
            .iter()
            .map(|cell| (cell.address, Some(&cell.conditional)));
        let boxes =
            check_boxes(&output.snapshot, shown, self.style).map_err(SheetError::Geometry)?;
        let cells = output
            .layout
            .scene(&output.snapshot, index, &boxes, |r, c| {
                rules.remove(&(r, c))
            })
            .map_err(SheetError::Geometry)?;
        let mut page = PlacedPage {
            physical,
            sheet: output.sheet,
            width: source.page.width,
            height: source.page.height,
            source: source.page.clone(),
            rtl: output.layout.rtl(),
            cells,
            fills: Vec::new(),
            texts: Vec::new(),
            marks: Vec::new(),
            drawings: Vec::new(),
        };
        for cell in &source.cells {
            checkpoint(cancelled)?;
            self.cell(output, data, index, (cell, None), &mut page)?;
        }
        for part in &source.passing {
            checkpoint(cancelled)?;
            let seat = Some((part.x, part.width));
            self.cell(output, data, index, (&part.cell, seat), &mut page)?;
        }
        Ok(page)
    }

    fn marks(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        index: usize,
        number: i64,
        page: &mut PlacedPage,
    ) -> Result<()> {
        let settings = data.print_settings();
        let source = &output.pages[index].page;
        let model = output.snapshot.model();
        let mut normal = model.default_format().clone();
        if model.plain_bold() {
            normal.bold = Some(true);
        }
        let values = banner::Page {
            values: self.values,
            number,
            pages: self.total,
            sheet: model.sheet(output.sheet).map_or("", |s| s.name.as_str()),
            locale: output.locale,
            system: model.calculation_settings().date_system,
            normal: &normal,
        };
        let banners = &settings.banners;
        let sides = banners.page(number, index);
        let picture = [&sides.header, &sides.footer]
            .iter()
            .flat_map(|banner| banner.sections.iter().flatten())
            .any(|run| run.item == BannerItem::Picture);
        if picture {
            self.omit(Location::Object(output.sheet))?;
        }
        let (width, height) = (source.width as i64, source.height as i64);
        let [left, right] = if banners.aligned {
            [
                settings.margins[3] as i64,
                width - settings.margins[1] as i64,
            ]
        } else {
            [DEFAULT_SIDE, width - DEFAULT_SIDE]
        };
        for (banner, footer) in [(&sides.header, false), (&sides.footer, true)] {
            let margin = banners.margins[usize::from(footer)] as i64;
            let band = banner::Band {
                left,
                right,
                edge: if footer { height - margin } else { margin },
                footer,
                percent: if banners.scaled { source.percent } else { 100 },
                printed: output.layout.printed(index).is_some(),
            };
            let placed = banner::place(banner, &values, &band, self.fonts, self.style)?;
            page.marks.extend(placed);
        }
        let style = text_style(self.style, &heading_format(model, self.fonts));
        // Headings in another font than the Normal one still name that one as missing.
        let named = model.default_format().font_family.as_deref();
        let mut missing = Vec::new();
        if data.print_settings().headings
            && named.is_some_and(|name| self.fonts.heading_family(name).is_some())
        {
            let normal = text_style(self.style, model.default_format());
            let sample = Paragraph::new(MAX_EMU as i64, normal.size_emu);
            let layout = self.fonts.layout("0", &normal, &[], &sample);
            missing = layout
                .map_err(|error| SheetError::Geometry(error.into()))?
                .issues;
        }
        let headings = output.layout.headings(data, index);
        let printed = output.layout.printed(index);
        let digit = if headings.is_empty() || printed.is_none() {
            None
        } else {
            let width = digit_width(self.fonts, &style, printed);
            Some(width.map_err(SheetError::Geometry)?)
        };
        for heading in headings {
            let mut mark = banner::label(&heading, (source.percent, digit), self.fonts, &style)?;
            mark.issues.extend(missing.iter().cloned());
            page.marks.push(mark);
        }

        Ok(())
    }

    fn drawings(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        index: usize,
        art: &mut BTreeMap<usize, (Arc<Artwork>, bool)>,
        page: &mut PlacedPage,
    ) -> Result<()> {
        for (number, drawing) in data.drawings().iter().enumerate() {
            if !drawing.printed {
                continue;
            }
            let frames = output.layout.drawing_frames(&page.source, drawing);
            if frames.is_empty() {
                continue;
            }
            let cells = output.layout.drawing_cells(data, &drawing.anchor);
            let (ink, whole) = match art.get(&number) {
                Some(ink) => ink.clone(),
                None => {
                    let size = output
                        .layout
                        .drawing_size(&drawing.anchor)
                        .unwrap_or([1.; 2]);
                    let made = Artwork::new(
                        ChartForm::Print,
                        &output.snapshot,
                        (output.sheet, number),
                        (size, None),
                        self.fonts,
                        self.style,
                    );
                    let made = made.inspect_err(|error| {
                        eprintln!("stage=sheet_drawing at={cells:?} code={error:?}");
                    });
                    let whole = made.as_ref().is_ok_and(Artwork::complete);
                    let ink = made.unwrap_or_else(|_| Artwork::missing(size));
                    let made = (Arc::new(ink), whole);
                    art.insert(number, made.clone());
                    made
                }
            };
            if !whole || drawing.partial {
                self.omit(Location::Cells(cells))?;
            }
            for [frame, clip] in frames {
                let factor = f64::from(output.pages[index].page.percent) / 100.;
                page.drawings.push(PlacedDrawing {
                    name: drawing.name.clone(),
                    alt_text: drawing.alt_text.clone(),
                    cells,
                    frame,
                    clip,
                    art: ink.clone(),
                    reach: reach(drawing, &frame, factor),
                });
            }
        }
        Ok(())
    }

    fn omit(&mut self, location: Location) -> Result<()> {
        if !self.allow_omissions {
            return Err(SheetError::Unsupported(location).into());
        }
        if !self.omissions.contains(&location) {
            self.omissions.push(location);
        }
        Ok(())
    }

    fn shape(
        &mut self,
        output: &SheetOutput,
        (cell, page): (&PrintedCell, usize),
        wrap: bool,
        text: TextFrame,
        value: Formatted,
    ) -> Result<Option<CellText>> {
        let conditional = (cell.conditional != RuleLook::default()).then_some(&cell.conditional);
        let frame = CellFrame {
            address: cell.address,
            conditional,
            wrap,
            text,
            printed: output.layout.printed(page),
        };
        shape_cell(
            output.snapshot.model(),
            &frame,
            value,
            self.fonts,
            self.style,
        )
        .map_err(|source| {
            eprintln!("stage=sheet_text at={:?} code={source:?}", cell.address);
            SheetError::Text(cell.address, source).into()
        })
    }

    fn cell(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        index: usize,
        // The second part places a cell of another page, whose text goes on over this one.
        (cell, seat): (&PrintedCell, Option<(i64, u64)>),
        page: &mut PlacedPage,
    ) -> Result<()> {
        let at = cell.address;
        let page_percent = output.pages[index].page.percent;
        let whole = |v: u64| (v * 100 / u64::from(page_percent)) as i64;
        let grid = data.grid();
        let alignment = grid
            .and_then(|g| g.look(at.row, at.column))
            .map(|look| look.alignment)
            .unwrap_or_default();
        let mut frame = TextFrame {
            size: [
                whole(seat.map_or(cell.rect.width, |(_, width)| width)),
                whole(cell.rect.height),
            ],
            reading: grid.and_then(|g| g.reading(at.row, at.column)),
            kind: cell.value.kind,
            right: stands_right(&cell.value.text),
            alignment,
            lead: cell.mark.as_ref().map_or(0, CellOverlay::lead),
            margins: Margins::plain(&alignment),
            line: output.layout.line(data, index, at.row, at.column),
        };
        if cell.mark.as_ref().is_some_and(|mark| mark.mark.hides_value) {
            return Ok(());
        }
        let mut area = cell.rect;
        if frame.alignment.horizontal == CellHorizontal::CenterAcross {
            area = across(output, data, index, at, area);
            frame.size[0] = whole(area.width);
        }
        let (x0, y0) = (seat.map_or(area.x as i64, |(x, _)| x), area.y as i64);
        let width = seat.map_or(area.width, |(_, width)| width) as i64;
        let height = area.height as i64;
        let kind = cell.value.kind;
        let wrap = grid.is_some_and(|g| g.is_wrapped(at.row, at.column));
        let Some(mut text) = self.shape(output, (cell, index), wrap, frame, cell.value.clone())?
        else {
            return Ok(());
        };
        if text.format.hidden == Some(true) {
            return Ok(());
        }
        frame.margins = text.margins;
        let room = frame.room();
        let mut cut = false;
        if kind == ValueKind::Number && natural(&text) > room && !frame.alignment.shrink {
            let Some((fitted, hashes)) = self.fit(output, data, (cell, index), frame, room)? else {
                self.truncated.push((page.physical, at));
                return Ok(());
            };
            text = fitted;
            cut = hashes;
        }
        if seat.is_none() {
            let issues = text.layout.issues.iter();
            self.issues.extend(issues.map(|issue| (at, issue.clone())));
        }
        let single = data
            .cell(at.row, at.column)
            .is_none_or(|c| c.row_span == 1 && c.column_span == 1);
        let need = natural(&text) + frame.size[0] - room;
        if seat.is_none() && frame.overflows() && !wrap && single && need > frame.size[0] {
            let over = scaled(need - frame.size[0], page_percent) as u64;
            let sides = match frame.leftward() {
                Some(true) => [over, 0],
                Some(false) => [0, over],
                None => [over.div_ceil(2); 2],
            };
            area = spill(output, data, index, at, sides, area);
        }
        let placement = place(&frame, &mut text.layout.lines, &text.value.text);
        let space = frame.underline_space(&placement);
        let runs = text.painted_runs();
        let lines = text.layout.lines;
        // One hundredth of a point absorbs the rounding of scaled track edges.
        const SLACK: i64 = 127;
        let turn = Rotation::new(placement.angle);
        // A text at an angle leaves its cell, as the sides of the cell do.
        let free = placement.angle != 0 && frame.alignment.rotation != 0;
        let free = output.layout.area(index).filter(|_| free);
        let clipped = free.is_none()
            && placement.lines.iter().any(|&(index, [x, y])| {
                let line = &lines[index];
                let factor = f64::from(placement.percent) / 100.;
                let corners = [
                    [0, -line.ascent],
                    [line.advance, -line.ascent],
                    [0, line.thickness - line.ascent],
                    [line.advance, line.thickness - line.ascent],
                ];
                corners.iter().any(|&[u, v]| {
                    let (dx, dy) = turn.apply(u as f64 * factor, v as f64 * factor, 0., 0.);
                    let left = (area.x as i64 - x0) * 100 / i64::from(page_percent);
                    let (x, y) = (x + dx.round() as i64 - left, y + dy.round() as i64);
                    x < -SLACK
                        || y < -SLACK
                        || x > whole(area.width) + SLACK
                        || y > frame.size[1] + SLACK
                })
            });
        let divided = output.layout.overhang(index, at);
        let whole = divided.is_some_and(|text| text.whole);
        if cut || clipped && seat.is_none() && !whole {
            self.truncated.push((page.physical, at));
        }
        let percent = u32::from(page_percent) * u32::from(placement.percent) / 100;
        let percent = percent.max(1) as u16;
        let angle = placement.angle;
        // Distances from the nearer edge keep both edges of a scaled cell exact.
        let near = |v: i64, size: i64, extent: i64| {
            if 2 * v > size {
                extent - scaled(size - v, page_percent)
            } else {
                scaled(v, page_percent)
            }
        };
        let mut placed: Vec<_> = placement
            .lines
            .into_iter()
            .map(|(index, [x, y])| {
                let origin = [
                    x0 + near(x, frame.size[0], width),
                    y0 + near(y, frame.size[1], height),
                ];
                (origin, lines[index].clone())
            })
            .collect();
        if divided.is_some() {
            // Every page of a divided text keeps the characters that it shows.
            let [left, right] = [area.x as i64, (area.x + area.width) as i64];
            for ([x, _], line) in &mut placed {
                let shown = line.clusters.iter().filter(|cluster| {
                    let start = *x + scaled(cluster.start, percent);
                    start < right && start + scaled(cluster.advance, percent) > left
                });
                line.clusters = shown.cloned().collect();
            }
        }
        highlight(
            &placed,
            &text.format.highlight_rgb,
            &text.runs,
            percent,
            angle,
            &area,
            page,
        );
        // Runs carry their own effective colors, unless the number format sets one for the cell.
        let own = text.value.color.and_then(|c| c.default_rgb()).is_none() && !text.runs.is_empty();
        page.texts.push(PlacedText {
            address: at,
            lines: placed,
            angle,
            percent,
            color: if own {
                [0; 3]
            } else {
                text.color.unwrap_or_default()
            },
            runs,
            text: text.value.text,
            space,
            clip: free.or_else(|| clipped.then_some(area)),
            passing: seat.is_some(),
        });
        Ok(())
    }

    /// A General number gives up decimals first. Any other number that does not fit shows hash signs.
    fn fit(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        (cell, page): (&PrintedCell, usize),
        frame: TextFrame,
        room: i64,
    ) -> Result<Option<(CellText, bool)>> {
        let at = cell.address;
        let locale = output.locale;
        let mut candidates = Vec::new();
        if data
            .number_format(at.row, at.column)
            .is_none_or(|code| code.eq_ignore_ascii_case("General"))
            && let CalculatedValue::Number(number) = shown(&output.snapshot, data, at)?.0
        {
            let failed = |error| SheetError::Format(at, error);
            for places in (0..=9).rev() {
                let rounded = round_number(number, places).map_err(failed)?;
                if rounded != 0. {
                    candidates.push(general(rounded, locale).map_err(failed)?);
                }
            }
            for places in (0..=5).rev() {
                let point = if places == 0 { "" } else { "." };
                let code = format!("0{point}{}E+00", "0".repeat(places));
                let shown = NumberFormat::parse(&code)
                    .and_then(|f| {
                        f.render(
                            &CalculatedValue::Number(number),
                            locale,
                            DateSystem::default(),
                        )
                    })
                    .map_err(failed)?;
                candidates.push(shown.text);
            }
        }
        let mut shown = |text: String| {
            let value = Formatted {
                text,
                fill: None,
                padding: Vec::new(),
                ..cell.value.clone()
            };
            self.shape(output, (cell, page), false, frame, value)
        };
        for text in candidates {
            if let Some(text) = shown(text)?
                && natural(&text) <= room
            {
                return Ok(Some((text, false)));
            }
        }
        let Some(hash) = shown("#".into())? else {
            return Ok(None);
        };
        let count = room / natural(&hash).max(1);
        if count == 0 {
            return Ok(None);
        }
        Ok(shown("#".repeat(count as usize))?.map(|text| (text, true)))
    }
}

/// Text continues over empty neighbors, up to the edge of its printed region. `sides` is what it needs
/// on the left and on the right.
fn spill(
    output: &SheetOutput,
    data: &Table,
    index: usize,
    at: CellAddress,
    sides: [u64; 2],
    mut area: PrintRect,
) -> PrintRect {
    let plan = &output.layout;
    let page = &output.pages[index];
    let rect = |column| plan.rect(index, at.row..at.row + 1, column..column + 1);
    let Some(region) = page
        .page
        .regions()
        .find(|r| r.rows.contains(&at.row) && r.columns.contains(&at.column))
    else {
        return area;
    };
    for (leftward, need) in [true, false].into_iter().zip(sides) {
        let ascending = leftward == plan.rtl();
        let mut column = at.column;
        let mut found = 0;
        while found < need {
            let next = if ascending {
                column.checked_add(1)
            } else {
                column.checked_sub(1)
            };
            let Some(next) = next.filter(|c| region.columns.contains(c)) else {
                break;
            };
            column = next;
            let neighbor = CellAddress { column, ..at };
            if !is_empty(&output.snapshot, data, neighbor) {
                break;
            }
            if let Some(space) = rect(column) {
                area.x = area.x.min(space.x);
                area.width += space.width;
                found += space.width;
            }
        }
    }
    area
}

/// The empty cells after the first one that share its centering.
fn across(
    output: &SheetOutput,
    data: &Table,
    index: usize,
    at: CellAddress,
    mut area: PrintRect,
) -> PrintRect {
    let end = output.pages[index]
        .page
        .regions()
        .find(|r| r.rows.contains(&at.row) && r.columns.contains(&at.column))
        .map_or(at.column + 1, |region| region.columns.end);
    let count = centered_columns(&output.snapshot, data, at, end);
    for column in at.column + 1..at.column + count {
        let next = output
            .layout
            .rect(index, at.row..at.row + 1, column..column + 1);
        if let Some(space) = next {
            area.x = area.x.min(space.x);
            area.width += space.width;
        }
    }
    area
}

fn highlight(
    lines: &[([i64; 2], LineBox)],
    base: &Option<[u8; 3]>,
    runs: &[TextFormat],
    percent: u16,
    angle: i32,
    area: &PrintRect,
    page: &mut PlacedPage,
) {
    // A highlight is an upright rectangle, which a free angle has no form for.
    if angle % QUARTER != 0 {
        return;
    }
    let limit = [
        area.x as i64,
        area.y as i64,
        (area.x + area.width) as i64,
        (area.y + area.height) as i64,
    ];
    for ([x, y], line) in lines {
        for cluster in &line.clusters {
            let at = cluster.bytes.start;
            let color = if runs.is_empty() {
                *base
            } else {
                runs.get(runs.partition_point(|run| run.bytes.end <= at))
                    .filter(|run| run.bytes.contains(&at))
                    .and_then(|run| run.format.highlight_rgb)
            };
            let Some(color) = color else {
                continue;
            };
            let along = [cluster.start, cluster.start + cluster.advance];
            let across = [-line.ascent, line.thickness - line.ascent];
            let [a, b] = along.map(|v| scaled(v, percent));
            let [c, d] = across.map(|v| scaled(v, percent));
            let [left, top, right, bottom] = match angle {
                0 => [x + a, y + c, x + b, y + d],
                QUARTER => [x - d, y + a, x - c, y + b],
                _ => [x + c, y - b, x + d, y - a],
            };
            let (left, top) = (left.max(limit[0]), top.max(limit[1]));
            let (right, bottom) = (right.min(limit[2]), bottom.min(limit[3]));
            if left < right && top < bottom {
                let rect = PrintRect {
                    x: left as u64,
                    y: top as u64,
                    width: (right - left) as u64,
                    height: (bottom - top) as u64,
                };
                page.fills.push((rect, color));
            }
        }
    }
}
