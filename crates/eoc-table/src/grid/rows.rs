//! Row heights and baselines that follow the fonts of a row, as Microsoft Excel 16.0.20625 lays them
//! out. tests/excel/look/rows.tsv and baselines.tsv hold its answers.
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::num::{NonZeroU16, NonZeroU32};
use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    CellDirection, CellVertical, Format, GridTracks, Model, Object, Table, Underline, WorksheetGrid,
};
use eoc_render::text_style;
use eoc_text::{Fonts, PixelMetrics, TextStyle, printed_twips};

use super::{RenderError, Result};

const EMU_PER_INCH: u64 = 914_400;
/// Excel lays pages out in units of this resolution.
const PAPER: u32 = 600;
/// Space beside the text box on paper, in units.
const PAPER_GAP: u32 = 8;
/// Hundredths of a point.
const USUAL_SIZE: u32 = 1100;
/// No row is higher.
const HIGHEST: u32 = 40_950;

/// The properties that a height depends on.
type Key = (Option<String>, Option<NonZeroU32>, bool, bool, Underline);

#[derive(Clone, Copy, Debug, PartialEq)]
struct FontRow {
    /// Screen pixels above and below the baseline.
    above: u32,
    below: u32,
    output: PixelMetrics,
}

fn apart(metrics: &PixelMetrics) -> u32 {
    metrics.ascent.saturating_sub(metrics.em)
}

/// How far a font with leading reaches above its size once half of the leading lies there, doubled. Yu
/// Gothic is such a font. Others keep all of their leading above the letters.
fn reach(font: &PixelMetrics) -> Option<u32> {
    let reach = (2 * font.ascent + font.leading).checked_sub(2 * font.em)?;
    (font.reduced && font.leading > 0 && reach > 0).then_some(reach)
}

/// What lies above and below the baseline of a line on paper, without the space beside the text box.
fn paper_parts(font: &PixelMetrics) -> [u32; 2] {
    match reach(font) {
        Some(reach) => [font.em + reach / 2, font.descent + reach / 2],
        None => [font.ascent + font.leading, font.descent + apart(font)],
    }
}

/// The metrics on paper. Letters that fill the size of the font exactly, without any leading, get two units
/// of it, as those of MS Gothic. bench/office/excel_missing_normal.ps1 showed it at eight sizes.
fn on_paper(mut font: PixelMetrics) -> PixelMetrics {
    if font.leading == 0 && font.ascent + font.descent == font.em {
        font.leading = 2;
    }
    font
}

/// Units of one line of this font on paper, which are also those of a row in it.
fn paper_line(font: &PixelMetrics) -> u32 {
    if reach(font).is_some() {
        return paper_parts(font).iter().sum::<u32>() + PAPER_GAP;
    }
    let gap = PAPER_GAP.max(font.leading.div_ceil(2));
    font.ascent + font.descent + font.leading + apart(font) + gap
}

/// A printed line of headings, in units of the page.
pub(crate) struct HeadingLine {
    pub height: u32,
    /// From the upper edge down to the baseline.
    pub top: u32,
    pub leading: u32,
}

/// How far the baselines of a header lie below its margin and those of a footer above its own, in EMU of the
/// page. See bench/office/excel_banner_place.ps1.
pub fn banner_lines(fonts: &Fonts, style: &TextStyle, percent: NonZeroU16) -> Result<[i64; 2]> {
    let line = heading_line(fonts, style, percent)?;
    let units = [line.top, line.height.saturating_sub(line.top) + 15];
    Ok(units.map(|units| i64::from(units) * (EMU_PER_INCH / u64::from(PAPER)) as i64))
}

pub(crate) fn heading_line(
    fonts: &Fonts,
    style: &TextStyle,
    percent: NonZeroU16,
) -> Result<HeadingLine> {
    let size = 5 * printed_twips(style.size_emu, percent.get()) as u32;
    let font = on_paper(fonts.pixel_metrics(&style.families, style.style, size, PAPER)?);
    Ok(HeadingLine {
        height: paper_line(&font),
        top: paper_parts(&font)[0] + PAPER_GAP,
        leading: font.leading,
    })
}

