//! Effects on the finished pixels of an object, in the order of PowerPoint 16.0.20625: soft edge,
//! glow around the softened body, shadow of both, reflection of everything.
use super::shadow::{blur, sample, weights};
use super::{Rect, RenderError, Result, multiply};
use eoc_model::memory::{self, Category};
use eoc_model::{Glow, InnerShadow, Reflection};
use tiny_skia::{Pixmap, PremultipliedColorU8};

/// Lengths of one pixel of the canvas on the page, in EMU.
pub(super) type Steps = [f64; 2];

fn coverage(canvas: &Pixmap) -> Vec<f32> {
    let pixels = canvas.pixels().iter();
    pixels.map(|pixel| f32::from(pixel.alpha())).collect()
}

/// How much of each pixel the form of a body fills, whatever its transparency.
fn form(canvas: &Pixmap) -> Vec<f32> {
    let (width, height) = (canvas.width() as usize, canvas.height() as usize);
    let alpha = coverage(canvas);
    let near = |index: usize, reach: usize| {
        let (x, y) = (index % width, index / width);
        let rows = y.saturating_sub(reach)..(y + reach + 1).min(height);
        let columns = x.saturating_sub(reach)..(x + reach + 1).min(width);
        rows.flat_map(move |y| columns.clone().map(move |x| y * width + x))
    };
    let filled = |(index, &own): (usize, &f32)| {
        if own == 0. || own == 255. {
            own
        } else if near(index, 2).all(|at| alpha[at] > 0.) {
            255.
        } else {
            // A smooth edge is clear only in comparison with the body next to it.
            own * 255. / near(index, 1).map(|at| alpha[at]).fold(own, f32::max)
        }
    };
    alpha.iter().enumerate().map(filled).collect()
}

/// Four pictures of one number for each pixel are in use at most.
fn room(canvas: &Pixmap) -> Result<memory::Charge> {
    let count = u64::from(canvas.width()) * u64::from(canvas.height());
    Ok(memory::reserve(Category::Scratch, count * 16)?)
}

fn blurred(values: &[f32], canvas: &Pixmap, deviation_emu: f64, steps: Steps) -> Vec<f32> {
    let [across, down] = steps.map(|step| weights(deviation_emu / step));
    let turned = blur(values, canvas.width() as usize, &across);
    blur(&turned, canvas.height() as usize, &down)
}

/// Grows what is covered and fades its edge. Everything that the first blur reaches counts as full,
/// in steps of 8 bits.
fn spread(values: &[f32], canvas: &Pixmap, deviation_emu: f64, steps: Steps) -> Vec<f32> {
    let reached = blurred(values, canvas, deviation_emu, steps);
    let full: Vec<f32> = (reached.into_iter())
        .map(|value| if value >= 0.5 { 255. } else { 0. })
        .collect();
    blurred(&full, canvas, deviation_emu, steps)
}

fn scaled(pixel: PremultipliedColorU8, share: u8) -> PremultipliedColorU8 {
    let [r, g, b, a] = [pixel.red(), pixel.green(), pixel.blue(), pixel.alpha()]
        .map(|channel| multiply(channel, share));
    PremultipliedColorU8::from_rgba(r.min(a), g.min(a), b.min(a), a).unwrap_or(pixel)
}

/// Both colors over each other, the first on top.
fn over(top: PremultipliedColorU8, below: PremultipliedColorU8) -> PremultipliedColorU8 {
    let rest = scaled(below, 255 - top.alpha());
    let sum = |a: u8, b: u8| a.saturating_add(b);
    let a = sum(top.alpha(), rest.alpha());
    PremultipliedColorU8::from_rgba(
        sum(top.red(), rest.red()).min(a),
        sum(top.green(), rest.green()).min(a),
        sum(top.blue(), rest.blue()).min(a),
        a,
    )
    .unwrap_or(top)
}

fn tint([r, g, b, a]: [u8; 4], share: f32) -> PremultipliedColorU8 {
    let a = multiply(a, share.round().clamp(0., 255.) as u8);
    let [r, g, b] = [r, g, b].map(|channel| multiply(channel, a));
    PremultipliedColorU8::from_rgba(r, g, b, a).unwrap_or(PremultipliedColorU8::TRANSPARENT)
}

pub(super) fn soften(canvas: &mut Pixmap, radius_emu: u64, steps: Steps) -> Result<()> {
    let _room = room(canvas)?;
    let deviation = radius_emu as f64 / 3.;
    // What is not covered grows inwards. Beyond the canvas nothing is covered.
    let reached = blurred(&form(canvas), canvas, deviation, steps);
    let kept: Vec<f32> = (reached.into_iter())
        .map(|value| if value > 254.5 { 255. } else { 0. })
        .collect();
    let kept = blurred(&kept, canvas, deviation, steps);
    for (pixel, share) in canvas.pixels_mut().iter_mut().zip(kept) {
        *pixel = scaled(*pixel, share.round().clamp(0., 255.) as u8);
    }
    Ok(())
}

