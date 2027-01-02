//! Print geometry is shared by preview and export, in EMUs from the oriented page's top left.
mod bands;
mod headings;
mod overhang;

use std::collections::BTreeMap;
use std::num::NonZeroU16;
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    CalculatedValue, CellAddress, CellKind, CellRange, DrawingAnchor, EditTarget, LineStyle,
    ModelError, Object, ObjectId, PrintArea, PrintOrder, SheetDrawing, SheetPrintSettings,
    SheetVisibility, Snapshot, Table, Transaction, Version, WorksheetGrid,
};
use eoc_render::{CellScene, EMU_PER_LOGICAL_PX, MAX_EMU, MergeIndex, Rect, RenderError};

use crate::drawings;
use crate::format::Locale;
use crate::grid::{
    Axis, CheckBoxes, ColumnMetrics, DEFAULT_ROW_HEIGHT, LinePlace, PRINTED_SHIFT, RowLines,
    printed_units, typed_lines,
};
use crate::surface::{self, CellOverlay, Track, Tracks};
use crate::workbook::table;
use headings::{FRAME_LINE, GRID_LINE, Heads};
pub use headings::{HeadingLabel, label_format as heading_format};
use overhang::Reach;
pub use overhang::{Overhang, Passing, Ruler};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PrintRect {
    pub x: u64,
    pub y: u64,
    pub width: u64,
    pub height: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PrintPage {
    /// Index of the original print area, or zero for automatic bounds.
    pub area: usize,
    pub width: u64,
    pub height: u64,
    pub percent: u16,
    pub rows: Range<u32>,
    pub columns: Range<u32>,
    pub repeat_rows: Option<Range<u32>>,
    pub repeat_columns: Option<Range<u32>>,
}

impl PrintPage {
    /// Disjoint source rectangles, including the title corner once. Hidden tracks have no rect.
    pub fn regions(&self) -> impl Iterator<Item = PrintArea> + '_ {
        self.repeat_rows
            .iter()
            .chain([&self.rows])
            .flat_map(move |rows| {
                self.repeat_columns
                    .iter()
                    .chain([&self.columns])
                    .map(move |columns| PrintArea {
                        rows: rows.clone(),
                        columns: columns.clone(),
                    })
            })
    }
}

#[derive(Clone, Debug)]
pub struct PrintPlan {
    version: Version,
    sheet: ObjectId,
    rtl: bool,
    margins: [u64; 4],
    heads: Heads,
    centered: [bool; 2],
    rows: Axis,
    columns: Axis,
    lines: Option<RowLines>,
    merges: Arc<MergeIndex>,
    pages: Vec<PrintPage>,
    overhangs: Vec<Overhang>,
}

/// Excel 16.0.20625 prints fills and lines 4/600 inch to the right of and below the edges that text
/// keeps to, at every scale of the page. Lines are 8/600 inch thick for each pixel, in whole units after
/// the scale. Hairlines are solid and always one unit, with a pen of 0.14 points along their middle. On a scaled page of a sheet from right to left they lie three
/// units to the left, except for gridlines and the lines of headings. See bench/office/excel_scale_lines.ps1 and excel_align_place.ps1.
fn settle(scene: &mut CellScene, percent: u16, rtl: bool) {
    const UNIT: u32 = 914_400 / 600;
    const PEN: u64 = 1778;
    let down = f64::from(4 * UNIT);
    let along = if rtl && percent != 100 {
        -f64::from(3 * UNIT)
    } else {
        down
    };
    let percent = u64::from(percent.max(1));
    // Widths are drawn at the scale of the page.
    let full = |units: u64| ((units * u64::from(UNIT) * 100 + percent / 2) / percent) as u32;
    let shift = |rect: &mut Rect, along: f64| {
        rect.left += along;
        rect.right += along;
        rect.top += down;
        rect.bottom += down;
    };
    let pixel = EMU_PER_LOGICAL_PX as u32;
    let thick = |emu: u32| {
        let pixels = 100 * u64::from(pixel);
        let units = (u64::from(emu) * 8 * percent + pixels / 2) / pixels;
        full(if emu == 0 { 0 } else { units.max(1) })
    };
    let moved = |[x, y]: [f64; 2]| [x + along, y + down];
    scene.origin = moved(scene.origin);
    for area in &mut scene.areas {
        shift(&mut area.rect, along);
        shift(&mut area.frame, along);
    }
    for shape in &mut scene.shapes {
        shift(&mut shape.clip, along);
        for corner in &mut shape.corners {
            *corner = moved(*corner);
        }
    }
    let mut lines = Vec::with_capacity(scene.lines.len());
    for mut line in scene.lines.drain(..) {
        let of_page = [GRID_LINE, FRAME_LINE].contains(&line.line);
        let along = if of_page { down } else { along };
        shift(&mut line.frame, along);
        shift(&mut line.clip, along);
        if line.line == FRAME_LINE {
            line.line.width_emu = full(8);
            line.joins = [full(8); 2];
            lines.push(line);
            continue;
        }
        let hair = line.line.style == LineStyle::Hair;
        // A crossing line of one pixel covers the end of a hairline, or is one itself.
        let thin = |join: u32| {
            if hair && join <= pixel {
                full(1)
            } else {
                thick(join)
            }
        };
        line.joins = line.joins.map(thin);
        if line.line == GRID_LINE || hair {
            line.line.style = LineStyle::Solid;
            line.line.width_emu = full(1);
            lines.push(line);
            line.line.width_emu = ((PEN * 100 + percent / 2) / percent) as u32;
        } else {
            line.line.width_emu = thick(line.line.width_emu);
        }
        lines.push(line);
    }
    scene.lines = lines;
    scene.paper = NonZeroU16::new(percent as u16);
}