impl FontRow {
    /// An accounting underline lies below the letters and needs three times its thickness there.
    fn new(screen: &PixelMetrics, output: PixelMetrics, line: Underline) -> Self {
        let more = apart(screen) + screen.leading.saturating_sub(1) / 2;
        let rule = match line {
            Underline::Accounting => screen.rule,
            Underline::DoubleAccounting => (screen.descent + 2) / 4,
            _ => 0,
        };
        Self {
            above: screen.em + 1 + more,
            below: screen.descent + more + 3 * rule,
            output,
        }
    }
}

/// Heights of all fonts that the worksheets of a model use.
#[derive(Clone, Debug, PartialEq)]
pub struct RowMetrics {
    screen: u32,
    resolution: u32,
    plain: FontRow,
    fonts: BTreeMap<Key, FontRow>,
}

fn key(font: &Format, bold: bool) -> Key {
    (
        font.font_family.clone(),
        font.font_size_hundredths_pt,
        bold,
        font.italic.unwrap_or_default(),
        match font.underline {
            Some(line @ (Underline::Accounting | Underline::DoubleAccounting)) => line,
            _ => Underline::None,
        },
    )
}

impl RowMetrics {
    /// None for a model whose rows are lengths. `screen` is in pixels per inch.
    pub(super) fn new(
        model: &Model,
        fonts: &Fonts,
        style: &TextStyle,
        screen: u32,
        resolution: u32,
    ) -> Result<Option<Arc<Self>>> {
        if !model.character_widths() {
            return Ok(None);
        }
        let default = model.default_format();
        let measure = |(family, size, bold, italic, line): &Key| -> Result<FontRow> {
            let mut format = default.clone();
            format.overlay(&Format {
                font_family: family.clone(),
                font_size_hundredths_pt: *size,
                bold: Some(*bold),
                italic: Some(*italic),
                ..Format::default()
            });
            let shown = text_style(style, &format);
            let size = format.font_size_hundredths_pt;
            let size = size.map_or(USUAL_SIZE, NonZeroU32::get);
            let at =
                |resolution| fonts.pixel_metrics(&shown.families, shown.style, size, resolution);
            let mut output = at(resolution)?;
            if resolution == PAPER {
                output = on_paper(output);
            }
            Ok(FontRow::new(&at(screen)?, output, *line))
        };
        let plain = measure(&key(default, default.bold.unwrap_or_default()))?;
        let mut known = BTreeMap::new();
        for &id in model.order() {
            let Ok(Object::Table(table)) = model.object(id) else {
                continue;
            };
            let Some(grid) = table.grid() else { continue };
            let plain = Format::default();
            let looks = grid.looks().map(|(_, _, look)| &look.font);
            for font in looks.chain([&plain]) {
                for bold in [false, true] {
                    let key = key(font, bold);
                    if let Entry::Vacant(free) = known.entry(key) {
                        let row = measure(free.key())?;
                        free.insert(row);
                    }
                }
            }
        }
        Ok(Some(Arc::new(Self {
            screen,
            resolution,
            plain,
            fonts: known,
        })))
    }

    fn font(&self, table: &Table, row: u32, column: u32) -> &FontRow {
        let Some(grid) = table.grid() else {
            return &self.plain;
        };
        let none = Format::default();
        let font = grid.look(row, column).map_or(&none, |look| &look.font);
        let key = key(font, grid.is_bold(row, column));
        self.fonts.get(&key).unwrap_or(&self.plain)
    }

    fn standard(&self) -> u32 {
        self.plain.above + self.plain.below
    }

    /// The output size of a height in screen pixels.
    fn height(&self, pixels: u32) -> u64 {
        if self.resolution != PAPER {
            return u64::from(pixels) * EMU_PER_INCH / u64::from(self.resolution);
        }
        let page = paper_line(&self.plain.output);
        // Excel rounds up from seven eighths of a unit.
        let standard = u64::from(self.standard());
        let units = (8 * u64::from(pixels) * u64::from(page) + standard) / (8 * standard);
        units * EMU_PER_INCH / u64::from(PAPER)
    }