/// The canvas has room for the radius on every side.
pub(super) fn glow(canvas: &mut Pixmap, glow: Glow, steps: Steps) -> Result<()> {
    let _room = room(canvas)?;
    let light = spread(&form(canvas), canvas, glow.radius_emu as f64 / 6., steps);
    for (pixel, share) in canvas.pixels_mut().iter_mut().zip(light) {
        *pixel = over(*pixel, tint(glow.rgba, share));
    }
    Ok(())
}

/// Paints only the glow of `body` on an empty canvas.
pub(super) fn light(canvas: &mut Pixmap, body: &Pixmap, glow: Glow, steps: Steps) -> Result<()> {
    let _room = room(canvas)?;
    let light = spread(&form(body), body, glow.radius_emu as f64 / 6., steps);
    for (pixel, share) in canvas.pixels_mut().iter_mut().zip(light) {
        *pixel = tint(glow.rgba, share);
    }
    Ok(())
}

/// Shades a fill before its line and text are painted.
pub(super) fn shade(canvas: &mut Pixmap, shadow: InnerShadow, steps: Steps) -> Result<()> {
    let _room = room(canvas)?;
    let [dx, dy] = [0, 1].map(|axis| shadow.offset_emu[axis] as f64 / steps[axis]);
    let width = canvas.width() as usize;
    let body = coverage(canvas);
    let mut light: Vec<f32> = (0..body.len())
        .map(|index| {
            let (x, y) = ((index % width) as f64 + 0.5, (index / width) as f64 + 0.5);
            sample(canvas, x + dx, y + dy)
        })
        .collect();
    if shadow.blur_emu > 0 {
        light = blurred(&light, canvas, shadow.blur_emu as f64 / 3., steps);
    }
    for ((pixel, light), own) in canvas.pixels_mut().iter_mut().zip(light).zip(body) {
        let dark = scaled(tint(shadow.rgba, 255. - light), own as u8);
        *pixel = over(dark, *pixel);
    }
    Ok(())
}

/// Where the mirror picture of an object lies. All places are in EMU along the axes of the page,
/// counted from the origin of the object.
pub(super) struct Mirror {
    effect: Reflection,
    /// What one unit along each edge of the object is on the page.
    axes: [[f64; 2]; 2],
    bottom: f64,
    height: f64,
}

fn place(axes: [[f64; 2]; 2], [x, y]: [f64; 2]) -> [f64; 2] {
    [0, 1].map(|i| axes[0][i] * x + axes[1][i] * y)
}

impl Mirror {
    /// `frame` is the object without its line and effects. None when its axes span no page.
    pub fn new(effect: Reflection, frame: Rect, axes: [[f64; 2]; 2]) -> Option<Self> {
        let heights = frame.corners().map(|p| place(axes, [p.x, p.y])[1]);
        let top = heights.into_iter().fold(f64::MAX, f64::min);
        let bottom = heights.into_iter().fold(f64::MIN, f64::max);
        let area = axes[0][0] * axes[1][1] - axes[0][1] * axes[1][0];
        (bottom > top && area.is_finite() && area.abs() > 1e-9).then_some(Self {
            effect,
            axes,
            bottom,
            height: bottom - top,
        })
    }

    fn back(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        let [[a, b], [c, d]] = self.axes;
        let area = a * d - b * c;
        [(d * x - c * y) / area, (a * y - b * x) / area]
    }

    fn mirrored(&self, [x, y]: [f64; 2]) -> [f64; 2] {
        [x, 2. * self.bottom + self.effect.distance_emu as f64 - y]
    }

    /// The part of the object's space that the picture of `painted` reaches.
    pub fn reach(&self, painted: Rect) -> Rect {
        let blur = self.effect.blur_emu as f64;
        let points = painted
            .corners()
            .map(|p| self.mirrored(place(self.axes, [p.x, p.y])));
        let edge = |axis: usize, start: f64, pick: fn(f64, f64) -> f64| {
            points.iter().map(|p| p[axis]).fold(start, pick)
        };
        let start = self.bottom + self.effect.distance_emu as f64;
        let (left, right) = (edge(0, f64::MAX, f64::min), edge(0, f64::MIN, f64::max));
        let top = edge(1, f64::MAX, f64::min).max(start);
        let bottom = edge(1, f64::MIN, f64::max)
            .min(start + self.height)
            .max(top);
        let corners = [
            [left - blur, top - blur],
            [right + blur, top - blur],
            [right + blur, bottom + blur],
            [left - blur, bottom + blur],
        ]
        .map(|at| self.back(at));
        let side = |axis: usize, start: f64, pick: fn(f64, f64) -> f64| {
            corners.iter().map(|p| p[axis]).fold(start, pick)
        };
        Rect {
            left: side(0, f64::MAX, f64::min),
            top: side(1, f64::MAX, f64::min),
            right: side(0, f64::MIN, f64::max),
            bottom: side(1, f64::MIN, f64::max),
        }
    }

