//! Off-screen pictures made of outlines, images and other plates, which either painter can draw.
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use eoc_model::memory::{Category, Charge, reserve};
use eoc_model::{ColorStop, Fill};
use sha2::{Digest as _, Sha256};
use tiny_skia::{FillRule, Mask, Transform};

use crate::graphic::multiply;
use crate::scene::{Alpha, Image, ImageFrame, PixelFormat, Placement};
use crate::simd::Kernels;
use crate::{MAX_PIXEL_BYTES, RenderError, Rotation, gradient_color};

mod contour;
pub use contour::Contour;

const MAX_DEPTH: u32 = 8;

type Result<T> = std::result::Result<T, RenderError>;

/// Two rows of `a * x + b * y + c`.
pub type Affine = [[f64; 3]; 2];

fn apply(matrix: &Affine, x: f64, y: f64) -> [f64; 2] {
    matrix.map(|[a, b, c]| a * x + b * y + c)
}

/// The colour of a plate position, which the matrices map to the paint's own units.
#[derive(Clone, Debug, PartialEq)]
pub enum Ink {
    Solid([u8; 4]),
    Linear {
        amount: [f64; 3],
        stops: Vec<ColorStop>,
    },
    /// The amount is the distance from the origin.
    Radial {
        place: Affine,
        stops: Vec<ColorStop>,
    },
    /// Eight by eight cells, one unit each.
    Pattern {
        place: Affine,
        rows: [u8; 8],
        foreground: [u8; 4],
        background: [u8; 4],
    },
}

impl Ink {
    /// `size` is the painted box in EMU and `grid` the same box in plate pixels from the origin.
    pub fn new(fill: &Fill, size: [f64; 2], grid: [f64; 2]) -> Result<Self> {
        let [w, h] = size;
        let [x, y] = [w / grid[0], h / grid[1]];
        let checked = |stops: &Vec<ColorStop>| {
            if stops.is_empty() {
                Err(RenderError::InvalidGeometry)
            } else {
                Ok(stops.clone())
            }
        };
        Ok(match fill {
            Fill::Solid(rgba) => Self::Solid(*rgba),
            Fill::Linear { angle, stops } => {
                let (vx, vy) = Rotation::new(*angle).apply(1., 0., 0., 0.);
                let span = vx.abs() * w + vy.abs() * h;
                let middle = 0.5 - (0.5 * w * vx + 0.5 * h * vy) / span;
                Self::Linear {
                    amount: [x * vx / span, y * vy / span, middle],
                    stops: checked(stops)?,
                }
            }
            Fill::Radial {
                center,
                radius_emu,
                stops,
            } => {
                let radius = *radius_emu as f64;
                let [cx, cy] = center.map(|n| -(n as f64) / radius);
                Self::Radial {
                    place: [[x / radius, 0., cx], [0., y / radius, cy]],
                    stops: checked(stops)?,
                }
            }
            Fill::Pattern {
                rows,
                foreground,
                background,
                unit_emu,
            } => {
                let unit = *unit_emu as f64;
                Self::Pattern {
                    place: [[x / unit, 0., 0.], [0., y / unit, 0.]],
                    rows: *rows,
                    foreground: *foreground,
                    background: *background,
                }
            }
        })
    }

    fn at(&self, x: f64, y: f64) -> Result<[u8; 4]> {
        match self {
            Self::Solid(rgba) => Ok(*rgba),
            Self::Linear {
                amount: [a, b, c],
                stops,
            } => gradient_color(stops, a * x + b * y + c),
            Self::Radial { place, stops } => {
                let [x, y] = apply(place, x, y);
                gradient_color(stops, x.hypot(y))
            }
            Self::Pattern {
                place,
                rows,
                foreground,
                background,
            } => {
                let [column, row] =
                    apply(place, x, y).map(|v| (v.floor() as i64).rem_euclid(8) as usize);
                Ok(if rows[row] & (128 >> column) != 0 {
                    *foreground
                } else {
                    *background
                })
            }
        }
    }

