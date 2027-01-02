use super::metrics::fitted_padding;
use super::{
    GridCell, GridLayout, GridView, Result,
    axis::{Axis, Window},
    boxes::check_boxes,
    panes::{Pane, intersect},
    place::{
        Margins, TextFrame, centered_columns, line_rules, place, reads_leftward, stands_right, trim,
    },
    turned::Turns,
};
use crate::controls::{self, Press};
use crate::drawings::{self, Artwork};
use crate::format::{FormatError, Formatted, NumberFormat, ValueKind};
use crate::slicers;
use crate::surface::{self, CellOverlay, Track, Tracks};
use crate::timelines;
use eoc_model::{
    CalculatedValue, CellAddress, CellFill, CellHorizontal, CellRange, CellValue, CellVertical,
    ControlKind, EditTarget, Format, Location, Model, ModelError, Object, RuleBorders, RuleLook,
    SheetGraphic, Snapshot, Strike, Table, TextFormat, Underline, Version, halves,
};
use eoc_render::chart::ChartForm;
use eoc_render::{
    CellSurface, CellTarget, DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, EMU_PER_PT, GlyphCanvas,
    MAX_EMU, Medium, Rect, RenderError, simd::Kernels, styled_ranges, text_style,
};
use eoc_text::{Fonts, PASSED_BREAK, Paragraph, Shift, StyledRange, TextLayout, TextStyle};
use std::borrow::Cow;
use std::num::NonZeroU16;
use std::ops::Range;
use std::sync::{LazyLock, OnceLock};

/// Padding between a cell edge and its text.
pub const CELL_INSET: i64 = 2 * EMU_PER_LOGICAL_PX;
const INK: [u8; 3] = [0; 3];

#[derive(Debug)]
pub struct GridTile {
    version: Version,
    area: DeviceRect,
    pixels: Vec<[u8; 4]>,
    undrawn: Vec<Location>,
}

impl GridTile {
    /// Drawings in this area that are missing or lack some of their text or effects.
    pub fn undrawn(&self) -> &[Location] {
        &self.undrawn
    }

    pub fn version(&self) -> Version {
        self.version
    }
    pub fn area(&self) -> DeviceRect {
        self.area
    }
    pub fn stride(&self) -> usize {
        self.area.width as usize * 4
    }
    pub fn pixels(&self) -> &[u8] {
        self.pixels.as_flattened()
    }

    fn row(&mut self, area: DeviceRect, y: u32) -> &mut [[u8; 4]] {
        let start = ((area.y + y - self.area.y) as usize) * self.area.width as usize
            + (area.x - self.area.x) as usize;
        &mut self.pixels[start..start + area.width as usize]
    }

    // A selected cell is framed on all sides. Any other cell shows its trailing grid lines.
    fn frame(&mut self, area: DeviceRect, selected: bool, a: DevicePoint, b: DevicePoint) {
        let line = if selected {
            [41, 104, 194, 255]
        } else {
            [205, 211, 219, 255]
        };
        for y in 0..area.height {
            let py = f64::from(area.y + y) + 0.5;
            let row = self.row(area, y);
            if py - a.y < 1. && selected || b.y - py <= 1. {
                row.fill(line);
            } else {
                if selected && f64::from(area.x) + 0.5 - a.x < 1. {
                    row[0] = line;
                }
                if b.x - (f64::from(area.x + area.width) - 0.5) <= 1. {
                    row[row.len() - 1] = line;
                }
            }
        }
    }

    /// Blend the part of a larger surface that lies in `clip`.
    fn overlay(&mut self, clip: DeviceRect, area: DeviceRect, ink: &GlyphCanvas) {
        let stride = area.width as usize * 4;
        let kernels = Kernels::active();
        let left = (clip.x - area.x) as usize * 4;
        for y in 0..clip.height {
            let start = (clip.y + y - area.y) as usize * stride + left;
            let source = &ink.premultiplied_rgba()[start..start + clip.width as usize * 4];
            kernels.blend(self.row(clip, y).as_flattened_mut(), source);
        }
    }

    fn composite(&mut self, area: DeviceRect, ink: &GlyphCanvas) {
        let stride = area.width as usize * 4;
        let kernels = Kernels::active();
        for (y, source) in ink.premultiplied_rgba().chunks_exact(stride).enumerate() {
            kernels.blend(self.row(area, y as u32).as_flattened_mut(), source);
        }
    }
}

/// What lies under a point of a drawing. None inside means a part that only selects the drawing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Spot {
    /// The action of `controls::press`.
    Control(Option<Press>),
    /// The item of `slicers::pick`, in the order of `slicers::items`.
    Slicer(Option<usize>),
    SlicerButton(slicers::SlicerButton),
    /// The first and last day for `timelines::choose`.
    Timeline(Option<[i32; 2]>),
    /// The button that brings back all time, as `timelines::choose` with None does.
    TimelineClear,
    /// A picture, chart or shape.
    Drawing,
}

/// One drawing in one pane. The first tile that needs it paints it for the whole frame.
pub(super) struct GridDrawing {
    index: usize,
    frame: Rect,
    /// Extent in sheet EMUs.
    size: [f64; 2],
    area: DeviceRect,
    /// The picture, and whether nothing is missing in it.
    ink: OnceLock<Result<(GlyphCanvas, bool)>>,
}

/// One cell's shaped text, independent of the view or page that asked for it.
pub struct CellText {
    /// The number format has no rendering yet, so the value is shown in the General format.
    pub unformatted: bool,
    /// The displayed string, including measured fills.
    pub value: Formatted,
    pub layout: TextLayout,
    /// The cell's explicit color. None leaves the default ink to the surface.
    pub color: Option<[u8; 3]>,
    pub format: Format,
    /// Character runs of the stored text. When the displayed string differs from it, there is one run
    /// for an underlined or struck cell and none for others.
    pub runs: Vec<TextFormat>,
    /// For `TextFrame::margins`.
    pub margins: Margins,
}

impl CellText {
    /// The runs as painted. A color of the number format covers those of the characters.
    pub fn painted_runs(&self) -> Vec<TextFormat> {
        let mut runs = self.runs.clone();
        if self.value.color.and_then(|c| c.default_rgb()).is_some() {
            for run in &mut runs {
                run.format.color_rgb = None;
            }
        }
        runs
    }
}