impl PrintPlan {
    pub fn version(&self) -> Version {
        self.version
    }

    pub fn sheet(&self) -> ObjectId {
        self.sheet
    }

    /// Where the baseline of a cell lies, when the fonts of its row decide it.
    pub fn line(&self, table: &Table, page: usize, row: u32, column: u32) -> Option<LinePlace> {
        let region = self.merges.region(row, column);
        let last = region.map_or(row, |(rows, _)| rows.end - 1);
        let lines = self.lines.as_ref()?;
        let place = lines.place(table, [row, last], column);
        // Distances at full size hold the shift of the text, which does not follow the scale.
        let shift = self.printed(page).map_or(0, |percent| {
            let full = NonZeroU16::new(100).unwrap_or(percent);
            printed_units(PRINTED_SHIFT, percent) - printed_units(PRINTED_SHIFT, full)
        });
        let grid = table.grid();
        let wraps = grid.is_some_and(|grid| grid.is_wrapped(row, column));
        let pitch = self.printed(page).map_or(place.pitch, |percent| {
            let scale = 100 * printed_units(1, NonZeroU16::new(100).unwrap_or(percent));
            let units = (place.pitch * i64::from(percent.get()) + scale / 2) / scale;
            printed_units(units, percent)
        });
        Some(LinePlace {
            bottom: place.bottom - shift,
            top: place.top + shift,
            middle: place.middle + if wraps { shift } else { shift / 2 },
            pitch,
            last: place.last - shift,
            ..place
        })
    }

    pub fn rtl(&self) -> bool {
        self.rtl
    }

    pub fn pages(&self) -> &[PrintPage] {
        &self.pages
    }

