// [MS-EMF] §2.3.1 and [MS-WMF] §§2.2.2.9, 2.3.1.
use tiny_skia::{FilterQuality, PixmapPaint};

use super::*;
use crate::simd::Kernels;

const SRCCOPY: u32 = 0x00cc_0020;

struct Transfer {
    at: Point,
    extent: Point,
    source: Point,
    size: Point,
    scans: Option<u32>,
    opacity: u8,
    alpha: bool,
}

impl Transfer {
    fn new(at: Point, extent: Point, source: Point, size: Point) -> Self {
        Self {
            at,
            extent,
            source,
            size,
            scans: None,
            opacity: 255,
            alpha: false,
        }
    }
}

pub(super) fn pattern(c: &mut Canvas, at: Point, extent: Point, op: u32) -> Result<()> {
    support(c.path.is_none())?;
    let brush = c.state.brush;
    let color = match op {
        0x0000_0042 => Some([0; 3]),
        0x00ff_0062 => Some([255; 3]),
        0x00f0_0021 => brush,
        _ => return Err(Unsupported),
    };
    let bounds = path::rect(at, at + extent)?;
    c.state.brush = color;
    let result = c.draw(PathBuilder::from_rect(bounds), path::Draw::Fill);
    c.state.brush = brush;
    result
}

pub(super) fn emf(c: &mut Canvas, kind: u32, r: Record<'_>) -> Result<()> {
    let fixed = match kind {
        76 => 100,
        77 | 114 => 108,
        80 => 76,
        81 => 80,
        _ => return Err(Unsupported),
    };
    require(r.len() >= fixed)?;
    let at = r.point(24)?;
    let (transfer, offset) = if matches!(kind, 80 | 81) {
        support(r.u32(64)? == 0)?;
        let size = r.point(40)?;
        let extent = if kind == 81 { r.point(72)? } else { size };
        let mut t = Transfer::new(at, extent, r.point(32)?, size);
        if kind == 80 {
            support(r.u32(68)? == 0)?;
            t.scans = Some(r.u32(72)?);
        } else if r.u32(68)? != SRCCOPY {
            return pattern(c, at, extent, r.u32(68)?);
        }
        (t, 48)
    } else {
        let extent = r.point(32)?;
        if kind != 114 && r.u32(40)? != SRCCOPY {
            return pattern(c, at, extent, r.u32(40)?);
        }
        support(r.u32(80)? == 0 && emf::xform(r, 52)?.is_identity())?;
        let size = if kind == 76 { extent } else { r.point(100)? };
        let mut t = Transfer::new(at, extent, r.point(44)?, size);
        if kind == 114 {
            let [op, flags, opacity, alpha] = r.bytes(40)?;
            support(op == 0 && flags == 0 && alpha <= 1)?;
            t.opacity = opacity;
            t.alpha = alpha == 1;
        }
        (t, 84)
    };
    let info = r.u32(offset)? as usize;
    let len = r.u32(offset + 4)? as usize;
    let bits = r.u32(offset + 8)? as usize;
    let size = r.u32(offset + 12)? as usize;
    let header = r.slice(info, len)?;
    require(info >= fixed && bits >= info + len && bits.is_multiple_of(4))?;
    let bitmap = Bitmap::new(header)?;
    require(len >= bitmap.offset)?;
    bitmap.draw(c, r.slice(bits, size)?, transfer)
}

pub(super) fn wmf(c: &mut Canvas, kind: u16, r: Record<'_>) -> Result<()> {
    let (transfer, offset) = if kind == 0x0d33 {
        support(r.u16(6)? == 0 && r.u16(10)? == 0)?;
        let size = r.yx(16)?;
        let mut t = Transfer::new(r.yx(20)?, size, r.yx(12)?, size);
        t.scans = Some(u32::from(r.u16(8)?));
        (t, 24)
    } else {
        support(r.u32(6)? == SRCCOPY)?;
        if kind == 0x0f43 {
            support(r.u16(10)? == 0)?;
        } else {
            support(r.len() / 2 != usize::from(kind >> 8) + 3)?;
        }
        let offset = match kind {
            0x0940 => 22,
            0x0b41 => 26,
            0x0f43 => 28,
            _ => return Err(Unsupported),
        };
        let extent = r.yx(offset - 8)?;
        let size = if kind == 0x0940 {
            extent
        } else {
            r.yx(offset - 16)?
        };
        (
            Transfer::new(r.yx(offset - 4)?, extent, r.yx(offset - 12)?, size),
            offset,
        )
    };
    let header = r.tail(offset)?;
    let bitmap = Bitmap::new(header)?;
    bitmap.draw(c, header.tail(bitmap.offset)?, transfer)
}

struct Bitmap<'a> {
    width: usize,
    height: usize,
    top_down: bool,
    bpp: usize,
    stride: usize,
    palette: Record<'a>,
    offset: usize,
}

