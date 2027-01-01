use sha2::{Digest as _, Sha256};
use tiny_skia::{Path, PathBuilder, PathSegment, Point};

use crate::RenderError;

/// Largest distance between a curve and its edges, in pixels. Samples lie a quarter pixel apart.
const FLATNESS: f32 = 1. / 32.;
const MAX_STEPS: f32 = 256.;
#[cfg(feature = "gpu")]
const MAX_BANDS: usize = 64;

/// A filled outline as closed polygons in units of its own, uploaded once however it is placed.
#[derive(Debug)]
pub struct Contour {
    loops: Vec<Vec<[f32; 2]>>,
    bounds: [f64; 4],
    even_odd: bool,
    digest: [u8; 32],
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    passing: bool,
}

fn between(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

struct Flattener {
    scale: [f32; 2],
    loops: Vec<Vec<[f32; 2]>>,
}

impl Flattener {
    fn bend(&self, a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
        let part = |i: usize| (a[i] - 2. * b[i] + c[i]) * self.scale[i];
        part(0).hypot(part(1))
    }

    fn last(&self) -> [f32; 2] {
        self.loops
            .last()
            .and_then(|points| points.last())
            .copied()
            .unwrap_or_default()
    }

    fn curve(&mut self, square: f32, at: impl Fn(f32) -> [f32; 2]) {
        let steps = square.sqrt().ceil().clamp(1., MAX_STEPS);
        if let Some(points) = self.loops.last_mut() {
            points.extend((1..=steps as u32).map(|i| at(i as f32 / steps)));
        }
    }

    fn add(&mut self, segment: PathSegment) {
        let point = |p: Point| [p.x, p.y];
        match segment {
            PathSegment::MoveTo(to) => self.loops.push(vec![point(to)]),
            PathSegment::LineTo(to) => {
                if let Some(points) = self.loops.last_mut() {
                    points.push(point(to));
                }
            }
            PathSegment::QuadTo(control, to) => {
                let (from, control, to) = (self.last(), point(control), point(to));
                let square = self.bend(from, control, to) / (4. * FLATNESS);
                self.curve(square, |t| {
                    between(between(from, control, t), between(control, to, t), t)
                });
            }
            PathSegment::CubicTo(first, second, to) => {
                let from = self.last();
                let (a, b, to) = (point(first), point(second), point(to));
                let bend = self.bend(from, a, b).max(self.bend(a, b, to));
                self.curve(0.75 * bend / FLATNESS, |t| {
                    let middle = between(a, b, t);
                    let left = between(between(from, a, t), middle, t);
                    let right = between(middle, between(b, to, t), t);
                    between(left, right, t)
                });
            }
            PathSegment::Close => {
                // A segment after this one continues from the start of the closed loop.
                if let Some(first) = self.loops.last().and_then(|points| points.first()) {
                    let first = *first;
                    self.loops.push(vec![first]);
                }
            }
        }
    }
}

impl Contour {
    /// `scale` holds the pixels per unit for which the edges must look like the curves.
    pub(crate) fn new(
        path: &Path,
        scale: [f64; 2],
        even_odd: bool,
        passing: bool,
    ) -> Result<Self, RenderError> {
        let mut flat = Flattener {
            scale: scale.map(|n| n as f32),
            loops: Vec::new(),
        };
        path.segments().for_each(|segment| flat.add(segment));
        let mut loops = flat.loops;
        loops.retain(|points| points.len() > 2);
        let mut bounds = [
            f32::INFINITY,
            f32::INFINITY,
            f32::NEG_INFINITY,
            f32::NEG_INFINITY,
        ];
        let mut hash = Sha256::new();
        hash.update([u8::from(even_odd)]);
        for points in &loops {
            hash.update((points.len() as u64).to_le_bytes());
            for &[x, y] in points {
                if !x.is_finite() || !y.is_finite() {
                    return Err(RenderError::InvalidGeometry);
                }
                bounds = [
                    bounds[0].min(x),
                    bounds[1].min(y),
                    bounds[2].max(x),
                    bounds[3].max(y),
                ];
                hash.update(x.to_le_bytes());
                hash.update(y.to_le_bytes());
            }
        }
        if loops.is_empty() {
            bounds = [0.; 4];
        }
        Ok(Self {
            loops,
            bounds: bounds.map(f64::from),
            even_odd,
            digest: hash.finalize().into(),
            passing,
        })
    }

    /// Left, top, right and bottom in the contour's own units.
    pub fn bounds(&self) -> [f64; 4] {
        self.bounds
    }

    pub fn is_empty(&self) -> bool {
        self.loops.is_empty()
    }

    /// Identifies the edges, whatever they were made from.
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    pub(crate) fn is_even_odd(&self) -> bool {
        self.even_odd
    }

    pub(super) fn path(&self) -> Option<Path> {
        let mut builder = PathBuilder::new();
        for points in &self.loops {
            let [x, y] = points[0];
            builder.move_to(x, y);
            for &[x, y] in &points[1..] {
                builder.line_to(x, y);
            }
            builder.close();
        }
        builder.finish()
    }
}

#[cfg(feature = "gpu")]
impl Contour {
    /// An outline that no other frame shows is not worth a place in the cache.
    pub(crate) fn is_passing(&self) -> bool {
        self.passing
    }

    /// The layout that `covered` in the shader reads: a header, the bands, all edges, and the edges of each band.
    pub(crate) fn words(&self) -> Vec<u8> {
        let mut edges = Vec::new();
        for points in &self.loops {
            for (index, &[x0, y0]) in points.iter().enumerate() {
                let [x1, y1] = points[(index + 1) % points.len()];
                if y0 != y1 {
                    edges.push([x0, y0, y1, (x1 - x0) / (y1 - y0)]);
                }
            }
        }
        let count = (edges.len() / 4).clamp(1, MAX_BANDS);
        let [_, top, _, bottom] = self.bounds.map(|n| n as f32);
        let scale = if bottom > top {
            count as f32 / (bottom - top)
        } else {
            0.
        };
        let mut bands = vec![Vec::new(); count];
        for edge in &edges {
            let [_, a, b, _] = *edge;
            // A little overlap keeps a sample on the border of two bands complete.
            let low = ((a.min(b) - top) * scale - 0.01).floor().max(0.) as usize;
            let high = ((a.max(b) - top) * scale + 0.01).floor().max(0.) as usize;
            for band in &mut bands[low.min(count - 1)..=high.min(count - 1)] {
                band.push(*edge);
            }
        }
        let mut bytes = Vec::new();
        let mut word = |value: u32| bytes.extend_from_slice(&value.to_ne_bytes());
        word(count as u32);
        word(top.to_bits());
        word(scale.to_bits());
        word(edges.len() as u32);
        let mut start = 4 + 2 * count + 4 * edges.len();
        for band in &bands {
            word(start as u32);
            word(band.len() as u32);
            start += 4 * band.len();
        }
        for value in edges.iter().chain(bands.iter().flatten()).flatten() {
            word(value.to_bits());
        }
        bytes
    }
}