    /// Where the cells of a page stand.
    pub fn area(&self, page: usize) -> Option<PrintRect> {
        let page = self.pages.get(page)?;
        let bounds = |tracks: surface::Tracks<'_>| {
            let edges = tracks
                .shown
                .iter()
                .flat_map(|track| [track.lead, track.trail]);
            let low = edges.clone().fold(f64::INFINITY, f64::min);
            (low as u64, (edges.fold(low, f64::max) - low) as u64)
        };
        let (x, width) = bounds(self.tracks(page, &self.columns, true));
        let (y, height) = bounds(self.tracks(page, &self.rows, false));
        Some(PrintRect {
            x,
            y,
            width,
            height,
        })
    }

    /// Zero-based page. The whole range must be inside one printed region with a visible anchor.
    pub fn rect(&self, page: usize, rows: Range<u32>, columns: Range<u32>) -> Option<PrintRect> {
        let page = self.pages.get(page)?;
        let x = self.span(page, columns, true)?;
        let y = self.span(page, rows, false)?;
        let [left, top] = self.origin(page);
        Some(PrintRect {
            x: if self.rtl {
                left - x.end
            } else {
                left + x.start
            },
            y: top + y.start,
            width: x.end - x.start,
            height: y.end - y.start,
        })
    }

    fn span(&self, page: &PrintPage, selected: Range<u32>, level: bool) -> Option<Range<u64>> {
        let (axis, body, title, head) = if level {
            (
                &self.columns,
                &page.columns,
                &page.repeat_columns,
                self.heads.size[0],
            )
        } else {
            (
                &self.rows,
                &page.rows,
                &page.repeat_rows,
                self.heads.size[1],
            )
        };
        span(axis, body, title.as_ref(), selected, page.percent, head)
    }

    /// Where the headings or the first cells start. A mirrored sheet starts at the right.
    fn origin(&self, page: &PrintPage) -> [u64; 2] {
        let [top, right, bottom, left] = self.margins;
        let shift = |level: bool, paper: u64, margins: u64| {
            let (axis, body, title, head) = if level {
                (
                    &self.columns,
                    &page.columns,
                    &page.repeat_columns,
                    self.heads.size[0],
                )
            } else {
                (
                    &self.rows,
                    &page.rows,
                    &page.repeat_rows,
                    self.heads.size[1],
                )
            };
            let size = |range: &Range<u32>| axis.edge(range.end) - axis.edge(range.start);
            let whole = head + size(body) + title.as_ref().map_or(0, size);
            let used = (whole * u64::from(page.percent)).div_ceil(100);
            if !self.centered[usize::from(!level)] {
                return 0;
            }
            let middle = (paper - margins).saturating_sub(used) / 2;
            if self.lines.is_none() {
                return middle;
            }
            // Excel puts it eight units before the middle. See bench/office/excel_centered.ps1.
            let units = (middle + headings::UNIT / 2) / headings::UNIT;
            units.saturating_sub(8) * headings::UNIT
        };
        let x = shift(true, page.width, left + right);
        let y = shift(false, page.height, top + bottom);
        [
            if self.rtl {
                page.width - right - x
            } else {
                left + x
            },
            top + y,
        ]
    }

    fn tracks<'a>(&self, page: &PrintPage, axis: &'a Axis, level: bool) -> Tracks<'a> {
        let (body, title) = if level {
            (&page.columns, page.repeat_columns.as_ref())
        } else {
            (&page.rows, page.repeat_rows.as_ref())
        };
        let start = self.origin(page)[usize::from(!level)];
        let mirror = level && self.rtl;
        let mut shown = Vec::new();
        for part in title.into_iter().chain([body]) {
            for ordinal in axis.before(part.start)..axis.before(part.end) {
                let index = axis.index(ordinal);
                let Some(extent) = self.span(page, index..index + 1, level) else {
                    continue;
                };
                let [lead, trail] = [extent.start, extent.end].map(|v| {
                    if mirror {
                        (start - v) as f64
                    } else {
                        (start + v) as f64
                    }
                });
                shown.push(Track { index, lead, trail });
            }
        }
        let scale = f64::from(page.percent) / 100.;
        let inside = shown
            .first()
            .is_some_and(|track| track.lead == if mirror { page.width as f64 } else { 0. });
        Tracks {
            axis,
            scale: if mirror { -scale } else { scale },
            shown,
            around: [None; 2],
            inside,
            settled: self.lines.is_some(),
        }
    }

    /// Fills and borders of one page in page EMUs. Rule fills cover the cell's own fill.
    pub fn scene(
        &self,
        snapshot: &Snapshot,
        page: usize,
        boxes: &CheckBoxes,
        conditional: impl FnMut(u32, u32) -> Option<CellOverlay>,
    ) -> Result<CellScene, RenderError> {
        if snapshot.version() != self.version {
            return Err(RenderError::StaleFrame);
        }
        let data = table(snapshot.model(), self.sheet)?;
        let page = self.pages.get(page).ok_or(RenderError::InvalidGrid)?;
        let settings = data.print_settings();
        let rows = self.tracks(page, &self.rows, false);
        let columns = self.tracks(page, &self.columns, true);
        let line = settings.gridlines.then_some(GRID_LINE);
        let tables = snapshot.model().table_looks(data);
        let ink = (boxes, [0; 3]);
        let tracks = [&rows, &columns];
        let merges = &self.merges;
        let mut scene = surface::scene(data, &tables, merges, tracks, line, ink, conditional)?;
        if settings.gridlines || settings.headings {
            scene.lines.extend(self.frame_lines(page));
        }
        if self.lines.is_some() {
            settle(&mut scene, page.percent, self.rtl);
        }
        Ok(scene)
    }

    /// Cells below a drawing of this worksheet.
    pub fn drawing_cells(&self, data: &Table, anchor: &DrawingAnchor) -> CellRange {
        drawings::cells(data, self.sheet, &self.rows, &self.columns, anchor)
    }

    /// The extent of a drawing in sheet EMUs, or None between hidden tracks.
    pub fn drawing_size(&self, anchor: &DrawingAnchor) -> Option<[f64; 2]> {
        let frame = drawings::frame(&self.rows, &self.columns, anchor)?;
        Some([frame.right - frame.left, frame.bottom - frame.top])
    }

    /// Where a page shows a drawing, once for each printed region: the frame and the region.
    pub fn drawing_frames(&self, page: &PrintPage, drawing: &SheetDrawing) -> Vec<[Rect; 2]> {
        let Some(frame) = drawings::frame(&self.rows, &self.columns, &drawing.anchor) else {
            return Vec::new();
        };
        let factor = f64::from(page.percent) / 100.;
        let mut found = Vec::new();
        for region in page.regions() {
            let (Some(x), Some(y)) = (
                self.span(page, trimmed(&self.columns, &region.columns), true),
                self.span(page, trimmed(&self.rows, &region.rows), false),
            ) else {
                continue;
            };
            let [left, top] = self.origin(page);
            let start = [&self.columns, &self.rows]
                .into_iter()
                .zip([&region.columns, &region.rows])
                .map(|(axis, range)| axis.edge(range.start) as f64);
            let [sx, sy] = [0, 1].map(|i| start.clone().nth(i).unwrap_or(0.));
            let shown = |a: f64, b: f64| {
                if self.rtl {
                    [left as f64 - b, left as f64 - a]
                } else {
                    [left as f64 + a, left as f64 + b]
                }
            };
            let place =
                |v: f64, from: f64, span: &Range<u64>| span.start as f64 + (v - from) * factor;
            let [fl, fr] = shown(place(frame.left, sx, &x), place(frame.right, sx, &x));
            let [rl, rr] = shown(x.start as f64, x.end as f64);
            let placed = Rect {
                left: fl,
                top: top as f64 + place(frame.top, sy, &y),
                right: fr,
                bottom: top as f64 + place(frame.bottom, sy, &y),
            };
            let limit = Rect {
                left: rl,
                top: (top + y.start) as f64,
                right: rr,
                bottom: (top + y.end) as f64,
            };
            let reach = drawings::reach(drawing, &placed, factor);
            if reach.left < limit.right
                && limit.left < reach.right
                && reach.top < limit.bottom
                && limit.top < reach.bottom
            {
                found.push([placed, limit]);
            }
        }
        found
    }
}