impl<'a> Bitmap<'a> {
    fn new(r: Record<'a>) -> Result<Self> {
        let header_size = r.u32(0)?;
        if header_size == 124 && r.u32(56)? == 0x4c49_4e4b {
            return Err(ImageError::ExternalContent);
        }
        support(header_size == 40)?;
        let width = r.int(4)?;
        let height = r.int(8)?;
        require(width > 0 && height != i32::MIN && r.u16(12)? == 1)?;
        pixel_bytes(width as u32, height.unsigned_abs())?;
        let top_down = height < 0;
        let (width, height) = (width as usize, height.unsigned_abs() as usize);
        let bpp = usize::from(r.u16(14)?);
        support(matches!(bpp, 1 | 4 | 8 | 16 | 24 | 32) && r.u32(16)? == 0)?;
        let stride = (width * bpp).div_ceil(32) * 4;
        let size = r.u32(20)? as usize;
        require(size == 0 || size == stride * height)?;
        let mut colors = r.u32(32)? as usize;
        if bpp <= 8 {
            require(colors <= 1 << bpp)?;
            if colors == 0 {
                colors = 1 << bpp;
            }
        }
        let palette = r.slice(40, colors * 4)?;
        Ok(Self {
            width,
            height,
            top_down,
            bpp,
            stride,
            palette,
            offset: 40 + palette.len(),
        })
    }

    fn pixel(&self, line: Record<'_>, x: usize) -> Result<[u8; 4]> {
        let [b, g, r] = match self.bpp {
            1 | 4 | 8 => {
                let bit = x * self.bpp;
                let byte = usize::from(line.0[bit / 8]);
                let index = (byte >> (8 - bit % 8 - self.bpp)) & ((1 << self.bpp) - 1);
                self.palette.bytes(index * 4)?
            }
            16 => {
                let word = line.u16(x * 2)?;
                let expand = |v: u16| (((v & 31) * 255 + 15) / 31) as u8;
                [expand(word), expand(word >> 5), expand(word >> 10)]
            }
            24 => line.bytes(x * 3)?,
            _ => return Err(Unsupported),
        };
        Ok([r, g, b, 255])
    }

    fn draw(&self, c: &mut Canvas, bits: Record<'_>, t: Transfer) -> Result<()> {
        support(c.path.is_none() && (!t.alpha || self.bpp == 32))?;
        bits.exact(self.stride * self.height)?;
        let src = path::rect(t.source, t.source + t.size)?;
        require(src.left() >= 0.0 && src.top() >= 0.0)?;
        let (width, height) = (src.width() as usize, src.height() as usize);
        let (left, mut top) = (src.left() as usize, src.top() as usize);
        require(left + width <= self.width && top + height <= self.height)?;
        if let Some(lines) = t.scans {
            support(lines as usize == self.height)?;
            top = self.height - top - height;
        }
        let sx = t.extent.x / t.size.x;
        let sy = t.extent.y / t.size.y;
        let x = t.at.x + if t.size.x < 0.0 { t.extent.x } else { 0.0 };
        let y = t.at.y + if t.size.y < 0.0 { t.extent.y } else { 0.0 };
        let map = Transform::from_row(sx, 0.0, 0.0, sy, x, y);
        let transform = checked_transform(map.post_concat(c.state.map.transform()?))?;
        let bounds = Rect::from_xywh(0.0, 0.0, src.width(), src.height()).ok_or(InvalidData)?;
        c.reserve_area(bounds, transform, 1.0)?;
        c.work((width * height) as u64)?;
        let (scale_x, scale_y) = transform.get_scale();
        support(c.state.stretch >= 3 || (scale_x >= 1.0 && scale_y >= 1.0))?;
        let mut source = pixmap(width as u32, height as u32)?;
        let kernels = Kernels::active();
        for (y, row) in source.data_mut().chunks_exact_mut(width * 4).enumerate() {
            let row_index = if self.top_down {
                top + y
            } else {
                self.height - 1 - top - y
            };
            let line = bits.slice(row_index * self.stride, self.stride)?;
            if self.bpp == 32 {
                row.copy_from_slice(line.slice(left * 4, width * 4)?.0);
                let colors = row.as_chunks_mut::<4>().0;
                if t.alpha {
                    require(colors.iter().all(|&[b, g, r, a]| b.max(g).max(r) <= a))?;
                } else {
                    colors.iter_mut().for_each(|color| color[3] = 255);
                }
                kernels.swap_red_blue(row);
                continue;
            }
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = self.pixel(line, left + x)?;
            }
        }
        let paint = PixmapPaint {
            opacity: f32::from(t.opacity) / 255.0,
            quality: if c.state.stretch == 4 {
                FilterQuality::Bilinear
            } else {
                FilterQuality::Nearest
            },
            ..PixmapPaint::default()
        };
        c.pixels.draw_pixmap(
            0,
            0,
            source.as_ref(),
            &paint,
            transform,
            c.state.clip.as_deref(),
        );
        Ok(())
    }
}