    fn mirror(&mut self, axis: usize, extent: f64) {
        let turn = |row: &mut [f64; 3]| {
            row[2] += row[axis] * extent;
            row[axis] = -row[axis];
        };
        match self {
            Self::Solid(_) => {}
            Self::Linear { amount, .. } => turn(amount),
            Self::Radial { place, .. } | Self::Pattern { place, .. } => {
                place.iter_mut().for_each(turn);
            }
        }
    }

    fn hash(&self, hash: &mut Sha256) {
        let mut colors = |stops: &[ColorStop]| {
            for stop in stops {
                hash.update(stop.offset.to_le_bytes());
                hash.update(stop.rgba);
            }
        };
        let place = match self {
            Self::Solid(rgba) => {
                hash.update(rgba);
                return;
            }
            Self::Linear { amount, stops } => {
                colors(stops);
                vec![*amount]
            }
            Self::Radial { place, stops } => {
                colors(stops);
                place.to_vec()
            }
            Self::Pattern {
                place,
                rows,
                foreground,
                background,
            } => {
                hash.update(rows);
                hash.update(foreground);
                hash.update(background);
                place.to_vec()
            }
        };
        floats(hash, place.into_iter().flatten());
    }
}

fn floats(hash: &mut Sha256, values: impl IntoIterator<Item = f64>) {
    for value in values {
        hash.update(value.to_le_bytes());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Join {
    Over,
    /// Adds up the weighted sides of a cross-fade.
    Add,
}

#[derive(Clone, Debug)]
pub enum Picture {
    Image(Arc<Image>),
    Plate(Arc<Plate>),
}

impl Picture {
    pub(crate) fn image(&self) -> Result<&Image> {
        match self {
            Self::Image(image) => Ok(image),
            Self::Plate(plate) => plate.image(),
        }
    }

    fn hash(&self, hash: &mut Sha256) {
        match self {
            Self::Image(image) => {
                hash.update(image.id.to_le_bytes());
                hash.update(image.revision.to_le_bytes());
            }
            Self::Plate(plate) => hash.update(plate.digest),
        }
    }
}

/// One thing drawn on a plate, in the plate's coordinates.
#[derive(Clone, Debug)]
pub enum Mark {
    Figure {
        contour: Arc<Contour>,
        /// From plate positions to the contour's units.
        place: Affine,
        ink: Ink,
    },
    /// Keeps of everything below only what lies inside the contour.
    Clip {
        contour: Arc<Contour>,
        place: Affine,
    },
    Layer {
        picture: Picture,
        frame: ImageFrame,
        /// Limits smooth samples to these first and last image columns and rows.
        window: Option<[f64; 4]>,
        opacity: f64,
        join: Join,
    },
    /// Averages the opacity of a plate along one axis, and tints it with a colour.
    Blur {
        plate: Arc<Plate>,
        radius: u32,
        vertical: bool,
        tint: Option<[u8; 4]>,
    },
}

impl Mark {
    /// Left, top, right and bottom of what the mark can change.
    pub fn bounds(&self) -> [f64; 4] {
        match self {
            Self::Figure { contour, place, .. } => {
                let [left, top, right, bottom] = contour.bounds();
                let back = inverse(place);
                let corners = [(left, top), (right, top), (left, bottom), (right, bottom)]
                    .map(|(x, y)| apply(&back, x, y));
                let range = |i: usize| {
                    corners
                        .iter()
                        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), at| {
                            (low.min(at[i]), high.max(at[i]))
                        })
                };
                let ((left, right), (top, bottom)) = (range(0), range(1));
                [left, top, right, bottom]
            }
            Self::Clip { .. } => [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ],
            Self::Layer { frame, .. } => frame.bounds(),
            Self::Blur {
                plate,
                radius,
                vertical,
                ..
            } => {
                let mut low = plate.origin.map(f64::from);
                let mut high = [0, 1].map(|i| low[i] + f64::from(plate.size[i]));
                let axis = usize::from(*vertical);
                low[axis] -= f64::from(*radius);
                high[axis] += f64::from(*radius);
                [low[0], low[1], high[0], high[1]]
            }
        }
    }

    /// Flips a mark whose own box starts at zero and has this extent.
    pub fn mirror(&mut self, axis: usize, extent: f64) {
        let turn = |place: &mut Affine| {
            for row in place {
                row[2] += row[axis] * extent;
                row[axis] = -row[axis];
            }
        };
        match self {
            Self::Figure { place, ink, .. } => {
                turn(place);
                ink.mirror(axis, extent);
            }
            Self::Clip { place, .. } => turn(place),
            Self::Layer { frame, .. } => {
                for corner in &mut frame.corners {
                    corner[axis] = extent - corner[axis];
                }
            }
            Self::Blur { .. } => {}
        }
    }

    fn check(&self) -> Result<u32> {
        let finite = |place: &Affine| {
            let [[a, b, _], [c, d, _]] = place;
            let area = a * d - b * c;
            place.as_flattened().iter().all(|v| v.is_finite()) && area.is_finite() && area != 0.
        };
        let (valid, depth) = match self {
            Self::Figure { place, .. } | Self::Clip { place, .. } => (finite(place), 0),
            Self::Layer {
                picture,
                frame,
                opacity,
                ..
            } => {
                frame.validate()?;
                let depth = match picture {
                    Picture::Image(_) => 0,
                    Picture::Plate(plate) => plate.depth + 1,
                };
                ((0.0..=1.).contains(opacity), depth)
            }
            Self::Blur { plate, .. } => (true, plate.depth + 1),
        };
        if valid {
            Ok(depth)
        } else {
            Err(RenderError::InvalidGeometry)
        }
    }

    fn hash(&self, hash: &mut Sha256) {
        match self {
            Self::Figure {
                contour,
                place,
                ink,
            } => {
                hash.update(b"figure");
                hash.update(contour.digest());
                floats(hash, place.as_flattened().iter().copied());
                ink.hash(hash);
            }
            Self::Clip { contour, place } => {
                hash.update(b"clip");
                hash.update(contour.digest());
                floats(hash, place.as_flattened().iter().copied());
            }
            Self::Layer {
                picture,
                frame,
                window,
                opacity,
                join,
            } => {
                hash.update(b"layer");
                picture.hash(hash);
                let window = window.unwrap_or([-1.; 4]);
                let edges = frame.corners.as_flattened().iter().copied();
                floats(
                    hash,
                    edges.chain(frame.crop).chain(window).chain([*opacity]),
                );
                hash.update([*join as u8, frame.smooth.into()]);
            }
            Self::Blur {
                plate,
                radius,
                vertical,
                tint,
            } => {
                hash.update(b"blur");
                hash.update(plate.digest);
                hash.update(radius.to_le_bytes());
                hash.update([(*vertical).into(), tint.is_some().into()]);
                hash.update(tint.unwrap_or_default());
            }
        }
    }
}

