use std::collections::BTreeMap;

use eoc_model::{
    Document, Drawing, DrawingStyle, EMU_PER_LOGICAL_PX as PX, Fill, Model, Object, ObjectId,
    Picture, Shape, Stroke,
};
use eoc_render::{
    DevicePoint, DeviceRect, DisplayList, Draw, GlyphCanvas, ImagePage, Rect, Rotation, Viewport,
    nearest, simd::Kernels,
};
use eoc_text::Fonts;

use super::look::{Body, Look, Pair, TURN, angle, tint};
use super::outline::lerp;
use super::text::Run;
use super::{Error, Ink, MAX_BYTES, Morph, Part, Result};
use crate::preview::{self, Layer};
use crate::timeline::Part as Target;
use crate::transition::{blend, over};

type Pixel = [u8; 4];

const BLACK: Pixel = [0, 0, 0, 255];

pub(super) struct Painter<'a> {
    morph: &'a Morph,
    fonts: &'a mut Fonts,
    viewport: Viewport,
    images: &'a BTreeMap<ObjectId, ImagePage>,
    cancelled: &'a mut dyn FnMut() -> bool,
}

/// Premultiplied pixels stretched over one box.
struct Texture {
    width: u32,
    height: u32,
    pixels: Vec<Pixel>,
}

impl From<&ImagePage> for Texture {
    fn from(image: &ImagePage) -> Self {
        let mut pixels = image.rgba.as_chunks::<4>().0.to_vec();
        Kernels::active().premultiply(pixels.as_flattened_mut());
        Self {
            width: image.width,
            height: image.height,
            pixels,
        }
    }
}

fn blank(width: u32, height: u32) -> Result<Vec<Pixel>> {
    let count = (width as usize)
        .checked_mul(height as usize)
        .filter(|&n| n <= MAX_BYTES / 4)
        .ok_or(Error::Limit)?;
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(count).map_err(|_| Error::Limit)?;
    pixels.resize(count, [0; 4]);
    Ok(pixels)
}

fn dim(pixel: Pixel, opacity: f64) -> Pixel {
    pixel.map(|v| (f64::from(v) * opacity).round() as u8)
}

fn mix(from: &[Pixel], to: &[Pixel], t: f64) -> impl Iterator<Item = Pixel> {
    const UNIT: u64 = 1 << 32;
    let at = (t * UNIT as f64).round() as u64;
    from.iter()
        .zip(to)
        .map(move |(&a, &b)| blend(a, b, at, UNIT))
}

/// Builds one drawing of the given unrotated box. The stroke factor applies the box's own scale.
pub(super) fn drawing(
    look: &Look,
    [left, top]: [f64; 2],
    size: [f64; 2],
    factor: f64,
) -> Option<Drawn> {
    let [width, height] = size.map(|v| v.abs().round());
    if width < 1. || height < 1. {
        return None;
    }
    let area = [width, height];
    let mut style = DrawingStyle {
        fill: Some(look.fill.clone()),
        stroke: look.stroke.map(|s| Stroke {
            width_emu: ((s.width_emu as f64 * factor).round() as u64).max(1),
            ..s
        }),
        clip: look.clip.as_ref().map(|c| c.vector(area)),
        ..DrawingStyle::default()
    };
    if let Some(Fill::Radial {
        center, radius_emu, ..
    }) = &mut style.fill
    {
        for i in 0..2 {
            center[i] = (center[i] as f64 * area[i] / look.content[i]).round() as i64;
        }
        *radius_emu = ((*radius_emu as f64 * factor).round() as u64).max(1);
    }
    let shape = match &look.body {
        Body::Ellipse => Shape::Ellipse,
        Body::Path(outline) => Shape::Path(outline.vector(area)),
        Body::Picture(picture) => Shape::Picture(Picture {
            alt_text: String::new(),
            ..picture.clone()
        }),
        _ => Shape::Rectangle,
    };
    Some((
        Drawing {
            left_emu: left.round() as i64,
            top_emu: top.round() as i64,
            width_emu: width as u64,
            height_emu: height as u64,
            shape,
        },
        style,
    ))
}

pub(super) type Drawn = (Drawing, DrawingStyle);

