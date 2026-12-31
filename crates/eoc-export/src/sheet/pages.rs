//! Worksheet text placed once in page EMUs, so every resolution shows the same characters.
use eoc_model::memory::Scope;
use eoc_model::{
    CalculatedValue, CellAddress, CellDirection, CellKind, CellRange, ConditionalStyle,
    DiagnosticKind, Location, ObjectId, Snapshot, Table, TextFormat, Version,
};
use eoc_render::{DevicePoint, GlyphCanvas, ImagePage};
use eoc_table::format::{DateSystem, Formatted, NumberFormat, ValueKind, general, round_number};
use eoc_table::grid::{CELL_INSET, CellFrame, CellText, shape_cell};
use eoc_table::print::{PrintPage, PrintRect};
use eoc_table::workbook::table;
use eoc_text::{FontIssue, Fonts, LineBox, TextStyle};

use super::{PrintedCell, PrintedPage, SheetError, SheetOutput, value};
use crate::image::{PageError, Resolution, Result, checkpoint, snap};
use crate::{PageSelection, PdfError, PdfFile, PdfOptions};

const QUARTER: i32 = 90 * 60_000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SheetOptions {
    pub style: TextStyle,
    /// Continue without content that has no printed form. It stays listed in `omissions`.
    pub allow_omissions: bool,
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
    /// Present only when the text exceeds the space available to it.
    pub clip: Option<PrintRect>,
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
    /// Cell fills followed by text highlights, in paint order.
    pub fills: Vec<(PrintRect, [u8; 3])>,
    pub texts: Vec<PlacedText>,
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
}