/// A transparent grid of pixels with marks on it. Its first pixel lies at `origin`.
#[derive(Debug)]
pub struct Plate {
    origin: [i32; 2],
    size: [u32; 2],
    marks: Vec<Mark>,
    depth: u32,
    digest: [u8; 32],
    painted: OnceLock<Result<(Image, Charge)>>,
}

impl Plate {
    pub fn new(origin: [i32; 2], size: [u32; 2], marks: Vec<Mark>) -> Result<Self> {
        if size.contains(&0) {
            return Err(RenderError::InvalidGeometry);
        }
        if u64::from(size[0]) * u64::from(size[1]) > (MAX_PIXEL_BYTES / 4) as u64 {
            return Err(RenderError::ResourceLimit);
        }
        let mut hash = Sha256::new();
        for value in origin {
            hash.update(value.to_le_bytes());
        }
        for value in size {
            hash.update(value.to_le_bytes());
        }
        let mut depth = 0;
        for mark in &marks {
            depth = depth.max(mark.check()?);
            mark.hash(&mut hash);
        }
        if depth > MAX_DEPTH {
            return Err(RenderError::ResourceLimit);
        }
        Ok(Self {
            origin,
            size,
            marks,
            depth,
            digest: hash.finalize().into(),
            painted: OnceLock::new(),
        })
    }