/// The text of one visible cell as the grid paints it, in device pixels.
pub struct PlacedText {
    pub text: CellText,
    /// Line index and baseline origin.
    pub lines: Vec<(usize, DevicePoint)>,
    /// Device pixels per EMU.
    pub scale: f64,
    /// Clockwise turn in 1/60000 degree.
    pub angle: i32,
    /// See `TextFrame::underline_space`.
    pub space: Option<[i64; 2]>,
}

pub struct CellFrame<'a> {
    pub address: CellAddress,
    pub conditional: Option<&'a RuleLook>,
    pub wrap: bool,
    pub text: TextFrame,
    /// The scale of the page on which Excel prints the text. None for the screen.
    pub printed: Option<NonZeroU16>,
}

fn format_error(error: FormatError) -> RenderError {
    if error == FormatError::Limit {
        RenderError::ResourceLimit
    } else {
        RenderError::InvalidGrid
    }
}

/// Excel lays pages out in this part of an inch.
const UNIT: i64 = 914_400 / 600;
/// One level of indent as workbooks are read.
const INDENT_LEVEL: i64 = 9 * EMU_PER_LOGICAL_PX;

/// Whole units of the page that Excel prints at this percentage, in lengths of a page at full size.
pub(crate) fn printed_units(count: i64, percent: NonZeroU16) -> i64 {
    let percent = i64::from(percent.get());
    (count * UNIT * 100 + percent / 2).div_euclid(percent)
}

/// All text of a printed page lies this many units to the right and below, at every scale.
pub(crate) const PRINTED_SHIFT: i64 = 8;
/// The text of cells with several lines takes this many units beside the margins.
const PRINTED_SPARE: i64 = 4;

/// The margins of Excel 16.0.20625: a quarter of a digit on both sides and one point more on the left.
/// On paper the quarter is a whole number of units, and a sheet from right to left has the margins of the
/// other side, one unit apart from the exact mirror. Cells of several lines let the text run on by four
/// units. See bench/office/excel_underline.ps1, excel_icon_place.ps1, excel_glyph_scale.ps1 and
/// excel_align_place.ps1.
fn margins(
    model: &Model,
    cell: &CellFrame<'_>,
    (several, mirrored): (bool, bool),
    fonts: &mut Fonts,
    [style, normal]: [&TextStyle; 2],
) -> Result<Margins> {
    let indent = i64::from(cell.text.alignment.indent_emu);
    let digit = digit_width(fonts, style, cell.printed)?;
    let Some(percent) = cell.printed else {
        let quarter = digit / 4;
        return Ok(Margins {
            left: quarter + EMU_PER_PT,
            right: quarter,
            center: 0,
            indent,
            turns: Turns {
                along: [quarter + EMU_PER_PT, quarter - EMU_PER_PT],
                beside: quarter + EMU_PER_PT / 2,
                aside: [EMU_PER_PT / 4, EMU_PER_PT / 8, EMU_PER_PT / 2],
                upright: [quarter + EMU_PER_PT, quarter - EMU_PER_PT / 4],
                leaning: EMU_PER_PT / 2,
            },
        });
    };
    let unit = printed_units(1, percent);
    let quarter = ((digit + unit / 2) / unit + 3) / 4;
    let [left, right, center] = match (mirrored, several) {
        (false, false) => [PRINTED_SHIFT, 0, PRINTED_SHIFT],
        (false, true) => [
            PRINTED_SHIFT,
            -PRINTED_SPARE,
            PRINTED_SHIFT - PRINTED_SPARE / 2,
        ],
        (true, false) => [1, PRINTED_SHIFT - 1, 1 - PRINTED_SHIFT],
        (true, true) => [
            1 - PRINTED_SPARE,
            PRINTED_SHIFT - 1,
            1 - PRINTED_SHIFT + PRINTED_SPARE / 2,
        ],
    };
    // A level is three spaces of the Normal font, at every scale of the page. See excel_indent.ps1.
    let indent = if indent == 0 {
        0
    } else {
        let mut plain = model.default_format().clone();
        if model.plain_bold() {
            plain.bold = Some(true);
        }
        let full = NonZeroU16::new(100);
        let space = printed_width(fonts, " ", &text_style(normal, &plain), full)?;
        let level = 3 * ((space + UNIT / 2) / UNIT);
        (indent * level + INDENT_LEVEL / 2) / INDENT_LEVEL
    };
    let units = |count| printed_units(count, percent);
    Ok(Margins {
        left: units(quarter + left),
        right: units(quarter + right),
        center: units(center),
        indent: units(indent),
        turns: turns(quarter, percent),
    })
}

/// For a quarter of a digit in units of the page. On a reduced page texts that run down move to the right.
fn turns(quarter: i64, percent: NonZeroU16) -> Turns {
    let units = |count| printed_units(count, percent);
    let scale = i64::from(percent.get());
    let reduced = (100 - scale).max(0);
    Turns {
        along: [
            units(quarter + PRINTED_SHIFT),
            units(quarter + 1 - PRINTED_SHIFT),
        ],
        beside: units(quarter + (6 * scale + 50) / 100),
        aside: [2, 1.max(15 * reduced / 100), 5 + 8 * reduced / 100].map(units),
        upright: [units(quarter + PRINTED_SHIFT), units(quarter - 3)],
        leaning: units(4),
    }
}

pub(crate) fn printed_width(
    fonts: &mut Fonts,
    text: &str,
    style: &TextStyle,
    printed: Option<NonZeroU16>,
) -> Result<i64> {
    let mut paragraph = Paragraph::new(MAX_EMU as i64, style.size_emu);
    paragraph.print_percent = printed;
    measured_width(fonts, text, style, &paragraph)
}

/// The widest digit, which Excel counts with where digits differ.
pub fn digit_width(
    fonts: &mut Fonts,
    style: &TextStyle,
    printed: Option<NonZeroU16>,
) -> Result<i64> {
    let mut paragraph = Paragraph::new(MAX_EMU as i64, style.size_emu);
    paragraph.print_percent = printed;
    widest_digit(fonts, style, &paragraph)
}