// The range without hidden tracks at its start, which have no place on the page.
fn trimmed(axis: &Axis, range: &Range<u32>) -> Range<u32> {
    let first = axis.before(range.start);
    if first < axis.before(range.end) {
        axis.index(first)..range.end
    } else {
        range.clone()
    }
}

/// The letters of a column, counted from 0.
pub(crate) fn letters(column: u32) -> String {
    let mut rest = column + 1;
    let mut name = Vec::new();
    while rest > 0 {
        rest -= 1;
        name.push(char::from(b'A' + (rest % 26) as u8));
        rest /= 26;
    }
    name.iter().rev().collect()
}

fn span(
    axis: &Axis,
    body: &Range<u32>,
    title: Option<&Range<u32>>,
    selected: Range<u32>,
    percent: u16,
    head: u64,
) -> Option<Range<u64>> {
    if selected.is_empty() || axis.edge(selected.start) == axis.edge(selected.start + 1) {
        return None;
    }
    let inside = |r: &Range<u32>| r.start <= selected.start && selected.end <= r.end;
    let (start, offset) = if inside(body) {
        (
            body.start,
            title.map_or(0, |t| axis.edge(t.end) - axis.edge(t.start)),
        )
    } else if let Some(t) = title
        && inside(t)
    {
        (t.start, 0)
    } else {
        return None;
    };
    // Scale shared edges just once, so adjacent cells never accumulate rounding errors.
    let edge = |index| {
        (u64::from(percent) * (head + offset + axis.edge(index) - axis.edge(start)) + 50) / 100
    };
    let extent = edge(selected.start)..edge(selected.end);
    (!extent.is_empty()).then_some(extent)
}