pub(super) fn connector(look: &Look, points: &[[f64; 2]; 2]) -> Drawn {
    let stroke = look.stroke.unwrap_or(Stroke {
        width_emu: PX as u64,
        rgba: BLACK,
    });
    let margin = stroke.width_emu as f64 / 2.;
    let edge = |i: usize| {
        let low = (points[0][i].min(points[1][i]) - margin).floor();
        let high = (points[0][i].max(points[1][i]) + margin).ceil();
        (low, (high - low).max(1.))
    };
    let [(left, width), (top, height)] = [edge(0), edge(1)];
    let local = points.map(|[x, y]| [(x - left).round() as i64, (y - top).round() as i64]);
    let path = eoc_model::VectorPath {
        segments: vec![
            eoc_model::Segment::Move(local[0]),
            eoc_model::Segment::Line(local[1]),
        ],
        even_odd: false,
    };
    (
        Drawing {
            left_emu: left as i64,
            top_emu: top as i64,
            width_emu: width as u64,
            height_emu: height as u64,
            shape: Shape::Path(path),
        },
        DrawingStyle {
            fill: Some(Fill::Solid([0; 4])),
            stroke: Some(stroke),
            ..DrawingStyle::default()
        },
    )
}

/// A run with its place in the unscaled box, its relative size, its angle and its colour.
pub(super) type Glyphs<'r> = (&'r Run, [f64; 2], f64, f64, [u8; 3]);

pub(super) struct Texts<'r> {
    pub moved: Vec<Glyphs<'r>>,
    /// The leaving and the entering text, which cross-fade below the moved one.
    pub fading: [Vec<Glyphs<'r>>; 2],
}

pub(super) fn texts<'r>(pair: &'r Pair, look: &Look, t: f64) -> Texts<'r> {
    let (from, to) = (&pair.from.text.runs, &pair.to.text.runs);
    let between = |a: &Run, b: &Run| -> ([f64; 2], f64, f64) {
        (
            std::array::from_fn(|i| lerp(a.at[i], b.at[i], t)),
            lerp(a.size(), b.size(), t),
            angle(a.angle, b.angle, t),
        )
    };
    let plan = &pair.text;
    let moved = plan.moved.iter().map(|&(a, b)| {
        let (a, b) = (&from[a], &to[b]);
        let (at, extent, turn) = between(a, b);
        (a, at, extent / a.size(), turn, tint(a.rgb, b.rgb, t))
    });
    let fading = [0, 1].map(|side| {
        let own = [from, to][side];
        let single = [&plan.leaving, &plan.entering][side];
        // Fading text keeps its place relative to its own box.
        let content = [&pair.from, &pair.to][side].content;
        let shift: [f64; 2] = std::array::from_fn(|i| look.content[i] / content[i]);
        let reshaped = plan.reshaped.iter().map(|&(a, b)| {
            let (at, extent, turn) = between(&from[a], &to[b]);
            let run = [&from[a], &to[b]][side];
            (run, at, extent / run.size(), turn, run.rgb)
        });
        let single = single.iter().map(|&i| {
            let run = &own[i];
            let at = [run.at[0] * shift[0], run.at[1] * shift[1]];
            (run, at, 1., run.angle, run.rgb)
        });
        reshaped.chain(single).collect()
    });
    Texts {
        moved: moved.collect(),
        fading,
    }
}

impl<'a> Painter<'a> {
    pub(super) fn new(
        morph: &'a Morph,
        fonts: &'a mut Fonts,
        viewport: Viewport,
        images: &'a BTreeMap<ObjectId, ImagePage>,
        cancelled: &'a mut dyn FnMut() -> bool,
    ) -> Self {
        Self {
            morph,
            fonts,
            viewport,
            images,
            cancelled,
        }
    }

    pub(super) fn blank(&self) -> Result<Vec<Pixel>> {
        blank(self.viewport.width(), self.viewport.height())
    }

