use super::{Point, Rect, RenderError, Result, mirror_rect, multiply, pixel};
use eoc_model::Shadow;
use eoc_model::memory::{self, Category};
use sha2::{Digest, Sha256};
use tiny_skia::{Pixmap, PremultipliedColorU8};

/// The shadow of an object as a picture, for outputs that keep its shape as paths.
pub struct CastShadow {
    /// The first corner, the end of the first row and the start of the last row on the slide, in EMU.
    pub corners: [Point; 3],
    pub size: [u32; 2],
    /// Row by row, one byte for each pixel.
    pub coverage: Vec<u8>,
    pub rgba: [u8; 4],
}

#[derive(Debug)]
pub(super) struct Mask {
    pub(super) bounds: Rect,
    width: u32,
    height: u32,
    opacity: Vec<u8>,
    color: [u8; 4],
}

/// Half of a Gaussian from its middle outwards, up to three deviations.
pub(super) fn weights(deviation: f64) -> Vec<f32> {
    let reach = (deviation * 3.).ceil() as u32;
    let curve = |step: u32| (-0.5 * (f64::from(step) / deviation).powi(2)).exp();
    let whole = 1. + 2. * (1..=reach).map(curve).sum::<f64>();
    (0..=reach)
        .map(|step| (curve(step) / whole) as f32)
        .collect()
}

/// Blurs along the rows and turns the picture over, so that the second call blurs the columns.
pub(super) fn blur(values: &[f32], width: usize, weights: &[f32]) -> Vec<f32> {
    let height = values.len() / width;
    let reach = weights.len() - 1;
    let mut turned = vec![0.; values.len()];
    let mut padded = vec![0.; width + 2 * reach];
    let mut sums = vec![0.; width];
    for (y, row) in values.chunks_exact(width).enumerate() {
        padded[reach..reach + width].copy_from_slice(row);
        for (sum, value) in sums.iter_mut().zip(row) {
            *sum = value * weights[0];
        }
        for (step, weight) in weights.iter().enumerate().skip(1) {
            let sides = padded[reach - step..].iter().zip(&padded[reach + step..]);
            for (sum, (left, right)) in sums.iter_mut().zip(sides) {
                *sum += weight * (left + right);
            }
        }
        for (x, sum) in sums.iter().enumerate() {
            turned[x * height + y] = *sum;
        }
    }
    turned
}

/// Points around everything that is painted, from the ends of each row of pixels.
fn outline(canvas: &Pixmap, at: impl Fn(usize, usize) -> [f64; 2]) -> Vec<[f64; 2]> {
    let mut points = Vec::new();
    let rows = canvas.pixels().chunks_exact(canvas.width() as usize);
    for (y, row) in rows.enumerate() {
        let painted = |pixel: &tiny_skia::PremultipliedColorU8| pixel.alpha() > 127;
        let (first, last) = (row.iter().position(painted), row.iter().rposition(painted));
        if let (Some(first), Some(last)) = (first, last) {
            for y in [y, y + 1] {
                points.extend([at(first, y), at(last + 1, y)]);
            }
        }
    }
    points
}