pub fn set_settings(
    tx: &mut Transaction<'_>,
    sheet: ObjectId,
    settings: SheetPrintSettings,
) -> Result<(), ModelError> {
    tx.model().check_complete()?;
    tx.model().check_edit_target(EditTarget::Object(sheet))?;
    let mut next = table(tx.model(), sheet)?.clone();
    next.set_print_settings(settings)
        .map_err(|_| ModelError::InvalidLocation)?;
    tx.replace(sheet, Object::Table(next))
}

/// Calls `add` with the rows and columns of everything that Excel 16.0.20625 prints without a print area. The
/// flags tell a look of whole rows and one of whole columns, which print only beside other content.
/// See bench/office/excel_used.ps1.
fn contents(
    snapshot: &Snapshot,
    plan: &PrintPlan,
    data: &Table,
    add: &mut dyn FnMut(Range<u32>, Range<u32>, [bool; 2]),
) {
    let mut one = |r: u32, c: u32| add(r..r + 1, c..c + 1, [false; 2]);
    for (at, value) in snapshot.results_in(plan.sheet, 0..data.rows(), 0..data.columns()) {
        if *value != CalculatedValue::Blank {
            one(at.row, at.column);
        }
    }
    for (at, _) in snapshot
        .model()
        .formula_caches_in(plan.sheet, 0..data.rows())
    {
        one(at.row, at.column);
    }
    for spark in &data.annotations().sparklines {
        one(spark.anchor.row, spark.anchor.column);
    }
    for ((r, c), cell) in data.cells() {
        let merged = cell.row_span > 1 || cell.column_span > 1;
        if merged || data.cell_kind(r, c) != CellKind::Blank || cell.style.is_some() {
            add(r..r + cell.row_span, c..c + cell.column_span, [false; 2]);
        }
    }
    for table in data.structured_tables() {
        let styled = table.appearance.as_ref().is_some_and(|a| a.name.is_some());
        if styled && !table.rows.is_empty() && !table.column_range().is_empty() {
            add(table.rows.clone(), table.column_range(), [false; 2]);
        }
    }
    if let Some(grid) = data.grid() {
        for (rows, columns, look) in grid.looks().filter(|(_, _, look)| look.is_visible()) {
            // A look that reaches the last row or column formats whole tracks.
            let whole = [
                (rows.start, data.columns() - 1),
                (data.rows() - 1, columns.start),
            ];
            let whole = whole.map(|(r, c)| grid.look(r, c) == Some(&**look));
            add(rows, columns, whole);
        }
    }
    for drawing in data.drawings().iter().filter(|drawing| drawing.printed) {
        if drawings::frame(&plan.rows, &plan.columns, &drawing.anchor).is_some() {
            let area =
                drawings::cells(data, plan.sheet, &plan.rows, &plan.columns, &drawing.anchor);
            add(
                area.first_row..area.first_row + area.row_count,
                area.first_column..area.first_column + area.column_count,
                [false; 2],
            );
        }
    }
}

/// Everything from the first cell to the last one with content.
fn used_area(snapshot: &Snapshot, plan: &PrintPlan, data: &Table) -> Option<PrintArea> {
    let mut bounds: Option<PrintArea> = None;
    let mut wide = 0;
    let hidden = |axis: &Axis, index: u32| axis.edge(index) == axis.edge(index + 1);
    contents(snapshot, plan, data, &mut |rows, columns, whole| {
        if whole != [false; 2] {
            // Whole columns still print beside the content, whole rows do not.
            if whole == [false, true] && rows.start == 0 {
                wide = wide.max(columns.end);
            }
            return;
        }
        for (r, c) in [(rows.start, columns.start), (rows.end - 1, columns.end - 1)] {
            if hidden(&plan.rows, r) || hidden(&plan.columns, c) {
                continue;
            }
            let area = bounds.get_or_insert(PrintArea {
                rows: 0..0,
                columns: 0..0,
            });
            area.rows.end = area.rows.end.max(r + 1);
            area.columns.end = area.columns.end.max(c + 1);
        }
    });
    if let Some(area) = &mut bounds {
        area.columns.end = area.columns.end.max(wide);
    }
    bounds
}