    fn strength(&self, height: f64) -> f64 {
        let part = (height - self.bottom - self.effect.distance_emu as f64) / self.height;
        if !(0. ..=1.).contains(&part) {
            return 0.;
        }
        let share = |n: u32| f64::from(n) / 100_000.;
        let [start, end] = self.effect.places.map(share);
        let [first, last] = self.effect.strengths.map(share);
        let along = ((part - start) / (end - start).max(1e-9)).clamp(0., 1.);
        first + (last - first) * along
    }

    /// Paints the mirror picture of `whole` and what lies under it below the canvas.
    pub fn paint(
        &self,
        canvas: &mut Pixmap,
        whole: &Pixmap,
        area: Rect,
        steps: Steps,
        under: impl Fn([f64; 2]) -> PremultipliedColorU8,
    ) -> Result<()> {
        let count = u64::from(canvas.width()) * u64::from(canvas.height());
        let _room = memory::reserve(Category::Scratch, count * 32)?;
        let width = canvas.width() as usize;
        let sx = (area.right - area.left) / f64::from(canvas.width());
        let sy = (area.bottom - area.top) / f64::from(canvas.height());
        let mut colors = vec![[0f32; 4]; count as usize];
        for (index, color) in colors.iter_mut().enumerate() {
            let local = [
                area.left + ((index % width) as f64 + 0.5) * sx,
                area.top + ((index / width) as f64 + 0.5) * sy,
            ];
            let page = place(self.axes, local);
            let strength = self.strength(page[1]) as f32;
            if strength <= 0. {
                continue;
            }
            let from = self.back(self.mirrored(page));
            let at = [(from[0] - area.left) / sx, (from[1] - area.top) / sy];
            let below = under(from);
            let rest = 1. - sample_channel(whole, at, |p| p.alpha()) / 255.;
            for (value, pick) in color.iter_mut().zip(CHANNELS) {
                *value =
                    (sample_channel(whole, at, pick) + f32::from(pick(below)) * rest) * strength;
            }
        }
        let mut channels = [0, 1, 2, 3].map(|channel| {
            let values = colors.iter().map(|color| color[channel]);
            values.collect::<Vec<f32>>()
        });
        drop(colors);
        if self.effect.blur_emu > 0 {
            let deviation = self.effect.blur_emu as f64 / 3.;
            for channel in &mut channels {
                *channel = blurred(channel, canvas, deviation, steps);
            }
        }
        let [r, g, b, a] = channels;
        for (index, pixel) in canvas.pixels_mut().iter_mut().enumerate() {
            let value = |channel: &[f32]| channel[index].round().clamp(0., 255.) as u8;
            let alpha = value(&a);
            let light = PremultipliedColorU8::from_rgba(
                value(&r).min(alpha),
                value(&g).min(alpha),
                value(&b).min(alpha),
                alpha,
            );
            *pixel = over(*pixel, light.ok_or(RenderError::InvalidGeometry)?);
        }
        Ok(())
    }
}

const CHANNELS: [fn(PremultipliedColorU8) -> u8; 4] =
    [|p| p.red(), |p| p.green(), |p| p.blue(), |p| p.alpha()];

/// One channel between the pixels.
fn sample_channel(
    canvas: &Pixmap,
    [x, y]: [f64; 2],
    pick: impl Fn(PremultipliedColorU8) -> u8,
) -> f32 {
    let (x, y) = (x - 0.5, y - 0.5);
    let (left, top) = (x.floor(), y.floor());
    let (right, low) = (x - left, y - top);
    let at = |x: f64, y: f64| {
        let inside = x >= 0. && y >= 0. && x < canvas.width().into() && y < canvas.height().into();
        let pixel = inside.then(|| canvas.pixel(x as u32, y as u32)).flatten();
        pixel.map_or(0., |pixel| f64::from(pick(pixel)))
    };
    let upper = at(left, top) * (1. - right) + at(left + 1., top) * right;
    let lower = at(left, top + 1.) * (1. - right) + at(left + 1., top + 1.) * right;
    (upper * (1. - low) + lower * low) as f32
}

/// Lays `top` over the canvas of the same size.
pub(super) fn lay(canvas: &mut Pixmap, top: &Pixmap) {
    for (below, top) in canvas.pixels_mut().iter_mut().zip(top.pixels()) {
        *below = over(*top, *below);
    }
}
