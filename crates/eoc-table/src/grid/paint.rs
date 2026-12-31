use super::{GridCell, GridLayout, GridView, Result, panes::intersect};
use crate::format::{FormatError, Formatted, NumberFormat, ValueKind};
use eoc_model::{
    CalculatedValue, CellAddress, CellDirection, CellValue, ConditionalStyle, EditTarget, Format,
    Model, Snapshot, Table, TextFormat, Version,
};
use eoc_render::{
    DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, GlyphCanvas, MAX_EMU, RenderError, styled_ranges,
    text_style,
};
use eoc_text::{Fonts, Paragraph, StyledRange, TextLayout, TextStyle};
use std::sync::LazyLock;

/// Padding between a cell edge and its text.
pub const CELL_INSET: i64 = 2 * EMU_PER_LOGICAL_PX;
const QUARTER: i32 = 90 * 60_000;
const INK: [u8; 3] = [27, 33, 43];

#[derive(Debug)]
pub struct GridTile {
    version: Version,
    area: DeviceRect,
    pixels: Vec<[u8; 4]>,
}

impl GridTile {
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

    fn background(&mut self, area: DeviceRect, cell: &GridCell, a: DevicePoint, b: DevicePoint) {
        let (fill, line) = if cell.selected {
            ([222, 237, 255, 255], [41, 104, 194, 255])
        } else {
            ([255; 4], [205, 211, 219, 255])
        };
        let fill = match cell.conditional.as_ref().and_then(|s| s.fill_rgb) {
            Some([r, g, b]) => [r, g, b, 255],
            None => fill,
        };
        for y in 0..area.height {
            let py = f64::from(area.y + y) + 0.5;
            let row = self.row(area, y);
            if py - a.y < 1. && cell.selected || b.y - py <= 1. {
                row.fill(line);
            } else {
                row.fill(fill);
                if cell.selected && f64::from(area.x) + 0.5 - a.x < 1. {
                    row[0] = line;
                }
                if b.x - (f64::from(area.x + area.width) - 0.5) <= 1. {
                    row[row.len() - 1] = line;
                }
            }
        }
    }

    fn composite(&mut self, area: DeviceRect, ink: &GlyphCanvas) {
        let stride = area.width as usize * 4;
        for (y, source) in ink.premultiplied_rgba().chunks_exact(stride).enumerate() {
            for (src, dst) in source
                .as_chunks::<4>()
                .0
                .iter()
                .zip(self.row(area, y as u32))
            {
                if src[3] == 0 {
                    continue;
                }
                let inverse = 255 - u16::from(src[3]);
                for i in 0..3 {
                    dst[i] = (u16::from(src[i]) + (u16::from(dst[i]) * inverse + 127) / 255)
                        .min(255) as u8;
                }
            }
        }
    }
}

/// One cell's shaped text, independent of the view or page that asked for it.
pub struct CellText {
    /// The displayed string, including measured fills.
    pub value: Formatted,
    pub layout: TextLayout,
    /// The cell's explicit color. None leaves the default ink to the surface.
    pub color: Option<[u8; 3]>,
    pub format: Format,
    /// Character runs of the stored text. Empty when the displayed string differs from it.
    pub runs: Vec<TextFormat>,
}

pub struct CellFrame<'a> {
    pub address: CellAddress,
    pub conditional: Option<&'a ConditionalStyle>,
    pub wrap: bool,
    pub direction: CellDirection,
    /// The unscaled cell size along the text line.
    pub extent: i64,
}

fn format_error(error: FormatError) -> RenderError {
    if error == FormatError::Limit {
        RenderError::ResourceLimit
    } else {
        RenderError::InvalidGrid
    }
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

fn display(
    table: &Table,
    at: CellAddress,
    value: &CalculatedValue,
    locale: crate::format::Locale,
    date_system: crate::format::DateSystem,
) -> Result<Formatted> {
    static GENERAL: LazyLock<NumberFormat> =
        LazyLock::new(|| NumberFormat::parse("General").unwrap());
    match table.number_format(at.row, at.column) {
        None => GENERAL.render(value, locale, date_system),
        Some(code) => {
            NumberFormat::parse(code).and_then(|format| format.render(value, locale, date_system))
        }
    }
    .map_err(format_error)
}

fn cell_styles(
    model: &Model,
    table: &Table,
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
        if let Some(id) = model.object_style(at.table)? {
            base = model.resolve_style(id)?;
        }
        if let Some(id) = table.cell(at.row, at.column).and_then(|c| c.style) {
            base.overlay(&model.resolve_style(id)?);
        }
        if table
            .grid()
            .is_some_and(|grid| grid.is_bold(at.row, at.column))
        {
            base.bold = Some(true);
        }
    }
    if let Some(style) = conditional {
        base.overlay(&style.font);
        for run in &mut formats {
            run.format.overlay(&style.font);
        }
    }
    Ok((base, formats))
}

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
    )?;
    if value.text.is_empty() {
        return Ok(0);
    }
    let (base, formats) = cell_styles(model, table, at, Some(conditional))?;
    let direction = table
        .grid()
        .map(|g| g.direction(at.row, at.column))
        .unwrap_or_default();
    let projected = text_style(style, &base);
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
            .checked_add(2 * CELL_INSET)
            .ok_or(RenderError::InvalidGeometry)?,
    )
    .map_err(|_| RenderError::InvalidGeometry)
}