    fn check(&mut self) -> Result<()> {
        if (self.cancelled)() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Paints one drawing with the document renderer onto a buffer of the viewport's size.
    fn draw(&mut self, item: Drawn, viewport: Viewport, out: &mut [Pixel]) -> Result<()> {
        self.check()?;
        let mut model = Model::default();
        model.begin_slide()?;
        let id = model.insert(Object::Drawing(item.0))?;
        model.set_drawing_style(id, item.1)?;
        let snapshot = Document::new(model)?.snapshot()?;
        let list = DisplayList::with_fonts(
            &snapshot,
            0,
            self.morph.layout,
            viewport,
            &[Draw::Drawing {
                id,
                angle: 0,
                rgba: BLACK,
            }],
            self.fonts,
        )?;
        let Some(area) = list.commands()[0].device_bounds(viewport) else {
            return Ok(());
        };
        let tile = list.paint(area, MAX_BYTES)?;
        let width = area.width as usize;
        let kernels = Kernels::active();
        for (row, source) in tile.pixels().chunks(width * 4).enumerate() {
            let start = (area.y as usize + row) * viewport.width() as usize + area.x as usize;
            kernels.blend(out[start..start + width].as_flattened_mut(), source);
        }
        Ok(())
    }

    fn pixels(&self, look: &Look) -> Result<[u32; 2]> {
        Ok(self.viewport.texels(look.size.map(f64::abs))?)
    }

    fn stretch(&mut self, look: &Look, texture: &Texture, out: &mut [Pixel]) -> Result<()> {
        let [width, height] = look.size.map(f64::abs);
        if width < 1. || height < 1. || look.opacity <= 0. {
            return Ok(());
        }
        let [cx, cy] = look.center;
        let degrees = look.angle.round().rem_euclid(TURN) as i32;
        let turn = Rotation::new(degrees);
        let corners = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)]
            .map(|(x, y)| turn.apply(cx + x * width / 2., cy + y * height / 2., cx, cy));
        let bound = |get: fn(&(f64, f64)) -> f64| {
            corners
                .iter()
                .map(get)
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), v| {
                    (low.min(v), high.max(v))
                })
        };
        let ((left, right), (top, bottom)) = (bound(|p| p.0), bound(|p| p.1));
        let rect = Rect {
            left,
            top,
            right,
            bottom,
        };
        rect.validate()?;
        let Some(area) = self.viewport.device_bounds(rect) else {
            return Ok(());
        };
        let back = Rotation::new(-degrees);
        let DeviceRect { x, y, .. } = area;
        for row in y..y + area.height {
            if row.is_multiple_of(64) {
                self.check()?;
            }
            for column in x..x + area.width {
                let point = self.viewport.unproject(DevicePoint {
                    x: f64::from(column) + 0.5,
                    y: f64::from(row) + 0.5,
                })?;
                let (px, py) = back.apply(point.x, point.y, cx, cy);
                let u = (px - cx) / width + 0.5;
                let v = (py - cy) / height + 0.5;
                // The edge follows the same rule for ties as the samples inside.
                let index = |at: f64, count: u32, mirrored: bool| {
                    let i = nearest(at * f64::from(count));
                    let inside = (0.0..f64::from(count)).contains(&i);
                    let i = i as u32;
                    inside.then(|| (if mirrored { count - 1 - i } else { i }) as usize)
                };
                let (Some(i), Some(j)) = (
                    index(u, texture.width, look.size[0] < 0.),
                    index(v, texture.height, look.size[1] < 0.),
                ) else {
                    continue;
                };
                let front = texture.pixels[j * texture.width as usize + i];
                let at = row as usize * self.viewport.width() as usize + column as usize;
                out[at] = over(dim(front, look.opacity), out[at]);
            }
        }
        Ok(())
    }

    fn glyphs<'r>(
        &mut self,
        look: &Look,
        [width, height]: [u32; 2],
        runs: impl Iterator<Item = Glyphs<'r>>,
    ) -> Result<GlyphCanvas> {
        let mut canvas = GlyphCanvas::new(width, height, MAX_BYTES)?;
        let sx = f64::from(width) / look.content[0];
        let sy = f64::from(height) / look.content[1];
        for (run, [x, y], ratio, angle, [r, g, b]) in runs {
            canvas.stretched_line(
                self.fonts,
                &run.line,
                DevicePoint {
                    x: x * sx,
                    y: y * sy,
                },
                [sx * ratio, sy * ratio],
                angle.round().rem_euclid(TURN) as i32,
                [r, g, b, 255],
            )?;
        }
        Ok(canvas)
    }

    /// Fill, text and outline in the order used for a finished box.
    fn boxed(
        &mut self,
        look: &Look,
        size: [u32; 2],
        text: &[Vec<Pixel>],
        out: &mut [Pixel],
    ) -> Result<()> {
        if look.shadow.is_some() {
            self.solid(look, out)?;
        }
        let [width, height] = size;
        let mut pixels = blank(width, height)?;
        let local = Viewport::new(width, height, 1., 1.)?;
        let area = size.map(|v| f64::from(v) * PX as f64);
        let factor = (area[0] / look.content[0]).min(area[1] / look.content[1]);
        let mut body = look.clone();
        body.stroke = None;
        if look.fill != Fill::Solid([0; 4])
            && let Some(item) = drawing(&body, [0.; 2], area, factor)
        {
            self.draw(item, local, &mut pixels)?;
        }
        for layer in text {
            Kernels::active().blend(pixels.as_flattened_mut(), layer.as_flattened());
        }
        if look.stroke.is_some_and(|s| s.rgba[3] > 0) {
            body.stroke = look.stroke;
            body.fill = Fill::Solid([0; 4]);
            if let Some(item) = drawing(&body, [0.; 2], area, factor) {
                self.draw(item, local, &mut pixels)?;
            }
        }
        let texture = Texture {
            width,
            height,
            pixels,
        };
        self.stretch(look, &texture, out)
    }

    fn solid(&mut self, look: &Look, out: &mut [Pixel]) -> Result<()> {
        let item = if let Body::Line(points) = &look.body {
            Some(connector(look, points))
        } else {
            let corner = std::array::from_fn(|i| look.center[i] - look.size[i].abs() / 2.);
            drawing(look, corner, look.size, 1.)
        };
        let Some((drawing, mut style)) = item else {
            return Ok(());
        };
        style.shadow = look.shadow;
        style.opacity = (look.opacity * 255.).round() as u8;
        style.angle = look.angle.round().rem_euclid(TURN) as i32;
        style.flip_x = look.size[0] < 0.;
        style.flip_y = look.size[1] < 0.;
        if style.opacity == 0 {
            return Ok(());
        }
        self.draw((drawing, style), self.viewport, out)
    }

    fn look(&mut self, look: &Look, out: &mut [Pixel]) -> Result<()> {
        let texture = match &look.body {
            Body::Chart(id) => {
                let [width, height] = self.pixels(look)?;
                let layout = self
                    .morph
                    .charts
                    .get(id)
                    .ok_or(Error::UnsupportedObject(*id))?;
                let cancelled = &mut *self.cancelled;
                let image = layout.paint_until(width, height, || {
                    if cancelled() {
                        Err(Error::Cancelled)
                    } else {
                        Ok(())
                    }
                })?;
                Some(Texture::from(&image))
            }
            Body::Table(id) => Some(Texture::from(
                self.images.get(id).ok_or(Error::MissingImage(*id))?,
            )),
            _ => None,
        };
        if let Some(texture) = texture {
            return self.stretch(look, &texture, out);
        }
        if look.text.runs.is_empty() {
            return self.solid(look, out);
        }
        let size = self.pixels(look)?;
        let source = std::sync::Arc::clone(&look.text);
        let runs = source.runs.iter().map(|r| (r, r.at, 1., r.angle, r.rgb));
        let canvas = self.glyphs(look, size, runs)?;
        let text = canvas.premultiplied_rgba().as_chunks::<4>().0.to_vec();
        self.boxed(look, size, &[text], out)
    }

    fn morph(&mut self, pair: &Pair, t: f64, out: &mut [Pixel]) -> Result<()> {
        let look = pair.mix(t);
        let (from, to) = (&pair.from.text.runs, &pair.to.text.runs);
        if from.is_empty() && to.is_empty() {
            return self.solid(&look, out);
        }
        let size = self.pixels(&look)?;
        let texts = texts(pair, &look, t);
        let moved = self.glyphs(&look, size, texts.moved.into_iter())?;
        let mut fading = Vec::new();
        for runs in texts.fading {
            fading.push(self.glyphs(&look, size, runs.into_iter())?);
        }
        let pixels = |canvas: &GlyphCanvas| canvas.premultiplied_rgba().as_chunks::<4>().0.to_vec();
        let faded = mix(&pixels(&fading[0]), &pixels(&fading[1]), t).collect();
        self.boxed(&look, size, &[faded, pixels(&moved)], out)
    }

    pub(super) fn original(&mut self, id: ObjectId, side: usize, out: &mut [Pixel]) -> Result<()> {
        self.check()?;
        let morph = self.morph;
        let frame = &morph.frames[side];
        let viewport = self.viewport;
        let geometry = morph.snapshot.model().slide_geometry(id)?;
        let bounds = geometry.visible_bounds.unwrap_or(geometry.bounds);
        let mut parts = frame.steps.parts(id).collect::<Vec<_>>();
        let animated = !parts.is_empty();
        if !animated {
            parts.push(Target::Object);
        }
        let mut tiles = Vec::with_capacity(parts.len());
        for part in parts {
            self.check()?;
            let draw = Draw::Part {
                id,
                part,
                angle: 0,
                rgba: BLACK,
            };
            let list = DisplayList::with_fonts(
                &morph.snapshot,
                0,
                morph.layout,
                viewport,
                &[draw],
                self.fonts,
            )?;
            if let Some(area) = list.commands()[0].device_bounds(viewport) {
                tiles.push((part, list.paint(area, MAX_BYTES)?));
            }
        }
        if tiles.is_empty() {
            return Ok(());
        }
        let layers = tiles
            .iter()
            .map(|(part, tile)| {
                if animated {
                    Layer::Animated {
                        tile,
                        target: (id, *part),
                        bounds,
                    }
                } else {
                    Layer::Static(tile)
                }
            })
            .collect::<Vec<_>>();
        let painted = preview::compose_until(frame, &layers, &mut *self.cancelled)?;
        Kernels::active().blend(out.as_flattened_mut(), &painted);
        Ok(())
    }

    fn ink(&mut self, ink: &Ink, out: &mut [Pixel]) -> Result<()> {
        match ink {
            Ink::Look(look) => self.look(look, out),
            Ink::Original(id, side) => self.original(*id, *side, out),
        }
    }

    fn part(&mut self, part: &Part, t: f64, out: &mut [Pixel]) -> Result<()> {
        let (width, height) = (self.viewport.width(), self.viewport.height());
        match part {
            Part::Still(ink) => self.ink(ink, out),
            Part::Morph(pair) => self.morph(pair, t, out),
            Part::Fade { ink, enter } => {
                let weight = if *enter { t } else { 1. - t };
                if weight == 0. {
                    return Ok(());
                }
                let mut layer = blank(width, height)?;
                self.ink(ink, &mut layer)?;
                for (pixel, front) in out.iter_mut().zip(layer) {
                    *pixel = over(dim(front, weight), *pixel);
                }
                Ok(())
            }
            Part::Blend { from, to } => {
                let mut layers = [blank(width, height)?, blank(width, height)?];
                for (side, ink) in [from, to].into_iter().enumerate() {
                    match ink.between(from, to, t) {
                        Some(look) => self.look(&look, &mut layers[side])?,
                        None => self.ink(ink, &mut layers[side])?,
                    }
                }
                for (pixel, front) in out.iter_mut().zip(mix(&layers[0], &layers[1], t)) {
                    *pixel = over(front, *pixel);
                }
                Ok(())
            }
        }
    }
}

pub(super) fn frame<'a>(
    morph: &Morph,
    fonts: &mut Fonts,
    viewport: Viewport,
    progress: f64,
    images: &BTreeMap<ObjectId, ImagePage>,
    parts: impl Iterator<Item = &'a Part>,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    let mut painter = Painter::new(morph, fonts, viewport, images, cancelled);
    let mut output = painter.blank()?;
    painter.check()?;
    for part in parts {
        painter.part(part, progress, &mut output)?;
    }
    painter.check()?;
    Ok(output.into_flattened())
}

impl Ink {
    /// The look between both ends of a cross-fade. Charts and finished objects keep their place.
    pub(super) fn between(&self, from: &Self, to: &Self, t: f64) -> Option<Look> {
        let (Self::Look(own), Self::Look(a), Self::Look(b)) = (self, from, to) else {
            return None;
        };
        if matches!(own.body, Body::Chart(_)) {
            return None;
        }
        let mut look = Look::clone(own);
        look.place(a, b, t);
        Some(look)
    }
}