/// The coverage at a place between the pixels.
pub(super) fn sample(canvas: &Pixmap, x: f64, y: f64) -> f32 {
    let (x, y) = (x - 0.5, y - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let (right, low) = (x - left, y - top);
    let at = |x: f64, y: f64| {
        let inside = x >= 0. && y >= 0. && x < canvas.width().into() && y < canvas.height().into();
        let pixel = inside.then(|| canvas.pixel(x as u32, y as u32)).flatten();
        pixel.map_or(0., |pixel| f64::from(pixel.alpha()))
    };
    let upper = at(left, top) * (1. - right) + at(left + 1., top) * right;
    let lower = at(left, top + 1.) * (1. - right) + at(left + 1., top + 1.) * right;
    (upper * (1. - low) + lower * low) as f32
}

/// The room that a shadow takes, before its blur is cut into pixels.
pub(super) fn reach(rect: Rect, effect: Shadow, axes: [[f64; 2]; 2]) -> Result<Rect> {
    let corners = rect.corners().map(|p| [p.x, p.y]);
    let map = effect.place(&corners, axes);
    let [xx, xy, yx, yy, dx, dy] = map.ok_or(RenderError::InvalidGeometry)?;
    let cast = corners.map(|[x, y]| [xx * x + xy * y + dx, yx * x + yy * y + dy]);
    let blur = effect.blur_emu as f64;
    let side = |axis: usize, start: f64, pick: fn(f64, f64) -> f64| {
        cast.iter().map(|at| at[axis]).fold(start, pick)
    };
    Ok(Rect {
        left: side(0, f64::MAX, f64::min) - blur,
        top: side(1, f64::MAX, f64::min) - blur,
        right: side(0, f64::MIN, f64::max) + blur,
        bottom: side(1, f64::MIN, f64::max) + blur,
    })
}

impl Mask {
    /// `rect` is the place of the canvas and `axes` what one unit along its edges is on the page.
    pub(super) fn new(
        canvas: &Pixmap,
        rect: Rect,
        effect: Shadow,
        axes: [[f64; 2]; 2],
        remaining: &mut usize,
    ) -> Result<Self> {
        let sx = (rect.right - rect.left) / f64::from(canvas.width());
        let sy = (rect.bottom - rect.top) / f64::from(canvas.height());
        let corners = [
            [rect.left, rect.top],
            [rect.right, rect.top],
            [rect.right, rect.bottom],
            [rect.left, rect.bottom],
        ];
        let painted = if effect.is_plain() {
            Vec::new()
        } else {
            outline(canvas, |x, y| {
                [rect.left + x as f64 * sx, rect.top + y as f64 * sy]
            })
        };
        let points = if painted.is_empty() {
            &corners[..]
        } else {
            &painted
        };
        let map = effect
            .place(points, axes)
            .ok_or(RenderError::InvalidGeometry)?;
        let [xx, xy, yx, yy, dx, dy] = map;
        let cast = corners.map(|[x, y]| [xx * x + xy * y + dx, yx * x + yy * y + dy]);
        let ends = |axis: usize| {
            let values = cast.iter().map(|at| at[axis]);
            values.fold((f64::MAX, f64::MIN), |(low, high), v| {
                (low.min(v), high.max(v))
            })
        };
        let (mut body, [mut wide, mut high]) = (rect, [canvas.width(), canvas.height()]);
        if effect.is_plain() {
            body.left += dx;
            body.right += dx;
            body.top += dy;
            body.bottom += dy;
        } else {
            let ((left, right), (top, bottom)) = (ends(0), ends(1));
            let count = |length: f64, step: f64| (length / step).ceil().max(1.);
            let size = [count(right - left, sx), count(bottom - top, sy)];
            if !size.iter().all(|n| *n <= f64::from(u16::MAX)) {
                return Err(RenderError::ResourceLimit);
            }
            [wide, high] = size.map(|n| n as u32);
            body = Rect {
                left,
                top,
                right: left + f64::from(wide) * sx,
                bottom: top + f64::from(high) * sy,
            };
        }
        let kernels = if effect.blur_emu == 0 {
            [vec![1.], vec![1.]]
        } else {
            let [across, down] = axes.map(|[x, y]| x.hypot(y));
            [sx * across, sy * down].map(|step| weights(effect.deviation_emu() / step))
        };
        let pads = [0, 1].map(|axis| kernels[axis].len() as u32 - 1);
        let pad = |size: u32, r: u32| {
            r.checked_mul(2)
                .and_then(|delta| size.checked_add(delta))
                .ok_or(RenderError::ResourceLimit)
        };
        let (width, height) = (pad(wide, pads[0])?, pad(high, pads[1])?);
        let count =
            crate::image::pixel_bytes(width, height).map_err(|_| RenderError::ResourceLimit)? / 4;
        *remaining = remaining
            .checked_sub(count)
            .ok_or(RenderError::ResourceLimit)?;
        memory::claim(Category::Tiles, count as u64)?;
        let bounds = Rect {
            left: body.left - f64::from(pads[0]) * sx,
            top: body.top - f64::from(pads[1]) * sy,
            right: body.right + f64::from(pads[0]) * sx,
            bottom: body.bottom + f64::from(pads[1]) * sy,
        };
        bounds.validate()?;
        // Two pictures of four bytes for each pixel while the edge is blurred.
        let _room = memory::reserve(Category::Scratch, count as u64 * 8)?;
        let mut values = vec![0f32; count];
        let area = xx * yy - xy * yx;
        for y in 0..high as usize {
            let start = (y + pads[1] as usize) * width as usize + pads[0] as usize;
            for (x, out) in values[start..start + wide as usize].iter_mut().enumerate() {
                if effect.is_plain() {
                    let pixel = canvas.pixel(x as u32, y as u32);
                    *out = pixel.map_or(0., |pixel| f32::from(pixel.alpha()));
                } else if area != 0. {
                    let u = body.left + (x as f64 + 0.5) * sx - dx;
                    let v = body.top + (y as f64 + 0.5) * sy - dy;
                    let (a, b) = ((yy * u - xy * v) / area, (xx * v - yx * u) / area);
                    *out = sample(canvas, (a - rect.left) / sx, (b - rect.top) / sy);
                }
            }
        }
        if effect.blur_emu > 0 {
            values = blur(&values, width as usize, &kernels[0]);
            values = blur(&values, height as usize, &kernels[1]);
        }
        Ok(Self {
            bounds,
            width,
            height,
            opacity: values.iter().map(|v| v.round().min(255.) as u8).collect(),
            color: effect.rgba,
        })
    }

    pub(super) fn hash(&self, hash: &mut Sha256) {
        hash.update(self.width.to_le_bytes());
        hash.update(self.height.to_le_bytes());
        hash.update(self.color);
        hash.update(&self.opacity);
    }

    pub(super) fn raster(&self) -> (Rect, super::Raster<'_>, [u8; 4]) {
        let raster = super::Raster {
            bytes: &self.opacity,
            width: self.width,
            height: self.height,
        };
        (self.bounds, raster, self.color)
    }

    /// The color at a place of the object before the mask is mirrored.
    pub(super) fn under(&self, [x, y]: [f64; 2]) -> PremultipliedColorU8 {
        let at = Point { x, y };
        let [r, g, b, a] = self.at(at, [false; 2], u8::MAX);
        let [r, g, b] = [r, g, b].map(|channel| multiply(channel, a));
        PremultipliedColorU8::from_rgba(r, g, b, a).unwrap_or(PremultipliedColorU8::TRANSPARENT)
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
        self.bounds = mirror_rect(self.bounds, center, flips);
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
