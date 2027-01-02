use super::{Point, Rect, RenderError, Result, mirror, multiply, pixel};
use eoc_model::Shadow;
use eoc_model::memory::{self, Category};
use sha2::{Digest, Sha256};
use tiny_skia::Pixmap;

#[derive(Debug)]
pub(super) struct Mask {
    pub(super) bounds: Rect,
    width: u32,
    height: u32,
    opacity: Vec<u8>,
    color: [u8; 4],
}

fn blur(source: &[u8], target: &mut [u8], width: usize, radius: usize) {
    let height = source.len() / width;
    let size = 2 * radius + 1;
    for (y, row) in source.chunks_exact(width).enumerate() {
        let mut sum: usize = row[..radius].iter().map(|v| usize::from(*v)).sum();
        for x in 0..width {
            if let Some(&next) = row.get(x + radius) {
                sum += usize::from(next);
            }
            if x > radius {
                sum -= usize::from(row[x - radius - 1]);
            }
            target[x * height + y] = ((sum + radius) / size) as u8;
        }
    }
}

impl Mask {
    pub(super) fn new(
        canvas: &Pixmap,
        rect: Rect,
        effect: Shadow,
        remaining: &mut usize,
    ) -> Result<Self> {
        let sx = (rect.right - rect.left) / f64::from(canvas.width());
        let sy = (rect.bottom - rect.top) / f64::from(canvas.height());
        let rx = (effect.blur_emu as f64 / sx).ceil() as u32;
        let ry = (effect.blur_emu as f64 / sy).ceil() as u32;
        let pad = |size: u32, r: u32| {
            r.checked_mul(2)
                .and_then(|delta| size.checked_add(delta))
                .ok_or(RenderError::ResourceLimit)
        };
        let width = pad(canvas.width(), rx)?;
        let height = pad(canvas.height(), ry)?;
        let count =
            crate::image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)? / 4;
        *remaining = remaining
            .checked_sub(count)
            .ok_or(RenderError::ResourceLimit)?;
        memory::claim(Category::Tiles, count as u64)?;
        let [x, y] = effect.offset_emu.map(|n| n as f64);
        let dx = f64::from(rx) * sx;
        let dy = f64::from(ry) * sy;
        let bounds = Rect {
            left: rect.left + x - dx,
            top: rect.top + y - dy,
            right: rect.right + x + dx,
            bottom: rect.bottom + y + dy,
        };
        bounds.validate()?;
        let mut opacity = vec![0; count];
        for (index, row) in canvas
            .pixels()
            .chunks_exact(canvas.width() as usize)
            .enumerate()
        {
            let start = (index + ry as usize) * width as usize + rx as usize;
            for (out, color) in opacity[start..].iter_mut().zip(row) {
                *out = color.alpha();
            }
        }
        if rx > 0 || ry > 0 {
            let _room = memory::reserve(Category::Scratch, count as u64)?;
            let mut scratch = vec![0; count];
            blur(&opacity, &mut scratch, width as usize, rx as usize);
            blur(&scratch, &mut opacity, height as usize, ry as usize);
        }
        Ok(Self {
            bounds,
            width,
            height,
            opacity,
            color: effect.rgba,
        })
    }

    pub(super) fn hash(&self, hash: &mut Sha256) {
        hash.update(self.width.to_le_bytes());
        hash.update(self.height.to_le_bytes());
        hash.update(self.color);
        hash.update(&self.opacity);
    }

    #[cfg(feature = "gpu")]
    pub(super) fn raster(&self) -> (Rect, super::Raster<'_>, [u8; 4]) {
        let raster = super::Raster {
            bytes: &self.opacity,
            width: self.width,
            height: self.height,
        };
        (self.bounds, raster, self.color)
    }

    pub(super) fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub(super) fn texel(&self, x: usize, y: usize, opacity: u8) -> [u8; 4] {
        let [r, g, b, a] = self.color;
        let covered = multiply(a, self.opacity[y * self.width as usize + x]);
        [r, g, b, multiply(covered, opacity)]
    }

    // The offset turns and flips with the shape, as in the model's shadow bounds.
    pub(super) fn flip(&mut self, center: Point, flips: [bool; 2]) {
        self.bounds = mirror(self.bounds, center, flips);
    }

    pub(super) fn at(&self, at: Point, flips: [bool; 2], opacity: u8) -> [u8; 4] {
        let rect = self.bounds;
        if !rect.contains(at) {
            return [0; 4];
        }
        let x = pixel(
            (at.x - rect.left) / (rect.right - rect.left),
            self.width,
            flips[0],
        );
        let y = pixel(
            (at.y - rect.top) / (rect.bottom - rect.top),
            self.height,
            flips[1],
        );
        self.texel(x, y, opacity)
    }
}
