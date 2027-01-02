use super::*;
use crate::show::gradient::Gradient;
use eoc_model::memory::{self, Category};
use eoc_render::{DevicePoint, GlyphCanvas, LineRules, simd::Kernels};

fn pixels(value: i64, extent: i64, size: u32) -> usize {
    let factor = u128::from(size);
    let scale = extent as u128;
    ((value.clamp(0, extent) as u128 * factor + scale / 2) / scale) as usize
}

/// A color over pixels that hold their colors times their cover.
fn over(below: [u8; 4], [r, g, b, cover]: [u8; 4]) -> [u8; 4] {
    let cover = u32::from(cover);
    let above = [r, g, b, 255];
    std::array::from_fn(|i| {
        let sum = u32::from(above[i]) * cover + u32::from(below[i]) * (255 - cover);
        ((sum + 127) / 255) as u8
    })
}

impl Grid {
    pub(super) fn image(
        &self,
        fonts: &Fonts,
        width: u32,
        height: u32,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<ImagePage> {
        let [w, h] = self.size;
        let count = width as usize * height as usize;
        let (mut rgba, room) = memory::vector(Category::Tiles, count * 4)?;
        memory::pledge(room);
        rgba.resize(count * 4, 0);
        if let Some((fill, size)) = &self.ground {
            let [across, down] = [(w, width, 0), (h, height, 1)].map(|(span, count, side)| {
                let step = span as f64 / f64::from(count);
                let start = self.outside[side] as f64;
                move |i: usize| (i as f64 + 0.5) * step - start
            });
            let gradient = Gradient::new(fill, *size);
            for (y, row) in rgba.chunks_mut(width as usize * 4).enumerate() {
                if y.is_multiple_of(64) {
                    checkpoint(cancelled)?;
                }
                let v = down(y);
                if !(0.0..size[1] as f64).contains(&v) {
                    continue;
                }
                for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let u = across(x);
                    if (0.0..size[0] as f64).contains(&u) {
                        let color = match (fill, &gradient) {
                            (Fill::Solid(rgba), _) => *rgba,
                            (_, Some(gradient)) => gradient.sample(u, v)?,
                            _ => continue,
                        };
                        *pixel = over(*pixel, color);
                    }
                }
            }
        }
        for band in &self.bands {
            checkpoint(cancelled)?;
            let [x1, y1, x2, y2] = band.rect;
            let left = pixels(x1, w, width);
            let right = pixels(x2, w, width);
            let top = pixels(y1, h, height);
            let bottom = pixels(y2, h, height);
            let [r, g, b, alpha] = band.color;
            for y in top..bottom {
                if y.is_multiple_of(128) {
                    checkpoint(cancelled)?;
                }
                let row = y * width as usize;
                let pixels = rgba[(row + left) * 4..(row + right) * 4]
                    .as_chunks_mut::<4>()
                    .0;
                if alpha == 255 {
                    pixels.fill([r, g, b, 255]);
                } else {
                    for pixel in pixels {
                        *pixel = over(*pixel, [r, g, b, alpha]);
                    }
                }
            }
        }
        if !self.labels.is_empty() {
            let mut canvas =
                GlyphCanvas::new(width, height, LIMIT)?.with_line_rules(LineRules::SLIDE);
            let sx = f64::from(width) / w as f64;
            let sy = f64::from(height) / h as f64;
            for caption in &self.labels {
                checkpoint(cancelled)?;
                let line = &caption.line;
                let [r, g, b] = line.color;
                let origin = DevicePoint {
                    x: line.x as f64 * sx,
                    y: line.baseline as f64 * sy,
                };
                canvas.styled_line(
                    fonts,
                    &line.line,
                    origin,
                    [sx.min(sy); 2],
                    caption.angle,
                    [r, g, b, 255],
                    &caption.formats,
                )?;
            }
            let glyphs = canvas.premultiplied_rgba();
            let kernels = Kernels::active();
            for (dst, src) in rgba
                .chunks_mut(4 * 1_048_576)
                .zip(glyphs.chunks(4 * 1_048_576))
            {
                checkpoint(cancelled)?;
                kernels.blend(dst, src);
            }
        }
        for part in rgba.chunks_mut(4 * 1_048_576) {
            checkpoint(cancelled)?;
            Kernels::active().straighten(part);
        }
        Ok(ImagePage {
            width,
            height,
            rgba,
        })
    }
}