fn widest_digit(fonts: &mut Fonts, style: &TextStyle, paragraph: &Paragraph) -> Result<i64> {
    let layout = fonts.layout("0123456789", style, &[], paragraph)?;
    let digits = layout.lines.iter().flat_map(|line| &line.clusters);
    Ok(digits.map(|digit| digit.advance).max().unwrap_or(0))
}

fn measured_width(
    fonts: &mut Fonts,
    text: &str,
    style: &TextStyle,
    paragraph: &Paragraph,
) -> Result<i64> {
    let layout = fonts.layout(text, style, &[], paragraph)?;
    Ok(layout
        .lines
        .iter()
        .map(|line| line.advance)
        .max()
        .unwrap_or(0))
}

fn padding_ranges(
    value: &Formatted,
    fonts: &mut Fonts,
    style: &TextStyle,
    paragraph: &Paragraph,
) -> Result<Vec<StyledRange>> {
    let mut ranges = Vec::new();
    if value.padding.is_empty() {
        return Ok(ranges);
    }
    let space = measured_width(fonts, " ", style, paragraph)?;
    let mut widths = std::collections::BTreeMap::new();
    for &(byte, ch) in &value.padding {
        let width = match widths.entry(ch) {
            std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::btree_map::Entry::Vacant(entry) => *entry.insert(measured_width(
                fonts,
                ch.encode_utf8(&mut [0; 4]),
                style,
                paragraph,
            )?),
        };
        if width != space {
            let mut padded = style.clone();
            padded.spacing_emu = padded
                .spacing_emu
                .checked_add(width - space)
                .ok_or(RenderError::InvalidGeometry)?;
            ranges.push(StyledRange {
                bytes: byte..byte + 1,
                style: padded,
            });
        }
    }
    Ok(ranges)
}

/// The value without its number format.
pub fn general(
    value: &CalculatedValue,
    locale: crate::format::Locale,
    date_system: crate::format::DateSystem,
) -> std::result::Result<Formatted, FormatError> {
    static GENERAL: LazyLock<NumberFormat> =
        LazyLock::new(|| NumberFormat::parse("General").unwrap());
    GENERAL.render(value, locale, date_system)
}

fn display(
    (table, ruled): (&Table, Option<&RuleLook>),
    at: CellAddress,
    value: &CalculatedValue,
    locale: crate::format::Locale,
    date_system: crate::format::DateSystem,
) -> std::result::Result<Formatted, FormatError> {
    let outside;
    let value = match value {
        CalculatedValue::Text(text) if halves::has_halves(text) => {
            outside = CalculatedValue::Text(halves::visible(text).into_owned());
            &outside
        }
        other => other,
    };
    let ruled = ruled.and_then(|look| look.number_format.as_deref());
    match ruled.or_else(|| table.number_format(at.row, at.column)) {
        None => general(value, locale, date_system),
        Some(code) => {
            NumberFormat::parse(code).and_then(|format| format.render(value, locale, date_system))
        }
    }
}

/// Excel 16.0.20625 shows raised and lowered text at two thirds of its size.
fn sheet_style(style: &TextStyle) -> TextStyle {
    const SIZE: u32 = 66_667;
    TextStyle {
        scripts: Some([50_000, -20_000].map(|rise| Shift { size: SIZE, rise })),
        ..style.clone()
    }
}

pub(super) fn cell_styles(
    model: &Model,
    at: CellAddress,
    conditional: Option<&RuleLook>,
) -> Result<(Format, Vec<TextFormat>)> {
    let target = EditTarget::Cell(at);
    let source = target.text(model)?;
    let mut formats = model.layout_formats(target)?;
    let mut base = formats
        .first()
        .filter(|run| run.bytes.start == 0)
        .map(|run| run.format.clone())
        .unwrap_or_default();
    if source.is_empty() {
        base = model.cell_format(at).map_err(RenderError::from)?;
    }
    if let Some(style) = conditional {
        base.overlay(&style.font);
        for run in &mut formats {
            run.format.overlay(&style.font);
        }
    }
    Ok((base, formats))
}

/// Excel keeps typed breaks only in cells of several lines. Elsewhere the text goes on without a gap.
fn laid_text(text: &str, lined: bool) -> Cow<'_, str> {
    if lined || !text.contains('\n') {
        return text.into();
    }
    text.replace('\n', PASSED_BREAK.encode_utf8(&mut [0; 1]))
        .into()
}

/// Whether the cell shows its value as a check box instead of text.
fn boxed(table: &Table, at: CellAddress, kind: ValueKind) -> bool {
    kind == ValueKind::Boolean
        && table
            .grid()
            .and_then(|grid| grid.look(at.row, at.column))
            .is_some_and(|look| look.check_box)
}

