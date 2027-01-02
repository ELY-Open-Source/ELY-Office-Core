use super::metrics::fitted_padding;
use super::{
    GridCell, GridLayout, GridView, Result,
    axis::{Axis, Window},
    panes::{Pane, intersect},
    place::{TextFrame, centered_columns, line_rules, place},
};
use crate::drawings::{self, Artwork};
use crate::format::{FormatError, Formatted, NumberFormat, ValueKind};
use crate::surface::{self, CellOverlay, Track, Tracks};
use eoc_model::{
    CalculatedValue, CellAddress, CellDirection, CellHorizontal, CellRange, CellValue,
    CellVertical, ConditionalStyle, EditTarget, Format, Location, Model, ModelError, Object,
    SheetGraphic, Snapshot, Strike, Table, TextFormat, Underline, Version,
};
use eoc_render::chart::ChartForm;
use eoc_render::{
    CellSurface, CellTarget, DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, EMU_PER_PT, GlyphCanvas,
    MAX_EMU, Rect, RenderError, simd::Kernels, styled_ranges, text_style,
};
use eoc_text::{Fonts, Paragraph, Shift, StyledRange, TextLayout, TextStyle};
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
    /// For `TextFrame::insets`.
    pub insets: [i64; 2],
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
    pub conditional: Option<&'a ConditionalStyle>,
    pub wrap: bool,
    pub text: TextFrame,
}

fn format_error(error: FormatError) -> RenderError {
    if error == FormatError::Limit {
        RenderError::ResourceLimit
    } else {
        RenderError::InvalidGrid
    }
}