/// How many pages remain without the empty ones at the end, which Excel leaves out where it has found the area
/// itself. Empty pages between others stay. See bench/office/excel_empty_pages.ps1.
fn filled_pages(snapshot: &Snapshot, plan: &PrintPlan, data: &Table) -> usize {
    let bodies = |body: fn(&PrintPage) -> &Range<u32>| {
        let mut bodies: Vec<_> = plan.pages.iter().map(|page| body(page).clone()).collect();
        bodies.sort_unstable_by_key(|body| body.start);
        bodies.dedup();
        bodies
    };
    let (down, over) = (bodies(|page| &page.rows), bodies(|page| &page.columns));
    let order = data.print_settings().order;
    let last = |bodies: &[Range<u32>], range: &Range<u32>| {
        let before = bodies.partition_point(|body| body.start < range.end);
        before
            .checked_sub(1)
            .filter(|&last| bodies[last].end > range.start)
    };
    let mut count = 0;
    let mut add = |rows: Range<u32>, columns: Range<u32>, _: [bool; 2]| {
        if let (Some(row), Some(column)) = (last(&down, &rows), last(&over, &columns)) {
            let index = match order {
                PrintOrder::DownThenOver => column * down.len() + row,
                PrintOrder::OverThenDown => row * over.len() + column,
            };
            count = count.max(index + 1);
        }
    };
    contents(snapshot, plan, data, &mut add);
    for text in &plan.overhangs {
        add(
            text.cell.row..text.cell.row + 1,
            text.columns.clone(),
            [false; 2],
        );
    }
    count
}

pub fn paginate(
    snapshot: &Snapshot,
    sheet: ObjectId,
    page_limit: usize,
) -> Result<PrintPlan, RenderError> {
    plan(snapshot, sheet, page_limit, &ColumnMetrics::default(), None)
}

/// Pages whose columns have the widths of the workbook's default font on paper, and that go on as far
/// as the texts reach.
pub fn paginate_measured(
    snapshot: &Snapshot,
    sheet: ObjectId,
    page_limit: usize,
    locale: Locale,
    ruler: &mut Ruler<'_>,
) -> Result<PrintPlan, RenderError> {
    let metrics = ruler.metrics;
    plan(snapshot, sheet, page_limit, metrics, Some((locale, ruler)))
}