pub(crate) fn shown_value(
    snapshot: &Snapshot,
    table: &Table,
    at: CellAddress,
    locale: crate::format::Locale,
    date_system: crate::format::DateSystem,
) -> Result<Formatted> {
    let (r, c) = (at.row, at.column);
    let cached = snapshot
        .result(at)
        .or_else(|| snapshot.model().formula_cache(at));
    let input;
    let value = if let Some(result) = cached {
        result
    } else {
        input = match table.value(r, c) {
            CellValue::Blank => return Ok(Formatted::new(ValueKind::Blank)),
            CellValue::Boolean(b) => CalculatedValue::Boolean(b),
            CellValue::Error(e) => CalculatedValue::Error(e),
            CellValue::Number(n) => CalculatedValue::Number(n),
            CellValue::Text(text) => CalculatedValue::Text(text),
            CellValue::Formula(_) => match table.cell(r, c) {
                Some(item) if !item.text.is_empty() => CalculatedValue::Text(item.text.clone()),
                _ => return Ok(Formatted::new(ValueKind::Blank)),
            },
        };
        &input
    };
    display(table, at, value, locale, date_system)
}

/// Shape a formatted value with the cell's fonts, fills and wrapping. The table owns the address.
pub fn shape_cell(
    model: &Model,
    table: &Table,
    cell: &CellFrame<'_>,
    mut value: Formatted,
    fonts: &mut Fonts,
    style: &TextStyle,
) -> Result<Option<CellText>> {
    if value.text.is_empty() && value.fill.is_none() {
        return Ok(None);
    }
    let source = EditTarget::Cell(cell.address).text(model)?;
    let (base, formats) = cell_styles(model, table, cell.address, cell.conditional)?;
    let color = cell
        .conditional
        .and_then(|s| s.font.color_rgb)
        .or_else(|| value.color.and_then(|c| c.default_rgb()))
        .or(base.color_rgb);
    let width = (cell.extent - 2 * CELL_INSET).max(1);
    let rtl = cell.direction == CellDirection::RightToLeft;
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
    let mut paragraph = Paragraph::new(if cell.wrap { width } else { MAX_EMU as i64 }, line_height);
    paragraph.rtl = Some(rtl);
    let layout = fonts.layout(&value.text, style, &ranges, &paragraph)?;
    Ok(Some(CellText {
        layout,
        color,
        value,
        format: base,
        runs,
    }))
}

impl GridLayout<'_> {
    fn value(&self, cell: &GridCell) -> Result<Formatted> {
        shown_value(
            self.snapshot,
            self.table,
            cell.address,
            self.locale,
            self.date_system,
        )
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
        let extent = match cell.direction {
            CellDirection::TopToBottom | CellDirection::BottomToTop => {
                cell.bounds.bottom - cell.bounds.top
            }
            _ => cell.bounds.right - cell.bounds.left,
        };
        let frame = CellFrame {
            address: cell.address,
            conditional: cell.conditional.as_deref(),
            wrap: cell.wrap,
            direction: cell.direction,
            extent: extent as i64,
        };
        shape_cell(
            self.snapshot.model(),
            self.table,
            &frame,
            self.value(cell)?,
            fonts,
            style,
        )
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
        };
        let pad = CELL_INSET as f64 * self.scale;
        for cell in &self.visible {
            let Some(clip) = intersect(cell.clip, area) else {
                continue;
            };
            let (a, b) = self.panes[cell.pane].project(cell.bounds)?;
            tile.background(clip, cell, a, b);
            let Some(text) = self.shape(cell, fonts, style)? else {
                continue;
            };
            let [red, green, blue] = text.color.unwrap_or(INK);
            let mut ink = GlyphCanvas::new(clip.width, clip.height, byte_limit)?;
            for line in &text.layout.lines {
                let baseline = (line.offset as f64 + line.ascent as f64) * self.scale;
                let (x, y, angle) = match cell.direction {
                    CellDirection::LeftToRight => (a.x + pad, a.y + baseline, 0),
                    CellDirection::RightToLeft => (
                        b.x - pad - line.advance as f64 * self.scale,
                        a.y + baseline,
                        0,
                    ),
                    CellDirection::TopToBottom => (b.x - baseline, a.y + pad, QUARTER),
                    CellDirection::BottomToTop => (a.x + baseline, b.y - pad, -QUARTER),
                };
                let origin = DevicePoint {
                    x: x - f64::from(clip.x),
                    y: y - f64::from(clip.y),
                };
                ink.line(
                    fonts,
                    line,
                    origin,
                    self.scale,
                    angle,
                    [red, green, blue, 255],
                )?;
            }
            tile.composite(clip, &ink);
        }
        Ok(tile)
    }
}