    /// The distance of the baseline from the lower edge of the row.
    fn below(&self, pixels: u32) -> i64 {
        let units = if self.resolution == PAPER {
            let plain = &self.plain.output;
            let page = u64::from(paper_parts(plain)[1] + PAPER_GAP);
            let steps = u64::from(self.plain.below + 1);
            (2 * u64::from(pixels) * page + steps) / (2 * steps)
        } else {
            u64::from(pixels)
        };
        (units * EMU_PER_INCH / u64::from(self.resolution)) as i64
    }

    fn length(&self, units: f64) -> i64 {
        (units * EMU_PER_INCH as f64 / f64::from(self.resolution)).round() as i64
    }

    fn pixels(&self, stored: u64) -> u32 {
        let pixels = stored * u64::from(self.screen) + EMU_PER_INCH / 2;
        u32::try_from(pixels / EMU_PER_INCH).unwrap_or(u32::MAX)
    }

    /// The rows of one worksheet. `lines` counts the lines of a wrapped cell.
    pub(crate) fn rows(
        self: &Arc<Self>,
        table: &Table,
        lines: &mut dyn FnMut(&Table, u32, u32) -> Result<u32>,
    ) -> Result<RowLines> {
        let wraps = table.grid().filter(|grid| grid.wrapped().next().is_some());
        let tall = self
            .fonts
            .values()
            .any(|font| font.above > self.plain.above || font.below > self.plain.below);
        let mut parts = BTreeMap::<u32, [u32; 2]>::new();
        if tall || wraps.is_some() {
            // The fonts of all cells count, whatever they hold.
            for ((row, column), cell) in table.cells() {
                let font = self.font(table, row, column);
                let plain = [self.plain.above, self.plain.below];
                // A cell over several rows fits none of them.
                if cell.row_span != 1 {
                    continue;
                }
                let mut above = font.above;
                // Lines lie above the last one, which has the baseline of the row.
                if let Some(grid) = wraps
                    && cell.column_span == 1
                    && !cell.text.is_empty()
                    && grid.is_wrapped(row, column)
                    && grid.rows.own_size(row).is_none()
                    && upright(grid, row, column)
                {
                    let more = lines(table, row, column)?.saturating_sub(1);
                    above = above.saturating_add(more.saturating_mul(font.above + font.below));
                }
                let part = parts.entry(row).or_insert(plain);
                *part = [part[0].max(above), part[1].max(font.below)];
            }
            parts.retain(|_, part| *part != [self.plain.above, self.plain.below]);
        }
        let mut room = table
            .grid()
            .map(WorksheetGrid::line_room)
            .unwrap_or_default();
        room.retain_mut(|(rows, _)| {
            rows.end = rows.end.min(table.rows());
            rows.start < rows.end
        });
        let [_, lined] = table
            .grid()
            .map(WorksheetGrid::line_sides)
            .unwrap_or_default();
        Ok(RowLines {
            metrics: Arc::clone(self),
            parts,
            room,
            lined,
        })
    }
}

fn upright(grid: &WorksheetGrid, row: u32, column: u32) -> bool {
    let level = matches!(
        grid.direction(row, column),
        CellDirection::LeftToRight | CellDirection::RightToLeft
    );
    let turned = grid.look(row, column).map(|look| &look.alignment);
    level && turned.is_none_or(|alignment| alignment.rotation == 0 && !alignment.stacked)
}

/// The lines that typed breaks give a text.
pub(crate) fn typed_lines(table: &Table, row: u32, column: u32) -> u32 {
    let text = table.cell(row, column).map_or("", |cell| &cell.text);
    text.bytes().filter(|&byte| byte == b'\n').count() as u32 + 1
}