/// The width that fits a column to one cell, before it is rounded up to whole logical pixels.
pub(crate) fn natural_width(
    view: &GridView,
    model: &Model,
    at: CellAddress,
    value: &CalculatedValue,
    conditional: &RuleLook,
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<u64> {
    let table = crate::workbook::table(model, at.table)?;
    let value = display(
        (table, Some(conditional)),
        at,
        value,
        view.locale,
        view.date_system_override
            .unwrap_or(model.calculation_settings().date_system),
    )
    .or_else(Formatted::hashed)
    .map_err(format_error)?;
    if value.text.is_empty() {
        return Ok(0);
    }
    let (base, formats) = cell_styles(model, at, Some(conditional))?;
    let style = &sheet_style(style);
    if boxed(table, at, value.kind) {
        return u64::try_from(text_style(style, &base).size_emu + 2 * CELL_INSET)
            .map_err(|_| RenderError::InvalidGeometry);
    }
    let reading = table.grid().and_then(|g| g.reading(at.row, at.column));
    let projected = text_style(style, &base);
    let measure = Paragraph::new(MAX_EMU as i64, projected.size_emu);
    let digit = widest_digit(fonts, &projected, &measure)?;
    let digit = (digit + EMU_PER_LOGICAL_PX / 2) / EMU_PER_LOGICAL_PX;
    let padding = fitted_padding(digit) * EMU_PER_LOGICAL_PX;
    let mut paragraph = Paragraph::new(
        MAX_EMU as i64,
        projected
            .size_emu
            .checked_mul(6)
            .ok_or(RenderError::InvalidGeometry)?
            / 5,
    );
    paragraph.rtl = Some(reads_leftward(reading, &value.text));
    let (face, ranges) = if !formats.is_empty()
        && value.padding.is_empty()
        && value.text == EditTarget::Cell(at).text(model)?
    {
        (style, styled_ranges(style, formats))
    } else {
        (
            &projected,
            padding_ranges(&value, fonts, &projected, &paragraph)?,
        )
    };
    let lined = table
        .grid()
        .is_some_and(|grid| grid.is_wrapped(at.row, at.column));
    let text = laid_text(&value.text, lined);
    let layout = fonts.layout(&text, face, &ranges, &paragraph)?;
    let advance = match reading {
        Some(reading) if reading.direction().is_turned() => layout
            .lines
            .iter()
            .try_fold(0i64, |n, l| n.checked_add(l.thickness))
            .ok_or(RenderError::InvalidGeometry)?,
        _ => layout
            .lines
            .iter()
            .map(|line| line.advance)
            .max()
            .unwrap_or(0),
    };
    u64::try_from(
        advance
            .checked_add(padding)
            .ok_or(RenderError::InvalidGeometry)?,
    )
    .map_err(|_| RenderError::InvalidGeometry)
}

/// What a cell shows with its number format, before its column width limits it.
pub fn shown_text(snapshot: &Snapshot, at: CellAddress) -> std::result::Result<String, ModelError> {
    let Object::Table(table) = snapshot.model().object(at.table)? else {
        return Err(ModelError::InvalidCell(at));
    };
    let dates = snapshot.model().calculation_settings().date_system;
    let locale = crate::format::Locale::default();
    shown_value(snapshot, table, at, locale, dates)
        .map(|shown| shown.text)
        .map_err(|error| match error {
            RenderError::Model(error) => error,
            RenderError::ResourceLimit => ModelError::ResourceLimit,
            _ => ModelError::InvalidCell(at),
        })
}

/// The result, the cached result of the file or the input. None for an empty cell.
fn held_value(snapshot: &Snapshot, table: &Table, at: CellAddress) -> Option<CalculatedValue> {
    if let Some(value) = crate::workbook::last_value(snapshot, at) {
        return Some(value);
    }
    match table.value(at.row, at.column) {
        CellValue::Blank | CellValue::Formula(_) => None,
        CellValue::Boolean(b) => Some(CalculatedValue::Boolean(b)),
        CellValue::Error(e) => Some(CalculatedValue::Error(e)),
        CellValue::Number(n) => Some(CalculatedValue::Number(n)),
        CellValue::Text(text) => Some(CalculatedValue::Text(text)),
    }
}

pub(crate) fn shown_value(
    snapshot: &Snapshot,
    table: &Table,
    at: CellAddress,
    locale: crate::format::Locale,
    date_system: crate::format::DateSystem,
) -> Result<Formatted> {
    held_value(snapshot, table, at).map_or_else(
        || Ok(Formatted::new(ValueKind::Blank)),
        |value| display((table, None), at, &value, locale, date_system).map_err(format_error),
    )
}

/// Shape a formatted value with the cell's fonts, fills and wrapping.
pub fn shape_cell(
    model: &Model,
    cell: &CellFrame<'_>,
    mut value: Formatted,
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<Option<CellText>> {
    let object = model.object(cell.address.table)?;
    let hidden = matches!(object, Object::Table(table) if boxed(table, cell.address, value.kind));
    if hidden || value.text.is_empty() && value.fill.is_none() {
        return Ok(None);
    }
    let source = EditTarget::Cell(cell.address).text(model)?;
    let (base, formats) = cell_styles(model, cell.address, cell.conditional)?;
    let normal = style;
    let style = &sheet_style(style);
    let color = cell
        .conditional
        .and_then(|s| s.font.color_rgb)
        .or_else(|| value.color.and_then(|c| c.default_rgb()))
        .or(base.color_rgb);
    let alignment = &cell.text.alignment;
    if alignment.stacked && alignment.horizontal != CellHorizontal::Fill {
        // Each letter gets a line, and a typed break leaves an empty one before the next column.
        let mut upright = String::with_capacity(value.text.len() * 2);
        let edges: Vec<_> = eoc_text::boundaries(&value.text).map(|b| b.utf8).collect();
        for pair in edges.windows(2) {
            if !upright.is_empty() {
                upright.push('\n');
            }
            let letter = &value.text[pair[0]..pair[1]];
            if !letter.ends_with('\n') {
                upright.push_str(letter);
            }
        }
        value.text = upright;
        value.padding.clear();
    }
    // Wrapping applies to text only. A broken number could be read as two values.
    let several = alignment.horizontal != CellHorizontal::Fill
        && (cell.wrap
            || matches!(
                alignment.horizontal,
                CellHorizontal::Justify | CellHorizontal::Distributed
            )
            || matches!(
                alignment.vertical,
                CellVertical::Justify | CellVertical::Distributed
            ));
    let wrap = value.kind == ValueKind::Text && alignment.rotation == 0 && several;
    let rtl = reads_leftward(cell.text.reading, &value.text);
    let mirrored = matches!(object, Object::Table(table) if table.grid().is_some_and(|g| g.rtl));
    let shown = text_style(style, &base);
    let margins = margins(model, cell, (several, mirrored), fonts, [&shown, normal])?;
    let frame = TextFrame {
        margins,
        ..cell.text
    };
    // A quarter of a unit absorbs the rounding of the letters.
    let spare = cell.printed.map_or(0, |percent| {
        let filled = if several { 0 } else { PRINTED_SPARE };
        printed_units(filled, percent) + printed_units(1, percent) / 4
    });
    let width = (frame.room() + spare).max(1);
    // Original byte ranges are only valid when projection leaves the text unchanged.
    let projected;
    let mut runs = Vec::new();
    let (style, ranges) = if source == value.text
        && value.padding.is_empty()
        && value.fill.is_none()
        && (!formats.is_empty() || cell.conditional.is_none())
    {
        runs = formats;
        (style, styled_ranges(style, runs.clone()))
    } else {
        projected = text_style(style, &base);
        let mut measure = Paragraph::new(MAX_EMU as i64, projected.size_emu);
        measure.rtl = Some(rtl);
        measure.print_percent = cell.printed;
        if value.fill.is_some() {
            let mut failure = None;
            let filled = value.fit(width, |s| {
                match measured_width(fonts, s, &projected, &measure) {
                    Ok(w) => w,
                    Err(error) => {
                        failure = Some(error);
                        -1
                    }
                }
            });
            if let Some(error) = failure {
                return Err(error);
            }
            filled.map_err(format_error)?;
        }
        if value.text.is_empty() {
            return Ok(None);
        }
        let padding = padding_ranges(&value, fonts, &projected, &measure)?;
        (&projected, padding)
    };
    let size = ranges
        .iter()
        .map(|run| run.style.size_emu)
        .max()
        .unwrap_or(style.size_emu);
    let line_height = size.checked_mul(6).ok_or(RenderError::InvalidGeometry)? / 5;
    let mut paragraph = Paragraph::new(if wrap { width } else { MAX_EMU as i64 }, line_height);
    paragraph.rtl = Some(rtl);
    paragraph.print_percent = cell.printed;
    let mut layout = fonts.layout(
        &laid_text(&value.text, several || alignment.stacked),
        style,
        &ranges,
        &paragraph,
    )?;
    if several {
        for line in &mut layout.lines {
            trim(line, &value.text);
        }
    }
    let ruled = base.underline.unwrap_or_default() != Underline::None
        || base.strike.unwrap_or_default() != Strike::None;
    if runs.is_empty() && ruled {
        runs.push(TextFormat {
            bytes: 0..value.text.len(),
            format: Format {
                color_rgb: color,
                underline: base.underline,
                strike: base.strike,
                ..Format::default()
            },
        });
    }
    Ok(Some(CellText {
        unformatted: false,
        margins,
        layout,
        color,
        value,
        format: base,
        runs,
    }))
}

impl GridLayout<'_> {
    fn value(&self, cell: &GridCell) -> Result<Formatted> {
        let at = cell.address;
        let Some(value) = held_value(self.snapshot, self.table, at) else {
            return Ok(Formatted::new(ValueKind::Blank));
        };
        let look = (self.table, cell.conditional.as_deref());
        display(look, at, &value, self.locale, self.date_system)
            .or_else(Formatted::hashed)
            .map_err(format_error)
    }

    /// Width-independent text and its stored or calculated type. Includes unexpanded fill metadata.
    pub fn formatted(&self, index: usize) -> Result<Formatted> {
        self.value(self.visible.get(index).ok_or(RenderError::InvalidGrid)?)
    }

    fn shape(
        &self,
        cell: &GridCell,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<CellText>> {
        let at = cell.address;
        let (value, unformatted) = match self.value(cell) {
            Err(RenderError::InvalidGrid) => {
                let value =
                    held_value(self.snapshot, self.table, at).ok_or(RenderError::InvalidGrid)?;
                let shown = general(&value, self.locale, self.date_system).map_err(format_error)?;
                (shown, true)
            }
            value => (value?, false),
        };
        let frame = CellFrame {
            address: cell.address,
            conditional: cell.conditional.as_deref(),
            wrap: cell.wrap,
            text: self.text_frame(cell, &value),
            printed: None,
        };
        if cell.mark.as_ref().is_some_and(|mark| mark.mark.hides_value) {
            return Ok(None);
        }
        let text = shape_cell(self.snapshot.model(), &frame, value, fonts, style)?;
        Ok(text.map(|text| CellText {
            unformatted,
            ..text
        }))
    }

    fn text_frame(&self, cell: &GridCell, value: &Formatted) -> TextFrame {
        let bounds = self.text_bounds(cell);
        let look = self
            .table
            .grid()
            .and_then(|grid| grid.look(cell.address.row, cell.address.column));
        let alignment = look.map(|look| look.alignment).unwrap_or_default();
        TextFrame {
            size: [
                (bounds.right - bounds.left) as i64,
                (bounds.bottom - bounds.top) as i64,
            ],
            reading: cell.reading,
            kind: value.kind,
            right: stands_right(&value.text),
            lead: cell.mark.as_ref().map_or(0, |mark| mark.lead()),
            margins: Margins::plain(&alignment),
            line: self.lines.as_ref().map(|lines| {
                let at = cell.address;
                let region = self.merges.region(at.row, at.column);
                let last = region.map_or(at.row, |(rows, _)| rows.end - 1);
                lines.place(self.table, [at.row, last], at.column)
            }),
            alignment,
        }
    }

    // Text centered across a selection uses the empty cells after its own.
    fn text_bounds(&self, cell: &GridCell) -> Rect {
        let at = cell.address;
        let end = self.panes[cell.pane].columns.visible.end;
        let end = end
            .checked_sub(1)
            .map_or(at.column, |last| self.columns.index(last))
            + 1;
        let count = centered_columns(self.snapshot, self.table, at, end);
        if count == 1 {
            return cell.bounds;
        }
        Rect {
            right: self.columns.edge(at.column + count) as f64,
            ..cell.bounds
        }
    }

    /// Line and cluster byte offsets refer to the returned string, including measured fills.
    pub fn formatted_text(
        &self,
        index: usize,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<(Formatted, TextLayout)>> {
        let cell = self.visible.get(index).ok_or(RenderError::InvalidGrid)?;
        Ok(self
            .shape(cell, fonts, style)?
            .map(|text| (text.value, text.layout)))
    }

    /// The lines of one visible fragment where `paint` draws them.
    pub fn placed_text(
        &self,
        index: usize,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<PlacedText>> {
        let cell = self.visible.get(index).ok_or(RenderError::InvalidGrid)?;
        self.placed(cell, fonts, style)
    }

    fn placed(
        &self,
        cell: &GridCell,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<PlacedText>> {
        let Some(mut text) = self.shape(cell, fonts, style)? else {
            return Ok(None);
        };
        let frame = TextFrame {
            margins: text.margins,
            ..self.text_frame(cell, &text.value)
        };
        let (corner, _) = self.panes[cell.pane].project(self.text_bounds(cell))?;
        let placed = place(&frame, &mut text.layout.lines, &text.value.text);
        let at = |[x, y]: [i64; 2]| DevicePoint {
            x: corner.x + x as f64 * self.scale,
            y: corner.y + y as f64 * self.scale,
        };
        let space = frame.underline_space(&placed);
        Ok(Some(PlacedText {
            space,
            lines: placed
                .lines
                .into_iter()
                .map(|(index, origin)| (index, at(origin)))
                .collect(),
            scale: self.scale * f64::from(placed.percent) / 100.,
            angle: placed.angle,
            text,
        }))
    }

    /// Shape one visible fragment with the same uncut cell dimensions used when painting tiles.
    pub fn text(
        &self,
        index: usize,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<TextLayout>> {
        Ok(self
            .formatted_text(index, fonts, style)?
            .map(|(_, layout)| layout))
    }

    /// Record the drawings that the panes show, in stacking order.
    pub(super) fn place_drawings(&mut self) -> Result<()> {
        let mut found = Vec::new();
        for (index, drawing) in self.table.drawings().iter().enumerate() {
            if !drawing.visible {
                continue;
            }
            let anchor = &drawing.anchor;
            let Some(frame) = drawings::frame(&self.rows, &self.columns, anchor) else {
                continue;
            };
            for shown in &self.panes {
                let [left, right] = self.project_axis(shown, [frame.left, frame.right], true)?;
                let [top, bottom] = self.project_axis(shown, [frame.top, frame.bottom], false)?;
                let device = Rect {
                    left,
                    top,
                    right,
                    bottom,
                };
                let reach = drawings::reach(drawing, &device, self.scale);
                if let Some(area) = drawings::covered(&reach, shown.clip) {
                    found.push(GridDrawing {
                        index,
                        frame: device,
                        size: [frame.right - frame.left, frame.bottom - frame.top],
                        area,
                        ink: OnceLock::new(),
                    });
                }
            }
        }
        self.drawings = found;
        Ok(())
    }

    // The linear map of a pane, also for coordinates outside its visible part.
    fn project_axis(&self, pane: &Pane, span: [f64; 2], level: bool) -> Result<[f64; 2]> {
        let window = if level { &pane.columns } else { &pane.rows };
        let axis = if level { &self.columns } else { &self.rows };
        if window.visible.is_empty() {
            return Ok([-1.; 2]);
        }
        let tracks = self.pane_tracks(pane, axis, window, level)?;
        let origin = tracks.origin();
        let [a, b] = span.map(|v| origin + v * tracks.scale);
        Ok([a.min(b), a.max(b)])
    }

    fn ink(&self, item: &GridDrawing, art: &Artwork, fonts: &Fonts) -> Result<GlyphCanvas> {
        let mut ink = GlyphCanvas::new(item.area.width, item.area.height, GlyphCanvas::MAX_BYTES)?;
        let [x, y] = [item.area.x, item.area.y].map(f64::from);
        let frame = Rect {
            left: item.frame.left - x,
            top: item.frame.top - y,
            right: item.frame.right - x,
            bottom: item.frame.bottom - y,
        };
        art.paint(&mut ink, frame, self.scale, fonts, Medium::Window)?;
        Ok(ink)
    }

    fn draw(&self, tile: &mut GridTile, fonts: &mut Fonts, style: &TextStyle) -> Result<()> {
        let pointed = self.pointer.map(|point| self.object_at(point));
        let hovered = match pointed.transpose()?.flatten() {
            Some((index, Spot::Slicer(Some(entry)))) => Some((index, entry)),
            _ => None,
        };
        for item in &self.drawings {
            let Some(clip) = intersect(item.area, tile.area) else {
                continue;
            };
            let drawing = &self.table.drawings()[item.index];
            // One surface per frame serves every tile, so their edges meet.
            let ink = item.ink.get_or_init(|| {
                let form = ChartForm::Screen;
                let place = (self.sheet, item.index);
                let hovered = hovered.filter(|(index, _)| *index == item.index);
                let size = (item.size, hovered.map(|(_, entry)| entry));
                Artwork::new(form, self.snapshot, place, size, fonts, style)
                    .and_then(|art| Ok((self.ink(item, &art, fonts)?, art.complete())))
                    .inspect_err(|error| {
                        if drawing.graphic != SheetGraphic::Unsupported {
                            eprintln!(
                                "stage=sheet_drawing sheet={:?} index={} code={error:?}",
                                self.sheet, item.index
                            );
                        }
                    })
                    .or_else(|_| {
                        let mark = Artwork::missing(item.size);
                        Ok((self.ink(item, &mark, fonts)?, false))
                    })
            });
            if let Ok((ink, _)) = ink {
                tile.overlay(clip, item.area, ink);
            }
            let whole = ink.as_ref().is_ok_and(|(_, complete)| *complete);
            if !whole || drawing.partial {
                let cells = drawings::cells(
                    self.table,
                    self.sheet,
                    &self.rows,
                    &self.columns,
                    &drawing.anchor,
                );
                let location = Location::Cells(cells);
                if !tile.undrawn.contains(&location) {
                    tile.undrawn.push(location);
                }
            }
        }
        Ok(())
    }

    fn leaves(&self, cell: &GridCell) -> bool {
        let grid = self.table.grid();
        let look = grid.and_then(|grid| grid.look(cell.address.row, cell.address.column));
        look.is_some_and(|look| {
            let alignment = &look.alignment;
            alignment.rotation != 0 && alignment.horizontal != CellHorizontal::Fill
        })
    }

    fn filled(&self, cell: &GridCell) -> bool {
        let (row, column) = (cell.address.row, cell.address.column);
        let look = self.table.grid().and_then(|grid| grid.look(row, column));
        let own = look.and_then(|look| look.fill.clone());
        let own = own.or_else(|| self.tables.fill(row, column).map(CellFill::Solid));
        let ruled = cell.conditional.as_ref();
        match ruled.and_then(|look| look.fill.as_ref()) {
            Some(fill) => fill.over(own.as_ref()).is_some(),
            None => own.is_some(),
        }
    }

    /// The sparklines of the cells in view.
    pub(super) fn read_sparks(&self) -> Result<crate::sparks::Sparks> {
        let within = |axis: &Axis, window: &Window, index: u32| {
            let ordinal = axis.before(index);
            window.visible.contains(&ordinal)
        };
        crate::sparks::Sparks::new(self.snapshot, self.table, |row, column| {
            let (rows, columns) = self
                .merges
                .region(row, column)
                .unwrap_or((row..row + 1, column..column + 1));
            self.panes.iter().any(|pane| {
                rows.clone().any(|row| within(&self.rows, &pane.rows, row))
                    && columns
                        .clone()
                        .any(|column| within(&self.columns, &pane.columns, column))
            })
        })
    }

    /// Fills and borders of one pane, resolved the same way for every tile that shows it.
    fn decorate(
        &self,
        index: usize,
        pane: &Pane,
        tile: &mut GridTile,
        style: &TextStyle,
    ) -> Result<()> {
        let plain = self
            .table
            .grid()
            .is_none_or(|grid| grid.looks().next().is_none());
        if plain
            && self.tables.is_empty()
            && self
                .visible
                .iter()
                .all(|cell| cell.conditional.is_none() && cell.mark.is_none())
            && self.sparks.shown.is_empty()
        {
            return Ok(());
        }
        let area = tile.area;
        if intersect(pane.clip, area).is_none()
            || pane.rows.visible.is_empty()
            || pane.columns.visible.is_empty()
        {
            return Ok(());
        }
        let tracks =
            |axis, window: &Window, level: bool| self.pane_tracks(pane, axis, window, level);
        let rows = tracks(&self.rows, &pane.rows, false)?;
        let columns = tracks(&self.columns, &pane.columns, true)?;
        let mut rules = std::collections::BTreeMap::new();
        let shown = || self.visible.iter().filter(|cell| cell.pane == index);
        let boxes = check_boxes(
            self.snapshot,
            shown().map(|cell| (cell.address, cell.conditional.as_deref())),
            style,
        )?;
        for cell in shown() {
            let look = cell.conditional.as_deref();
            let (fill, borders) = look
                .map(|look| (look.fill.clone(), look.borders))
                .unwrap_or_default();
            if fill.is_some() || borders != RuleBorders::default() || cell.mark.is_some() {
                let mark = cell.mark.as_deref().cloned().unwrap_or_default();
                let overlay = CellOverlay {
                    fill,
                    borders,
                    ..mark
                };
                rules.insert((cell.address.row, cell.address.column), overlay);
            }
        }
        for (&at, spark) in &self.sparks.shown {
            let overlay: &mut CellOverlay = rules.entry(at).or_default();
            overlay.spark = Some(spark.clone());
        }
        let scene = surface::scene(
            self.table,
            &self.tables,
            &self.merges,
            [&rows, &columns],
            None,
            (&boxes, INK),
            |r, c| rules.remove(&(r, c)),
        )?;
        let surface = CellSurface {
            scale: 1.,
            emu: self.scale,
            mirror: self.rtl,
        };
        let mut target = CellTarget {
            pixels: &mut tile.pixels,
            area,
            clip: pane.clip,
        };
        surface.paint(&scene, &mut target, || false)?;
        Ok(())
    }

    /// Places of the drawings under the point from the front to the back, with the position inside
    /// them in sheet EMUs.
    fn drawings_at(&self, point: DevicePoint) -> impl Iterator<Item = (&GridDrawing, [f64; 2])> {
        self.drawings.iter().rev().filter_map(move |item| {
            let Rect {
                left,
                top,
                right,
                bottom,
            } = item.frame;
            let inside = (left..right).contains(&point.x) && (top..bottom).contains(&point.y);
            inside.then(|| {
                let x = (point.x - left) / (right - left) * item.size[0];
                let y = (point.y - top) / (bottom - top) * item.size[1];
                (item, [x, y])
            })
        })
    }

    /// The topmost drawing under the point, as its index on the worksheet, and what lies there in it.
    pub fn object_at(&self, point: DevicePoint) -> Result<Option<(usize, Spot)>> {
        for (item, at) in self.drawings_at(point) {
            let spot = match &self.table.drawings()[item.index].graphic {
                // Only the frame of a group box belongs to it. Its buttons lie behind or in front.
                SheetGraphic::Control(control) if control.kind == ControlKind::GroupBox => continue,
                SheetGraphic::Control(control) => {
                    let kind = controls::shown(self.snapshot, self.sheet, item.index)?;
                    Spot::Control(controls::press_at(control, &kind, item.size, at))
                }
                SheetGraphic::Slicer(slicer) => {
                    let items = slicers::items(self.snapshot, slicer)?;
                    match slicers::button_at(slicer, item.size, at) {
                        Some(button) => Spot::SlicerButton(button),
                        None => Spot::Slicer(slicers::item_at(slicer, &items, item.size, at)),
                    }
                }
                SheetGraphic::Timeline(timeline) => {
                    let periods = timelines::periods(self.snapshot.model(), timeline)?;
                    if timelines::clear_at(timeline, item.size, at) {
                        Spot::TimelineClear
                    } else {
                        Spot::Timeline({
                            let model = self.snapshot.model();
                            timelines::period_at((model, timeline), &periods, item.size, at)
                        })
                    }
                }
                _ => Spot::Drawing,
            };
            return Ok(Some((item.index, spot)));
        }
        Ok(None)
    }

    /// The cell whose check box lies under the point. The rest of such a cell only selects it.
    pub fn check_box_at(
        &self,
        point: DevicePoint,
        style: &TextStyle,
    ) -> Result<Option<CellAddress>> {
        let Some(at) = self.hit(point)? else {
            return Ok(None);
        };
        for cell in self.visible.iter().filter(|cell| cell.address == at) {
            let found = check_boxes(self.snapshot, [(at, cell.conditional.as_deref())], style)?;
            let Some(check_box) = found.get(&(at.row, at.column)) else {
                return Ok(None);
            };
            let (a, b) = self.panes[cell.pane].project(cell.bounds)?;
            let bounds = Rect {
                left: a.x,
                top: a.y,
                right: b.x,
                bottom: b.y,
            };
            let alignment = self
                .table
                .grid()
                .and_then(|grid| grid.look(at.row, at.column))
                .map(|look| look.alignment)
                .unwrap_or_default();
            let outline = check_box.outline(&bounds, &alignment, self.scale);
            if (outline.left..=outline.right).contains(&point.x)
                && (outline.top..=outline.bottom).contains(&point.y)
            {
                return Ok(Some(at));
            }
        }
        Ok(None)
    }

    fn pane_tracks<'a>(
        &self,
        pane: &Pane,
        axis: &'a Axis,
        window: &Window,
        level: bool,
    ) -> Result<Tracks<'a>> {
        let mirror = level && self.rtl;
        // Lines of the next track outside the pane can reach into it.
        let Range { start, end } = window.visible;
        let (start, end) = (start.saturating_sub(1), axis.shown().min(end + 1));
        let shown = (start..end)
            .map(|ordinal| {
                let index = axis.index(ordinal);
                let (from, to) = (axis.edge(index) as f64, axis.edge(index + 1) as f64);
                let cross = EMU_PER_LOGICAL_PX as f64;
                let rect = if level {
                    Rect {
                        left: from,
                        top: 0.,
                        right: to,
                        bottom: cross,
                    }
                } else {
                    Rect {
                        left: 0.,
                        top: from,
                        right: cross,
                        bottom: to,
                    }
                };
                let (a, b) = pane.project(rect)?;
                let (lead, trail) = match (level, mirror) {
                    (false, _) => (a.y, b.y),
                    (true, false) => (a.x, b.x),
                    (true, true) => (b.x, a.x),
                };
                Ok(Track { index, lead, trail })
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Tracks {
            axis,
            scale: if mirror { -self.scale } else { self.scale },
            shown,
            around: [
                start.checked_sub(1).map(|at| axis.index(at)),
                (end < axis.shown()).then(|| axis.index(end)),
            ],
            inside: start == 0,
            settled: false,
        })
    }

    pub fn paint(
        &self,
        fonts: &mut Fonts,
        style: &TextStyle,
        area: DeviceRect,
        byte_limit: usize,
    ) -> Result<GridTile> {
        if area.width == 0
            || area.height == 0
            || area
                .x
                .checked_add(area.width)
                .is_none_or(|end| end > self.viewport.width())
            || area
                .y
                .checked_add(area.height)
                .is_none_or(|end| end > self.viewport.height())
        {
            return Err(RenderError::InvalidTile);
        }
        let count = (area.width as usize)
            .checked_mul(area.height as usize)
            .filter(|count| *count <= byte_limit.min(GlyphCanvas::MAX_BYTES) / 4)
            .ok_or(RenderError::ResourceLimit)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(count)
            .map_err(|_| RenderError::ResourceLimit)?;
        pixels.resize(count, [255; 4]);
        let mut tile = GridTile {
            version: self.version(),
            area,
            pixels,
            undrawn: Vec::new(),
        };
        let shown = || {
            self.visible.iter().filter_map(|cell| {
                let clip = intersect(cell.clip, area)?;
                Some((cell, clip))
            })
        };
        for (cell, clip) in shown() {
            if cell.selected {
                for y in 0..clip.height {
                    tile.row(clip, y).fill([222, 237, 255, 255]);
                }
            } else if !self.filled(cell) {
                let (a, b) = self.panes[cell.pane].project(cell.bounds)?;
                tile.frame(clip, false, a, b);
            }
        }
        for table in self.tables.unknown() {
            let range = table.range(self.sheet);
            if shown().any(|(cell, _)| table.contains(cell.address.row, cell.address.column)) {
                tile.undrawn.push(Location::Cells(range));
            }
        }
        for range in self.tables.unknown_pivots(self.sheet) {
            let within =
                |first: u32, count: u32, index: u32| (first..first + count).contains(&index);
            let seen = shown().any(|(cell, _)| {
                within(range.first_row, range.row_count, cell.address.row)
                    && within(range.first_column, range.column_count, cell.address.column)
            });
            if seen {
                tile.undrawn.push(Location::Cells(range));
            }
        }
        tile.undrawn.extend(self.sparks.lost.iter().cloned());
        for (index, pane) in self.panes.iter().enumerate() {
            self.decorate(index, pane, &mut tile, style)?;
        }
        for (cell, clip) in shown().filter(|(cell, _)| cell.selected) {
            let (a, b) = self.panes[cell.pane].project(cell.bounds)?;
            tile.frame(clip, true, a, b);
        }
        // A text at an angle leaves its cell, so it can reach a tile that does not show the cell.
        let texts = self.visible.iter().filter_map(|cell| {
            let reach = if self.leaves(cell) {
                self.panes[cell.pane].clip
            } else {
                cell.clip
            };
            Some((cell, intersect(reach, area)?))
        });
        for (cell, clip) in texts {
            let Some(placed) = self.placed(cell, fonts, style)? else {
                continue;
            };
            if placed.text.unformatted {
                let CellAddress { table, row, column } = cell.address;
                let location = Location::Cells(CellRange {
                    table,
                    first_row: row,
                    first_column: column,
                    row_count: 1,
                    column_count: 1,
                });
                if !tile.undrawn.contains(&location) {
                    tile.undrawn.push(location);
                }
            }
            let bounds = self.text_bounds(cell);
            let pane = &self.panes[cell.pane];
            let (a, b) = pane.project(bounds)?;
            let clip = if bounds == cell.bounds {
                clip
            } else {
                match pane.crop(a, b).and_then(|crop| intersect(crop, area)) {
                    Some(clip) => clip,
                    None => continue,
                }
            };
            let text = &placed.text;
            let [red, green, blue] = text.color.unwrap_or(INK);
            let runs = text.painted_runs();
            let mut ink = GlyphCanvas::new(clip.width, clip.height, byte_limit)?;
            for (number, &(index, at)) in placed.lines.iter().enumerate() {
                ink.set_line_rules(line_rules(placed.space, number + 1 == placed.lines.len()));
                let origin = DevicePoint {
                    x: at.x - f64::from(clip.x),
                    y: at.y - f64::from(clip.y),
                };
                ink.styled_line(
                    fonts,
                    &text.layout.lines[index],
                    origin,
                    [placed.scale; 2],
                    placed.angle,
                    [red, green, blue, 255],
                    &runs,
                )?;
            }
            tile.composite(clip, &ink);
        }
        self.draw(&mut tile, fonts, style)?;
        Ok(tile)
    }
}