fn plan(
    snapshot: &Snapshot,
    sheet: ObjectId,
    page_limit: usize,
    metrics: &ColumnMetrics,
    texts: Option<(Locale, &mut Ruler<'_>)>,
) -> Result<PrintPlan, RenderError> {
    let model = snapshot.model();
    model.check_complete()?;
    let data = table(model, sheet)?;
    let settings = data.print_settings();
    let default = WorksheetGrid::default();
    let grid = data.grid().unwrap_or(&default);
    let mut plan = PrintPlan {
        version: snapshot.version(),
        sheet,
        rtl: grid.rtl,
        margins: settings.margins,
        heads: Heads::default(),
        centered: settings.centered,
        rows: Axis::default(),
        columns: Axis::default(),
        lines: None,
        merges: Arc::new(MergeIndex::new(data)?),
        pages: Vec::new(),
        overhangs: Vec::new(),
    };
    if !settings.print
        || model
            .sheet(sheet)
            .is_some_and(|s| s.visibility != SheetVisibility::Visible)
    {
        return Ok(plan);
    }
    if settings.paper.width.max(settings.paper.height) > MAX_EMU {
        return Err(RenderError::InvalidGeometry);
    }
    plan.columns = Axis::columns(model, data, &grid.columns, metrics.standard(), metrics)?;
    let mut reach = texts.map(|(locale, ruler)| Reach {
        snapshot,
        data,
        sheet,
        locale,
        columns: plan.columns.clone(),
        printed: metrics.rows.as_ref().and(NonZeroU16::new(100)),
        ruler,
        beyond: BTreeMap::new(),
    });
    if let Some(rows) = &metrics.rows {
        let lines = rows.rows(data, &mut |data, row, column| match &mut reach {
            Some(reach) => reach.lines((row, column)),
            None => Ok(typed_lines(data, row, column)),
        })?;
        plan.lines = Some(lines);
    }
    plan.rows = Axis::rows(
        data.rows(),
        &grid.rows,
        DEFAULT_ROW_HEIGHT,
        plan.lines.as_ref(),
    )?;
    let mut used;
    let areas = if settings.areas.is_empty() {
        used = used_area(snapshot, &plan, data);
        if let (Some(area), Some(reach)) = (&mut used, &mut reach) {
            area.columns.end = reach.end(area, &plan.rows)?;
        }
        used.as_slice()
    } else {
        settings.areas.as_slice()
    };
    let mut heads = BTreeMap::new();
    if settings.headings {
        let last = areas.iter().map(|area| area.rows.end).max().unwrap_or(1);
        let ruler = reach.as_mut().filter(|_| plan.lines.is_some());
        let ruler = ruler.map(|reach| &mut *reach.ruler);
        heads = headings::sizes(model, settings.scale, last, ruler)?;
    }
    let heads = |percent: u16| heads.get(&percent).copied().unwrap_or_default();
    let tracks = [&plan.rows, &plan.columns];
    let exact = plan.lines.is_some();
    (plan.pages, [plan.rows, plan.columns]) =
        bands::pages(tracks, settings, areas, &heads, page_limit, exact)?;
    plan.heads = plan
        .pages
        .first()
        .map_or(Heads::default(), |page| heads(page.percent));
    if let Some(reach) = &mut reach {
        if exact && let Some(page) = plan.pages.first() {
            // Widths change a little with the scale, and with them what fits into a cell.
            reach.printed = NonZeroU16::new(page.percent);
            reach.columns = plan.columns.clone();
            reach.beyond.clear();
        }
        for (index, area) in areas.iter().enumerate() {
            let found = reach.across(index, area, (&plan.pages, &plan.rows))?;
            plan.overhangs.extend(found);
        }
        plan.overhangs.sort_unstable_by_key(Overhang::key);
    }
    if settings.areas.is_empty() {
        let count = filled_pages(snapshot, &plan, data);
        plan.pages.truncate(count);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc_model::{BorderLine, LineStyle};
    use eoc_render::{CellLine, LineRun};

    /// Units of hair, thin, medium and thick lines that Excel 16.0.20625 printed at each percentage.
    const LINES: [(u16, [u64; 4]); 7] = [
        (100, [1, 8, 16, 24]),
        (110, [1, 9, 18, 26]),
        (130, [1, 10, 21, 31]),
        (90, [1, 7, 14, 22]),
        (75, [1, 6, 12, 18]),
        (63, [1, 5, 10, 15]),
        (50, [1, 4, 8, 12]),
    ];

    #[test]
    fn lines_and_offsets_of_a_scaled_page_are_those_of_excel() {
        const UNIT: u64 = 914_400 / 600;
        for (percent, widths) in LINES {
            let rect = Rect {
                left: 0.,
                top: 0.,
                right: 100.,
                bottom: 100.,
            };
            let weights = [
                (1, LineStyle::Hair),
                (1, LineStyle::Solid),
                (2, LineStyle::Solid),
                (3, LineStyle::Solid),
            ];
            let lines = weights.map(|(pixels, style)| CellLine {
                run: LineRun::Horizontal,
                frame: rect,
                clip: rect,
                line: BorderLine {
                    width_emu: pixels * EMU_PER_LOGICAL_PX as u32,
                    style,
                    rgb: [0; 3],
                },
                joins: [0; 2],
                inside: false,
            });
            let mut scene = CellScene {
                lines: lines.into(),
                ..CellScene::default()
            };
            settle(&mut scene, percent, false);
            let pen = scene.lines.remove(1).line;
            assert_eq!((pen.width_emu * u32::from(percent) + 50) / 100, 1778);
            assert!(
                scene
                    .lines
                    .iter()
                    .all(|line| line.line.style == LineStyle::Solid)
            );
            for (line, units) in scene.lines.iter().zip(widths) {
                let drawn = u64::from(line.line.width_emu) * u64::from(percent);
                assert!(
                    drawn.abs_diff(units * UNIT * 100) <= 100,
                    "{percent} {units}"
                );
                assert_eq!(line.frame.left, (4 * UNIT) as f64);
            }
        }
    }
}
