use super::{GridCell, GridLayout, Result, panes::intersect};
use eoc_model::{CellDirection, EditTarget, Version};
use eoc_render::{
    DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, GlyphCanvas, MAX_EMU, RenderError, styled_ranges,
};
use eoc_text::{Fonts, Paragraph, TextLayout, TextStyle};

const INSET: i64 = 2 * EMU_PER_LOGICAL_PX;
const QUARTER: i32 = 90 * 60_000;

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

struct CellText {
    layout: TextLayout,
    rgba: [u8; 4],
}

impl GridLayout<'_> {
    fn shape(
        &self,
        cell: &GridCell,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<CellText>> {
        let address = cell.address;
        let Some(item) = self.table.cell(address.row, address.column) else {
            return Ok(None);
        };
        if item.text.is_empty() {
            return Ok(None);
        }
        let formats = self
            .snapshot
            .model()
            .layout_formats(EditTarget::Cell(address))?;
        let first = formats.first().filter(|run| run.bytes.start == 0);
        let rgba = first
            .and_then(|run| run.format.color_rgb)
            .map_or([27, 33, 43, 255], |[r, g, b]| [r, g, b, 255]);
        let ranges = styled_ranges(style, formats);
        let size = ranges
            .iter()
            .map(|run| run.style.size_emu)
            .max()
            .unwrap_or(style.size_emu);
        let line_height = size.checked_mul(6).ok_or(RenderError::InvalidGeometry)? / 5;
        let extent = match cell.direction {
            CellDirection::TopToBottom | CellDirection::BottomToTop => {
                cell.bounds.bottom - cell.bounds.top
            }
            _ => cell.bounds.right - cell.bounds.left,
        };
        let limit = if cell.wrap {
            (extent as i64 - 2 * INSET).max(1)
        } else {
            MAX_EMU as i64
        };
        let mut paragraph = Paragraph::new(limit, line_height);
        paragraph.rtl = Some(cell.direction == CellDirection::RightToLeft);
        let layout = fonts.layout(&item.text, style, &ranges, &paragraph)?;
        Ok(Some(CellText { layout, rgba }))
    }

    /// Shape one visible fragment with the same uncut cell dimensions used when painting tiles.
    pub fn text(
        &self,
        index: usize,
        fonts: &mut Fonts,
        style: &TextStyle,
    ) -> Result<Option<TextLayout>> {
        let cell = self.visible.get(index).ok_or(RenderError::InvalidGrid)?;
        Ok(self.shape(cell, fonts, style)?.map(|text| text.layout))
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
        let pad = INSET as f64 * self.scale;
        for cell in &self.visible {
            let Some(clip) = intersect(cell.clip, area) else {
                continue;
            };
            let (a, b) = self.panes[cell.pane].project(cell.bounds)?;
            tile.background(clip, cell, a, b);
            let Some(text) = self.shape(cell, fonts, style)? else {
                continue;
            };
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
                ink.line(fonts, line, origin, self.scale, angle, text.rgba)?;
            }
            tile.composite(clip, &ink);
        }
        Ok(tile)
    }
}