/// Where the baseline of a cell lies, in EMU of the unscaled sheet.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LinePlace {
    /// From the lower edge up, which all cells of the row share.
    pub bottom: i64,
    /// From the upper edge down.
    pub top: i64,
    /// From the middle down.
    pub middle: i64,
    /// Between the lines of one cell.
    pub pitch: i64,
    /// From the lower edge up to the last of several lines that spread over the height.
    pub last: i64,
    /// From the baseline of the font up, with the space that it asks for, and down.
    pub rise: i64,
    pub fall: i64,
    /// Ascent and descent of the font.
    pub tall: i64,
}

impl LinePlace {
    /// The baseline of one of several lines. See bench/office/excel_justify.ps1 for lines that spread.
    pub(super) fn baseline(
        &self,
        alignment: CellVertical,
        height: i64,
        index: usize,
        count: usize,
    ) -> i64 {
        let (index, count) = (index as i64, count as i64);
        let alignment = match alignment {
            CellVertical::Justify if count == 1 => CellVertical::Top,
            CellVertical::Distributed if count == 1 => CellVertical::Center,
            alignment => alignment,
        };
        match alignment {
            CellVertical::Bottom => height - self.bottom - (count - 1 - index) * self.pitch,
            CellVertical::Top => self.top + index * self.pitch,
            CellVertical::Center => {
                height / 2 + self.middle + (2 * index - count + 1) * self.pitch / 2
            }
            CellVertical::Justify | CellVertical::Distributed => {
                let free = height - self.last - self.top - (count - 1) * self.pitch;
                // Excel spreads the lines only where the screen has room for it, which is a tenth of a line more.
                if 10 * free < (count - 1) * self.pitch {
                    self.top + index * self.pitch
                } else {
                    self.top + index * (height - self.last - self.top) / (count - 1)
                }
            }
        }
    }
}

/// The fonts of the rows of one worksheet.
#[derive(Clone, Debug)]
pub(crate) struct RowLines {
    metrics: Arc<RowMetrics>,
    /// Pixels above and below the baseline where they differ from those of the default font.
    parts: BTreeMap<u32, [u32; 2]>,
    /// Pixels for the lines at the edges of rows.
    room: Vec<(Range<u32>, u32)>,
    /// Rows with a line of two pixels or more below them.
    lined: Vec<Range<u32>>,
}

impl RowLines {
    /// Heights for the rows that have none of their own.
    pub(crate) fn tracks(&self, stored: &GridTracks) -> Result<GridTracks> {
        let mut tracks = stored.clone();
        let mut fit = |rows: Range<u32>, pixels: u32| {
            let screen = self.metrics.screen;
            let pixels = u64::from(pixels.min(screen * HIGHEST / 7200));
            let size = pixels * EMU_PER_INCH / u64::from(screen);
            tracks
                .set_size(rows, Some(size))
                .map_err(|_| RenderError::ResourceLimit)
        };
        let own: Vec<_> = stored.sizes().map(|(rows, _)| rows).collect();
        for (rows, more) in &self.room {
            let pixels = self.metrics.standard() + more;
            let mut at = rows.start;
            let first = own.partition_point(|sized| sized.end <= rows.start);
            for sized in own[first..].iter().take_while(|s| s.start < rows.end) {
                if at < sized.start {
                    fit(at..sized.start, pixels)?;
                }
                at = sized.end;
            }
            if at < rows.end {
                fit(at..rows.end, pixels)?;
            }
        }
        for (&row, [above, below]) in &self.parts {
            if stored.own_size(row).is_none() {
                let index = self.room.partition_point(|(rows, _)| rows.end <= row);
                let room = self.room.get(index).filter(|(rows, _)| rows.contains(&row));
                let more = room.map_or(0, |(_, more)| *more);
                let pixels = above.saturating_add(*below).saturating_add(more);
                fit(row..row + 1, pixels)?;
            }
        }
        Ok(tracks)
    }

    /// The height of rows without content and without one of their own.
    pub(crate) fn standard(&self) -> u64 {
        self.metrics.height(self.metrics.standard())
    }