    pub fn origin(&self) -> [i32; 2] {
        self.origin
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn marks(&self) -> &[Mark] {
        &self.marks
    }

    /// Identifies the finished pixels.
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// Paints the plate on the CPU as an image of its own.
    pub fn rasterize(&self) -> Result<Image> {
        let (image, _room) = self.paint()?;
        Image::owned(self.size, Alpha::Premultiplied, image.bytes().to_vec())
    }

    /// The finished pixels, painted at most once.
    pub(crate) fn image(&self) -> Result<&Image> {
        self.painted
            .get_or_init(|| self.paint())
            .as_ref()
            .map(|(image, _)| image)
            .map_err(|error| *error)
    }

    fn paint(&self) -> Result<(Image, Charge)> {
        let [width, height] = self.size;
        let count = width as usize * height as usize;
        let room = reserve(Category::Tiles, count as u64 * 4)?;
        let mut pixels = vec![[0; 4]; count];
        for mark in &self.marks {
            match mark {
                Mark::Figure {
                    contour,
                    place,
                    ink,
                } => {
                    let Some(mask) = self.coverage(contour, place)? else {
                        continue;
                    };
                    self.each(&mut pixels, |index, x, y, pixel| {
                        let covered = mask.data()[index];
                        if covered != 0 {
                            let [r, g, b, a] = ink.at(x, y)?;
                            let a = multiply(a, covered);
                            let front = [multiply(r, a), multiply(g, a), multiply(b, a), a];
                            Kernels::active().blend(pixel, &front);
                        }
                        Ok(())
                    })?;
                }
                Mark::Clip { contour, place } => {
                    let mask = self.coverage(contour, place)?;
                    for (index, pixel) in pixels.iter_mut().enumerate() {
                        let covered = mask.as_ref().map_or(0, |mask| mask.data()[index]);
                        *pixel = pixel.map(|n| multiply(n, covered));
                    }
                }
                Mark::Layer {
                    picture,
                    frame,
                    window,
                    opacity,
                    join,
                } => {
                    let Some((frame, [columns, rows])) = self.reach(frame) else {
                        continue;
                    };
                    let image = picture.image()?;
                    for row in rows {
                        for column in columns.clone() {
                            let [x, y] = [column, row].map(|n| f64::from(n) + 0.5);
                            let front = image
                                .sample(&frame, *window, x, y)
                                .map(|n| (f64::from(n) * opacity).round() as u8);
                            let pixel =
                                &mut pixels[row as usize * width as usize + column as usize];
                            match join {
                                Join::Over => Kernels::active().blend(pixel, &front),
                                Join::Add => {
                                    for (out, value) in pixel.iter_mut().zip(front) {
                                        *out = out.saturating_add(value);
                                    }
                                }
                            }
                        }
                    }
                }
                Mark::Blur {
                    plate,
                    radius,
                    vertical,
                    tint,
                } => {
                    let source = plate.image()?;
                    let axis = usize::from(*vertical);
                    let radius = i64::from(*radius);
                    let start = [0, 1].map(|i| i64::from(self.origin[i] - plate.origin[i]));
                    let extent = plate.size.map(i64::from);
                    let alpha = |along: i64, across: i64| {
                        if !(0..extent[axis]).contains(&along) {
                            return 0;
                        }
                        let [x, y] = if axis == 0 {
                            [along, across]
                        } else {
                            [across, along]
                        };
                        i64::from(source.bytes()[(y * extent[0] + x) as usize * 4 + 3])
                    };
                    let [lines, length] = [self.size[1 - axis], self.size[axis]].map(i64::from);
                    for line in 0..lines {
                        let across = line + start[1 - axis];
                        if !(0..extent[1 - axis]).contains(&across) {
                            continue;
                        }
                        let first = start[axis];
                        let mut sum: i64 = (first - radius..first + radius)
                            .map(|n| alpha(n, across))
                            .sum();
                        for step in 0..length {
                            let along = first + step;
                            sum += alpha(along + radius, across);
                            let value = ((sum + radius) / (2 * radius + 1)) as u8;
                            sum -= alpha(along - radius, across);
                            let [x, y] = if axis == 0 {
                                [step, line]
                            } else {
                                [line, step]
                            };
                            let pixel = &mut pixels[y as usize * width as usize + x as usize];
                            *pixel = match tint {
                                None => [value; 4],
                                Some([r, g, b, a]) => {
                                    let a = multiply(*a, value);
                                    [multiply(*r, a), multiply(*g, a), multiply(*b, a), a]
                                }
                            };
                        }
                    }
                }
            }
        }
        let image = Image::new(
            0,
            0,
            self.size,
            width * 4,
            PixelFormat::Rgba8,
            Alpha::Premultiplied,
            pixels.into_flattened().into(),
        )?;
        Ok((image, room))
    }

    /// A frame from the plate's first pixel, with the columns and rows that it covers.
    pub(crate) fn reach(&self, frame: &ImageFrame) -> Option<(ImageFrame, [Range<u32>; 2])> {
        let [left, top] = self.origin.map(f64::from);
        let frame = ImageFrame {
            corners: frame.corners.map(|[x, y]| [x - left, y - top]),
            ..*frame
        };
        let bounds = frame.bounds();
        let place = Placement::default();
        let ranges = [0, 1].map(|i| place.target(i, bounds[i], bounds[i + 2], self.size[i]));
        (!ranges.iter().any(Range::is_empty)).then_some((frame, ranges))
    }

    fn each(
        &self,
        pixels: &mut [[u8; 4]],
        mut draw: impl FnMut(usize, f64, f64, &mut [u8; 4]) -> Result<()>,
    ) -> Result<()> {
        let width = self.size[0] as usize;
        let [left, top] = self.origin.map(|n| f64::from(n) + 0.5);
        for (index, pixel) in pixels.iter_mut().enumerate() {
            let x = left + (index % width) as f64;
            let y = top + (index / width) as f64;
            draw(index, x, y, pixel)?;
        }
        Ok(())
    }

    fn coverage(&self, contour: &Contour, place: &Affine) -> Result<Option<Mask>> {
        let Some(path) = contour.path() else {
            return Ok(None);
        };
        let [width, height] = self.size;
        let mut mask = Mask::new(width, height).ok_or(RenderError::ResourceLimit)?;
        let [[a, b, x], [c, d, y]] = inverse(place);
        let [left, top] = self.origin.map(f64::from);
        let transform = Transform::from_row(
            a as f32,
            c as f32,
            b as f32,
            d as f32,
            (x - left) as f32,
            (y - top) as f32,
        );
        let rule = if contour.is_even_odd() {
            FillRule::EvenOdd
        } else {
            FillRule::Winding
        };
        mask.fill_path(&path, rule, true, transform);
        Ok(Some(mask))
    }
}

/// `Plate::new` admits only matrices that have an inverse.
pub(crate) fn inverse(place: &Affine) -> Affine {
    let [[a, b, x], [c, d, y]] = *place;
    let area = a * d - b * c;
    [
        [d / area, -b / area, (b * y - d * x) / area],
        [-c / area, a / area, (c * x - a * y) / area],
    ]
}