/// The margins of Excel 16.0.20625: a quarter of a digit on both sides and one point more on the left.
/// See bench/office/excel_underline.ps1 and excel_icon_place.ps1.
fn insets(fonts: &mut Fonts, style: &TextStyle) -> Result<[i64; 2]> {
    let paragraph = Paragraph::new(MAX_EMU as i64, style.size_emu);
    let quarter = measured_width(fonts, "0", style, &paragraph)? as i64 / 4;
    Ok([quarter + EMU_PER_PT, quarter])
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
    table: &Table,
    at: CellAddress,
    value: &CalculatedValue,
    locale: crate::format::Locale,
    date_system: crate::format::DateSystem,
) -> std::result::Result<Formatted, FormatError> {
    match table.number_format(at.row, at.column) {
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

fn cell_styles(
    model: &Model,
    at: CellAddress,
    conditional: Option<&ConditionalStyle>,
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

/// The width that fits a column to one cell, before it is rounded up to whole logical pixels.
pub(crate) fn natural_width(
    view: &GridView,
    model: &Model,
    at: CellAddress,
    value: &CalculatedValue,
    conditional: &ConditionalStyle,
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<u64> {
    let table = crate::workbook::table(model, at.table)?;
    let value = display(
        table,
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
    let direction = table
        .grid()
        .map(|g| g.direction(at.row, at.column))
        .unwrap_or_default();
    let projected = text_style(style, &base);
    let measure = Paragraph::new(MAX_EMU as i64, projected.size_emu);
    let digit = measured_width(fonts, "0", &projected, &measure)?;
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
    paragraph.rtl = Some(direction == CellDirection::RightToLeft);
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
    let layout = fonts.layout(&value.text, face, &ranges, &paragraph)?;
    let advance = match direction {
        CellDirection::BottomToTop | CellDirection::TopToBottom => layout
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
        |value| display(table, at, &value, locale, date_system).map_err(format_error),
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
    if value.text.is_empty() && value.fill.is_none() {
        return Ok(None);
    }
    let source = EditTarget::Cell(cell.address).text(model)?;
    let (base, formats) = cell_styles(model, cell.address, cell.conditional)?;
    let style = &sheet_style(style);
    let color = cell
        .conditional
        .and_then(|s| s.font.color_rgb)
        .or_else(|| value.color.and_then(|c| c.default_rgb()))
        .or(base.color_rgb);
    let alignment = &cell.text.alignment;
    if alignment.stacked && value.kind == ValueKind::Text {
        let mut upright = String::with_capacity(value.text.len() * 2);
        let edges: Vec<_> = eoc_text::boundaries(&value.text).map(|b| b.utf8).collect();
        for pair in edges.windows(2) {
            if !upright.is_empty() {
                upright.push('\n');
            }
            upright.push_str(&value.text[pair[0]..pair[1]]);
        }
        value.text = upright;
        value.padding.clear();
    }
    // Wrapping applies to text only. A broken number could be read as two values.
    let wrap = value.kind == ValueKind::Text
        && alignment.rotation == 0
        && (cell.wrap
            || matches!(
                alignment.horizontal,
                CellHorizontal::Justify | CellHorizontal::Distributed
            )
            || matches!(
                alignment.vertical,
                CellVertical::Justify | CellVertical::Distributed
            ));
    let rtl = cell.text.direction == CellDirection::RightToLeft;
    let insets = insets(fonts, &text_style(style, &base))?;
    let frame = TextFrame {
        insets,
        ..cell.text
    };
    let width = frame.room().max(1);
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
    let layout = fonts.layout(&value.text, style, &ranges, &paragraph)?;
    let lined = base.underline.unwrap_or_default() != Underline::None
        || base.strike.unwrap_or_default() != Strike::None;
    if runs.is_empty() && lined {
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
        insets,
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
        display(self.table, at, &value, self.locale, self.date_system)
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
            text: self.text_frame(cell, value.kind),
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

    fn text_frame(&self, cell: &GridCell, kind: ValueKind) -> TextFrame {
        let bounds = self.text_bounds(cell);
        TextFrame {
            size: [
                (bounds.right - bounds.left) as i64,
                (bounds.bottom - bounds.top) as i64,
            ],
            direction: cell.direction,
            kind,
            lead: cell.mark.as_ref().map_or(0, |mark| mark.lead()),
            insets: [CELL_INSET; 2],
            line: self.lines.as_ref().map(|lines| {
                let at = cell.address;
                let region = self.merges.region(at.row, at.column);
                let last = region.map_or(at.row, |(rows, _)| rows.end - 1);
                lines.place(self.table, [at.row, last], at.column)
            }),
            alignment: self
                .table
                .grid()
                .and_then(|grid| grid.look(cell.address.row, cell.address.column))
                .map(|look| look.alignment)
                .unwrap_or_default(),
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
            insets: text.insets,
            ..self.text_frame(cell, text.value.kind)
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
        art.paint(&mut ink, frame, self.scale, fonts)?;
        Ok(ink)
    }

    fn draw(&self, tile: &mut GridTile, fonts: &mut Fonts, style: &TextStyle) -> Result<()> {
        for item in &self.drawings {
            let Some(clip) = intersect(item.area, tile.area) else {
                continue;
            };
            let drawing = &self.table.drawings()[item.index];
            // One surface per frame serves every tile, so their edges meet.
            let ink = item.ink.get_or_init(|| {
                let form = ChartForm::Screen;
                Artwork::new(form, self.snapshot, drawing, item.size, fonts, style)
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

    fn filled(&self, cell: &GridCell) -> bool {
        cell.conditional
            .as_ref()
            .is_some_and(|style| style.fill_rgb.is_some())
            || self
                .table
                .grid()
                .and_then(|grid| grid.look(cell.address.row, cell.address.column))
                .is_some_and(|look| look.fill.is_some())
            || self
                .tables
                .fill(cell.address.row, cell.address.column)
                .is_some()
    }

    /// Fills and borders of one pane, resolved the same way for every tile that shows it.
    fn decorate(&self, index: usize, pane: &Pane, tile: &mut GridTile) -> Result<()> {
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
        for cell in self.visible.iter().filter(|cell| cell.pane == index) {
            let fill = cell.conditional.as_ref().and_then(|s| s.fill_rgb);
            if fill.is_some() || cell.mark.is_some() {
                let mark = cell.mark.as_deref().cloned().unwrap_or_default();
                let overlay = CellOverlay { fill, ..mark };
                rules.insert((cell.address.row, cell.address.column), overlay);
            }
        }
        let scene = surface::scene(
            self.table,
            &self.tables,
            &self.merges,
            &rows,
            &columns,
            None,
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
        for (index, pane) in self.panes.iter().enumerate() {
            self.decorate(index, pane, &mut tile)?;
        }
        for (cell, clip) in shown().filter(|(cell, _)| cell.selected) {
            let (a, b) = self.panes[cell.pane].project(cell.bounds)?;
            tile.frame(clip, true, a, b);
        }
        for (cell, clip) in shown() {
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