    /// The laid out height of a stored one.
    pub(crate) fn height(&self, stored: u64) -> u64 {
        self.metrics.height(self.metrics.pixels(stored))
    }

    /// For a cell from the first to the last of its rows.
    pub(crate) fn place(&self, table: &Table, [row, last]: [u32; 2], column: u32) -> LinePlace {
        let metrics = &self.metrics;
        let font = metrics.font(table, row, column);
        let paper = metrics.resolution == PAPER;
        let below = self
            .parts
            .get(&last)
            .map_or(metrics.plain.below, |part| part[1]);
        let [ascent, descent] = [font.output.ascent, font.output.descent].map(f64::from);
        // On paper the external leading lies above the letters, or half of it.
        let over = if paper {
            f64::from(paper_parts(&font.output)[0])
        } else {
            ascent
        };
        let [above, around] = if paper { [8., 4.] } else { [1., 0.] };
        let mut bottom = metrics.below(below);
        // A line of two pixels or more below the row raises its texts. See bench/office/excel_line_place.ps1.
        let at = self.lined.partition_point(|rows| rows.end <= last);
        if paper && self.lined.get(at).is_some_and(|rows| rows.start <= last) {
            bottom += metrics.length(8.);
        }
        let wraps = table
            .grid()
            .is_some_and(|grid| grid.is_wrapped(row, column));
        // Excel 16.0.20625 prints a cell that wraps, even with a single line, higher than others by what
        // the row has below its letters. See bench/office/excel_wrap_place.ps1.
        if paper && wraps {
            bottom = 2 * bottom - metrics.length(descent);
        }
        LinePlace {
            rise: metrics.length(over),
            fall: metrics.length(descent),
            last: metrics.length(descent),
            tall: metrics.length(ascent + descent),
            bottom,
            top: metrics.length(over + above),
            middle: metrics.length((over - descent) / 2. + around),
            pitch: if paper {
                metrics.length(f64::from(paper_line(&font.output)))
            } else {
                metrics.height(font.above + font.below) as i64
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use eoc_model::{BorderLine, Cell, CellBorders, LineStyle, WorksheetGrid};

    use super::*;

    const METRICS: &str = include_str!("../../../../tests/excel/look/row_metrics.tsv");
    const HEIGHTS: &str = include_str!("../../../../tests/excel/look/rows.tsv");
    const BASELINES: &str = include_str!("../../../../tests/excel/look/baselines.tsv");
    /// The screen of the answers.
    const SCREEN: u32 = 144;

    type Known = BTreeMap<(String, String, u32, u32), PixelMetrics>;

    fn number<T: std::str::FromStr>(text: &str) -> T {
        text.parse().ok().unwrap()
    }

    /// Font, style, size and resolution with the metrics of its file.
    fn known() -> Known {
        let rows = METRICS.lines().skip(2).map(|line| {
            let f: Vec<_> = line.split('\t').collect();
            let metrics = PixelMetrics {
                em: number(f[4]),
                ascent: number(f[5]),
                descent: number(f[6]),
                leading: number(f[7]),
                ..PixelMetrics::default()
            };
            let key = (f[0].into(), f[1].into(), number(f[2]), number(f[3]));
            (key, metrics)
        });
        rows.collect()
    }

    fn format(name: &str, style: &str, size: u32) -> (Format, bool) {
        let font = Format {
            font_family: Some(name.into()),
            font_size_hundredths_pt: NonZeroU32::new(size * 100),
            italic: (style == "i").then_some(true),
            ..Format::default()
        };
        (font, style == "b")
    }

    /// One row with these fonts in a workbook with the first one as its default.
    fn row(
        known: &Known,
        resolution: u32,
        fonts: &[(&str, &str, u32)],
    ) -> (Arc<RowMetrics>, Table) {
        let font = |&(name, style, size): &(&str, &str, u32)| {
            let at = |resolution| {
                let key = (name.to_owned(), style.to_owned(), size, resolution);
                // The output of a cell matters to its own baseline only.
                known.get(&key).copied().unwrap_or_default()
            };
            FontRow::new(&at(SCREEN), at(resolution), Underline::None)
        };
        let mut table = Table::new(4, 4).unwrap();
        let mut heights = BTreeMap::new();
        let mut grid = WorksheetGrid::default();
        for (column, name) in (0..).zip(&fonts[1..]) {
            let (look, bold) = format(name.0, name.1, name.2);
            let cell = Cell {
                text: "x".into(),
                ..Cell::default()
            };
            table.set(0, column, cell).unwrap();
            grid.update_look(0..1, column..column + 1, |own| own.font = look.clone())
                .unwrap();
            grid.set_bold(0..1, column..column + 1, bold).unwrap();
            heights.insert(key(&look, bold), font(name));
        }
        *table.grid_mut() = grid;
        let metrics = RowMetrics {
            screen: SCREEN,
            resolution,
            plain: font(&fonts[0]),
            fonts: heights,
        };
        (Arc::new(metrics), table)
    }

    fn height(lines: &RowLines, table: &Table) -> u64 {
        let tracks = lines.tracks(&table.grid().unwrap().rows).unwrap();
        tracks
            .own_size(0)
            .map_or(lines.standard(), |size| lines.height(size))
    }

    #[test]
    fn rows_are_as_high_as_excel_makes_them_on_screen_and_on_paper() {
        let known = known();
        let (mut screens, mut pages) = (0, 0);
        for line in HEIGHTS.lines().skip(2) {
            let f: Vec<_> = line.split('\t').collect();
            let fonts = [(f[0], "", number(f[1])), (f[2], f[4], number(f[3]))];
            let (metrics, table) = row(&known, SCREEN, &fonts);
            let lines = metrics
                .rows(&table, &mut |t, r, c| Ok(typed_lines(t, r, c)))
                .unwrap();
            let pixels: u64 = number(f[5]);
            assert_eq!(height(&lines, &table), pixels * 6350, "{line}");
            screens += 1;
            let Some(units) = f.get(6).filter(|text| !text.is_empty()) else {
                continue;
            };
            let (metrics, table) = row(&known, PAPER, &fonts);
            let lines = metrics
                .rows(&table, &mut |t, r, c| Ok(typed_lines(t, r, c)))
                .unwrap();
            let units: u64 = number(units);
            assert_eq!(height(&lines, &table), units * 1524, "{line}");
            pages += 1;
        }
        assert_eq!((screens, pages), (1100, 560));
    }

    #[test]
    fn thick_lines_make_the_rows_beside_them_higher_as_in_excel() {
        const ROOM: &str = include_str!("../../../../tests/excel/look/line_heights.tsv");
        let known = known();
        let mut compared = 0;
        for line in ROOM.lines().skip(2) {
            let f: Vec<_> = line.split('\t').collect();
            let border = Some(BorderLine {
                width_emu: number::<u32>(f[1]) * 9525,
                style: LineStyle::Solid,
                rgb: [0; 3],
            });
            for (at_top, wanted) in [(true, f[2]), (false, f[3])] {
                let (metrics, mut table) = row(&known, SCREEN, &[("Arial", "", 10)]);
                let borders = CellBorders {
                    top: border.filter(|_| at_top),
                    bottom: border.filter(|_| !at_top),
                    ..CellBorders::default()
                };
                let grid = table.grid_mut();
                grid.update_look(1..2, 2..3, |look| look.borders = borders)
                    .unwrap();
                let heights = |table: &Table| -> Vec<u64> {
                    let typed = &mut |t: &Table, r, c| Ok(typed_lines(t, r, c));
                    let lines = metrics.rows(table, typed).unwrap();
                    let tracks = lines.tracks(&table.grid().unwrap().rows).unwrap();
                    let size = |row| tracks.own_size(row).map(|size| lines.height(size));
                    let heights = (0..3).map(|row| size(row).unwrap_or(lines.standard()));
                    heights.collect()
                };
                let plain = metrics.height(metrics.standard());
                let wanted = wanted.split(' ').map(|n| plain + number::<u64>(n) * 6350);
                let wanted: Vec<_> = wanted.collect();
                assert_eq!(heights(&table), wanted, "{line}");
                // A height by hand counts alone.
                let grid = table.grid_mut();
                grid.rows.set_size(1..2, Some(381_000)).unwrap();
                assert_eq!(heights(&table), [wanted[0], 381_000, wanted[2]], "{line}");
                compared += 1;
            }
        }
        assert_eq!(compared, 26);
    }

    #[test]
    fn rows_grow_with_the_lines_of_their_cells_as_in_excel() {
        const LINES: &str = include_str!("../../../../tests/excel/look/lines.tsv");
        let known = known();
        let mut compared = 0;
        for line in LINES.lines().skip(2) {
            let f: Vec<_> = line.split('\t').collect();
            let mut fonts = vec![("Arial", "", 10), (f[0], "", number(f[1]))];
            let mut counts: Vec<usize> = vec![number(f[2])];
            if !f[3].is_empty() {
                fonts.push((f[0], "", number(f[3])));
                counts.push(number(f[4]));
            }
            let (metrics, mut table) = row(&known, SCREEN, &fonts);
            for (column, count) in (0..).zip(counts) {
                let cell = Cell {
                    text: vec!["x"; count].join("\n"),
                    ..Cell::default()
                };
                table.set(0, column, cell).unwrap();
                let grid = table.grid_mut();
                grid.set_wrap(0..1, column..column + 1, true).unwrap();
            }
            let typed = &mut |t: &Table, r, c| Ok(typed_lines(t, r, c));
            let lines = metrics.rows(&table, typed).unwrap();
            let pixels: u64 = number(f[5]);
            assert_eq!(height(&lines, &table), pixels * 6350, "{line}");
            // A cell that does not wrap shows one line, and 409.5 points are the limit.
            table.grid_mut().set_wrap(0..1, 0..2, false).unwrap();
            let flat = metrics.rows(&table, typed).unwrap();
            assert!(height(&flat, &table) <= pixels * 6350);
            table.grid_mut().set_wrap(0..1, 0..1, true).unwrap();
            let long = metrics.rows(&table, &mut |_, _, _| Ok(u32::MAX)).unwrap();
            assert_eq!(height(&long, &table), 819 * 6350);
            compared += 1;
        }
        assert_eq!(compared, 130);
    }

    /// Segoe UI with 9 points is higher above the baseline than its size. The distance is the one that
    /// bench/office/excel_headings.ps1 shows.
    #[test]
    fn what_a_font_has_above_its_size_lies_below_the_printed_baseline_too() {
        let metrics = |em, ascent, descent| PixelMetrics {
            em,
            ascent,
            descent,
            ..PixelMetrics::default()
        };
        let plain = FontRow::new(&metrics(18, 20, 5), metrics(75, 81, 19), Underline::None);
        let rows = RowMetrics {
            screen: SCREEN,
            resolution: PAPER,
            plain,
            fonts: BTreeMap::new(),
        };
        assert_eq!(rows.below(plain.below), 29 * 1524);
        assert_eq!(paper_line(&plain.output), 114);
    }

    /// Type size in units, ascent, descent and leading of a font, then the height of its rows and the place
    /// of the baseline below their upper edge in Excel.
    const GOTHIC: [[u32; 6]; 21] = [
        [50, 49, 15, 16, 87, 65],
        [67, 66, 20, 21, 113, 84],
        [75, 74, 23, 24, 128, 94],
        [83, 82, 25, 26, 140, 103],
        [92, 91, 28, 29, 154, 113],
        [100, 98, 30, 31, 164, 121],
        [117, 115, 35, 37, 192, 141],
        [133, 131, 40, 42, 219, 160],
        [150, 148, 45, 47, 245, 179],
        [167, 164, 50, 53, 271, 198],
        [200, 197, 60, 63, 324, 236],
        [233, 229, 70, 73, 375, 273],
        [300, 295, 91, 94, 483, 350],
        [67, 58, 9, 0, 77, 68],
        [75, 64, 11, 0, 85, 74],
        [83, 71, 12, 0, 93, 81],
        [92, 79, 13, 0, 102, 89],
        [100, 86, 14, 0, 110, 96],
        [117, 101, 16, 0, 127, 111],
        [150, 129, 21, 0, 160, 139],
        [200, 172, 28, 0, 210, 182],
    ];

    #[test]
    fn rows_of_yu_gothic_and_ms_gothic_are_as_high_as_in_excel() {
        for (index, [em, ascent, descent, leading, height, top]) in GOTHIC.into_iter().enumerate() {
            let font = on_paper(PixelMetrics {
                em,
                ascent,
                descent,
                leading,
                reduced: index < 13,
                ..PixelMetrics::default()
            });
            assert_eq!(paper_line(&font), height, "{font:?}");
            assert_eq!(paper_parts(&font)[0] + PAPER_GAP, top, "{font:?}");
        }
    }

    #[test]
    fn wrapped_cells_are_printed_where_excel_places_them() {
        const PLACES: &str = include_str!("../../../../tests/excel/look/wrap_places.tsv");
        let known = known();
        let mut compared = 0;
        for line in PLACES.lines().skip(2) {
            let f: Vec<_> = line.split('\t').collect();
            let fonts = [("Arial", "", 10), (f[0], "", number(f[1]))];
            let (metrics, mut table) = row(&known, PAPER, &fonts);
            let grid = table.grid_mut();
            grid.rows.set_size(0..1, Some(80 * 12_700)).unwrap();
            grid.set_wrap(0..1, 0..1, f[3] == "1").unwrap();
            let lines = metrics.rows(&table, &mut |_, _, _| Ok(1)).unwrap();
            let found = height(&lines, &table);
            assert_eq!(found, 659 * 1524);
            let alignment = match f[2] {
                "top" => CellVertical::Top,
                "center" => CellVertical::Center,
                _ => CellVertical::Bottom,
            };
            let count: usize = number(f[4]);
            let place = lines.place(&table, [0, 0], 0);
            for (index, expected) in [(0, f[5]), (count - 1, f[6])] {
                let baseline = place.baseline(alignment, found as i64, index, count);
                let off = baseline as f64 / 1524. - number::<f64>(expected);
                // Excel's pages stretch by up to one unit from top to bottom.
                assert!((-1.0..=0.6).contains(&off), "{line} {off}");
            }
            compared += 1;
        }
        assert_eq!(compared, 135);
    }

    #[test]
    fn baselines_on_paper_are_those_of_excel() {
        let known = known();
        let mut compared = 0;
        for line in BASELINES.lines().skip(2) {
            let f: Vec<_> = line.split('\t').collect();
            let mut fonts = vec![(f[0], "", number(f[1])), (f[2], "", number(f[3]))];
            if f[4] != "-" {
                fonts.push((f[4], "", number(f[5])));
            }
            let (metrics, mut table) = row(&known, PAPER, &fonts);
            let fixed: u64 = number(f[7]);
            if fixed > 0 {
                let rows = &mut table.grid_mut().rows;
                rows.set_size(0..1, Some(fixed * 12_700)).unwrap();
            }
            let lines = metrics
                .rows(&table, &mut |t, r, c| Ok(typed_lines(t, r, c)))
                .unwrap();
            let found = height(&lines, &table);
            assert_eq!(found, number::<u64>(f[8]) * 1524, "{line}");
            let alignment = match f[6] {
                "top" => CellVertical::Top,
                "center" => CellVertical::Center,
                _ => CellVertical::Bottom,
            };
            let place = lines.place(&table, [0, 0], 0);
            let baseline = place.baseline(alignment, found as i64, 0, 1);
            let expected = number::<i64>(f[9]) * 1524;
            assert!((baseline - expected).abs() <= 1524, "{line} {baseline}");
            compared += 1;
        }
        assert_eq!(compared, 628);
    }
}
