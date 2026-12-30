use super::*;
use eoc_render::{DevicePoint, GlyphCanvas};

fn pixels(value: i64, extent: i64, size: u32) -> usize {
    let factor = u128::from(size);
    let scale = extent as u128;
    ((value.clamp(0, extent) as u128 * factor + scale / 2) / scale) as usize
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
        let mut rgba = Vec::new();
        rgba.try_reserve_exact(count * 4)
            .map_err(|_| Error::Limit)?;
        rgba.resize(count * 4, 0);
        for band in &self.bands {
            checkpoint(cancelled)?;
            let [x1, y1, x2, y2] = band.rect;
            let left = pixels(x1, w, width);
            let right = pixels(x2, w, width);
            let top = pixels(y1, h, height);
            let bottom = pixels(y2, h, height);
            let [r, g, b] = band.color;
            for y in top..bottom {
                if y.is_multiple_of(128) {
                    checkpoint(cancelled)?;
                }
                let row = y * width as usize;
                rgba[(row + left) * 4..(row + right) * 4]
                    .as_chunks_mut::<4>()
                    .0
                    .fill([r, g, b, 255]);
            }
        }
        if !self.labels.is_empty() {
            let mut canvas = GlyphCanvas::new(width, height, LIMIT)?;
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
                canvas.line(
                    fonts,
                    &line.line,
                    origin,
                    sx.min(sy),
                    caption.angle,
                    [r, g, b, 255],
                )?;
            }
            let glyphs = canvas.premultiplied_rgba();
            for (dst, src) in rgba
                .chunks_mut(4 * 1_048_576)
                .zip(glyphs.chunks(4 * 1_048_576))
            {
                checkpoint(cancelled)?;
                for (pixel, ink) in dst
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                {
                    if ink[3] != 0 {
                        bitmap::blend(pixel, ink);
                    }
                }
                bitmap::straight(dst);
            }
        }
        Ok(ImagePage {
            width,
            height,
            rgba,
        })
    }
}