struct Placer<'f, 's> {
    fonts: &'f mut Fonts,
    style: &'s TextStyle,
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
    let sparklines = data.annotations().sparklines.iter().map(|spark| {
        Location::Cells(CellRange {
            table: sheet,
            first_row: spark.anchor.row,
            first_column: spark.anchor.column,
            row_count: 1,
            column_count: 1,
        })
    });
    let unsupported = output
        .snapshot
        .model()
        .diagnostics()
        .filter(|d| {
            d.kind == DiagnosticKind::UnsupportedObject && d.location.object() == Some(sheet)
        })
        .map(|d| d.location.clone());
    sparklines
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
            issues: Vec::new(),
            truncated: Vec::new(),
        };
        let mut pages = Vec::new();
        let mut missing = Vec::new();
        let mut first = 0;
        for output in outputs {
            let end = first + output.pages.len();
            let mut chosen = Vec::new();
            while let Some(index) = picks.next_if(|&i| i < end) {
                chosen.push(index - first);
            }
            if !chosen.is_empty() {
                let data =
                    table(output.snapshot.model(), output.sheet).map_err(SheetError::Model)?;
                let sources: Vec<_> = chosen.iter().map(|&i| &output.pages[i]).collect();
                let lost = omissions(output, data, &sources);
                if !options.allow_omissions
                    && let Some(location) = lost.first()
                {
                    return Err(SheetError::Unsupported(location.clone()).into());
                }
                missing.extend(lost);
                for index in chosen {
                    let physical = (first + index) as u32 + 1;
                    pages.push(placer.page(output, data, index, physical, cancelled)?);
                }
            }
            first = end;
        }
        let Placer {
            fonts,
            issues,
            truncated,
            ..
        } = placer;
        Ok(Self {
            snapshot: snapshot.clone(),
            scope: snapshot.scope(),
            fonts,
            pages,
            issues,
            truncated,
            omissions: missing,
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

    /// Physical pages and cells whose text does not fit, including numbers replaced by hash signs.
    pub fn truncated(&self) -> &[(u32, CellAddress)] {
        &self.truncated
    }

    pub fn omissions(&self) -> &[Location] {
        &self.omissions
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
        crate::pdf::sheet::encode(self, options, cancelled).inspect_err(|code| {
            eprintln!(
                "stage=pdf version={:?} pages={} code={code:?}",
                self.version(),
                self.pages.len()
            );
        })
    }

    pub(crate) fn render(
        &self,
        index: usize,
        resolution: Resolution,
        background: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        let page = self.pages.get(index).ok_or(PageError::InvalidPage)?;
        let (width, height) = resolution.page([page.width, page.height])?;
        let scale = resolution.scale();
        let mut canvas = GlyphCanvas::filled(width, height, background)?;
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
            for ([x, y], line) in &item.lines {
                strip.as_mut().unwrap_or(&mut canvas).styled_line(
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
        let mut page = PlacedPage {
            physical,
            sheet: output.sheet,
            width: source.page.width,
            height: source.page.height,
            source: source.page.clone(),
            fills: source
                .cells
                .iter()
                .filter_map(|cell| Some((cell.rect, cell.conditional.fill_rgb?)))
                .collect(),
            texts: Vec::new(),
        };
        for cell in &source.cells {
            checkpoint(cancelled)?;
            self.cell(output, data, index, cell, &mut page)?;
        }
        Ok(page)
    }

    #[expect(clippy::too_many_arguments)]
    fn shape(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        cell: &PrintedCell,
        wrap: bool,
        direction: CellDirection,
        extent: i64,
        value: Formatted,
    ) -> Result<Option<CellText>> {
        let conditional =
            (cell.conditional != ConditionalStyle::default()).then_some(&cell.conditional);
        let frame = CellFrame {
            address: cell.address,
            conditional,
            wrap,
            direction,
            extent,
        };
        shape_cell(
            output.snapshot.model(),
            data,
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
        cell: &PrintedCell,
        page: &mut PlacedPage,
    ) -> Result<()> {
        let at = cell.address;
        let percent = output.pages[index].page.percent;
        let whole = |v: u64| (v * 100 / u64::from(percent)) as i64;
        let (width, height) = (whole(cell.rect.width), whole(cell.rect.height));
        let grid = data.grid();
        let direction = grid
            .map(|g| g.direction(at.row, at.column))
            .unwrap_or_default();
        let level = matches!(
            direction,
            CellDirection::LeftToRight | CellDirection::RightToLeft
        );
        let extent = if level { width } else { height };
        let kind = cell.value.kind;
        // Wrapping applies to text only. A broken number could be read as two values.
        let wrap = kind == ValueKind::Text && grid.is_some_and(|g| g.is_wrapped(at.row, at.column));
        let Some(mut text) = self.shape(
            output,
            data,
            cell,
            wrap,
            direction,
            extent,
            cell.value.clone(),
        )?
        else {
            return Ok(());
        };
        if text.format.hidden == Some(true) {
            return Ok(());
        }
        let room = (extent - 2 * CELL_INSET).max(0);
        let mut cut = false;
        if kind == ValueKind::Number && natural(&text) > room {
            let Some((fitted, hashes)) = self.fit(output, data, cell, direction, extent, room)?
            else {
                self.truncated.push((page.physical, at));
                return Ok(());
            };
            text = fitted;
            cut = hashes;
        }
        self.issues
            .extend(text.layout.issues.iter().map(|issue| (at, issue.clone())));
        let need = natural(&text) + 2 * CELL_INSET;
        let mut area = cell.rect;
        let single = data
            .cell(at.row, at.column)
            .is_none_or(|c| c.row_span == 1 && c.column_span == 1);
        if level && kind == ValueKind::Text && !wrap && single && need > extent {
            let need = scaled(need, percent) as u64;
            area = spill(output, data, index, at, direction, need, area);
        }
        let lines = text.layout.lines;
        let total: i64 = lines.iter().map(|line| line.thickness).sum();
        // One hundredth of a point absorbs the rounding of scaled track edges.
        const SLACK: i64 = 127;
        let (along, across) = if level {
            (whole(area.width), height)
        } else {
            (height, width)
        };
        let clipped = need > along + SLACK || total > across + SLACK;
        if cut || clipped {
            self.truncated.push((page.physical, at));
        }
        let rect = cell.rect;
        let (x0, y0) = (rect.x as i64, rect.y as i64);
        let (x1, y1) = (x0 + rect.width as i64, y0 + rect.height as i64);
        let angle = match direction {
            CellDirection::TopToBottom => QUARTER,
            CellDirection::BottomToTop => -QUARTER,
            _ => 0,
        };
        // ECMA-376-1 §§18.8.1 and 18.18.40. General alignment follows the value and sits at the bottom.
        let top = if level { (height - total).max(0) } else { 0 };
        let placed: Vec<_> = lines
            .into_iter()
            .map(|line| {
                let baseline = scaled(top + line.offset + line.ascent, percent);
                let inset = scaled(CELL_INSET, percent);
                let advance = scaled(line.advance, percent);
                let origin = match (direction, kind) {
                    (CellDirection::TopToBottom, _) => [x1 - baseline, y0 + inset],
                    (CellDirection::BottomToTop, _) => [x0 + baseline, y1 - inset],
                    (_, ValueKind::Boolean | ValueKind::Error) => {
                        [x0 + (x1 - x0 - advance) / 2, y0 + baseline]
                    }
                    (_, ValueKind::Number) | (CellDirection::RightToLeft, _) => {
                        [x1 - inset - advance, y0 + baseline]
                    }
                    _ => [x0 + inset, y0 + baseline],
                };
                (origin, line)
            })
            .collect();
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
            text: text.value.text,
            lines: placed,
            angle,
            percent,
            color: if own {
                [0; 3]
            } else {
                text.color.unwrap_or_default()
            },
            runs: if own { text.runs } else { Vec::new() },
            clip: clipped.then_some(area),
        });
        Ok(())
    }

    /// A General number gives up decimals first. Any other number that does not fit shows hash signs.
    fn fit(
        &mut self,
        output: &SheetOutput,
        data: &Table,
        cell: &PrintedCell,
        direction: CellDirection,
        extent: i64,
        room: i64,
    ) -> Result<Option<(CellText, bool)>> {
        let at = cell.address;
        let locale = output.locale;
        let mut candidates = Vec::new();
        if data
            .number_format(at.row, at.column)
            .is_none_or(|code| code.eq_ignore_ascii_case("General"))
            && let CalculatedValue::Number(number) = value(&output.snapshot, data, at)?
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
            self.shape(output, data, cell, false, direction, extent, value)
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

/// Text continues over empty neighbors, up to the edge of its printed region.
fn spill(
    output: &SheetOutput,
    data: &Table,
    index: usize,
    at: CellAddress,
    direction: CellDirection,
    need: u64,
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
    let leftward = direction == CellDirection::RightToLeft;
    let ascending = leftward == plan.rtl();
    let mut column = at.column;
    while area.width < need {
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
        let empty = data.cell_kind(at.row, column) == CellKind::Blank
            && data
                .cell(at.row, column)
                .is_none_or(|c| c.row_span == 1 && c.column_span == 1)
            && data.is_anchor(at.row, column)
            && output
                .snapshot
                .result(neighbor)
                .is_none_or(|v| *v == CalculatedValue::Blank);
        if !empty {
            break;
        }
        if let Some(space) = rect(column) {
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
