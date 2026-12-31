use eoc_model::{EMU_PER_TWIP, ModelError, SlideGeometry};

use super::Extent;

pub(super) type Point = [f64; 2];
pub(super) type Quad = [Point; 4];

const TOLERANCE: f64 = EMU_PER_TWIP as f64;

/// A rectangle with its own direction on the slide, measured in EMU from its first corner.
pub(super) struct Area {
    geometry: Option<SlideGeometry>,
    size: Point,
}

fn span(values: impl IntoIterator<Item = f64>) -> [f64; 2] {
    values
        .into_iter()
        .fold([f64::INFINITY, f64::NEG_INFINITY], |[low, high], v| {
            [low.min(v), high.max(v)]
        })
}

fn cross(a: Point, b: Point, p: Point) -> f64 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

fn edges(quad: &Quad) -> impl Iterator<Item = (Point, Point)> + '_ {
    (0..4).map(|i| (quad[i], quad[(i + 1) % 4]))
}

fn distance_to_edge([a, b]: [Point; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let length = d[0] * d[0] + d[1] * d[1];
    let at = if length == 0. {
        0.
    } else {
        (-(a[0] * d[0] + a[1] * d[1]) / length).clamp(0., 1.)
    };
    (a[0] + at * d[0]).hypot(a[1] + at * d[1])
}

impl Area {
    pub(super) fn plain(width: u64, height: u64) -> Self {
        Self {
            geometry: None,
            size: [width as f64, height as f64],
        }
    }

    pub(super) fn object(geometry: SlideGeometry) -> Self {
        let [origin, right, _, bottom] = geometry.corners_emu;
        let length = |p: Point| (p[0] - origin[0]).hypot(p[1] - origin[1]);
        Self {
            geometry: Some(geometry),
            size: [length(right), length(bottom)],
        }
    }

    pub(super) fn size(&self) -> Point {
        self.size
    }

    pub(super) fn local(&self, quad: &Quad) -> Result<Quad, ModelError> {
        let mut result = *quad;
        if let Some(geometry) = &self.geometry {
            for p in &mut result {
                let [x, y] = geometry.local_fraction(*p)?;
                *p = [x * self.size[0], y * self.size[1]];
            }
        }
        Ok(result)
    }

    /// How much of a local quad lies past the two edges of one axis.
    pub(super) fn beyond(&self, quad: &Quad, axis: usize) -> Option<Extent> {
        let [low, high] = span(quad.iter().map(|p| p[axis]));
        let size = self.size[axis];
        if low >= -TOLERANCE && high <= size + TOLERANCE {
            None
        } else if high <= 0. || low >= size {
            Some(Extent::Whole)
        } else {
            Some(Extent::Partial)
        }
    }

    fn separated(&self, quad: &Quad, inset: f64) -> bool {
        let [w, h] = self.size;
        let (left, top, right, bottom) = (inset, inset, w - inset, h - inset);
        let outside = |axis: usize, from: f64, to: f64| {
            let [low, high] = span(quad.iter().map(|p| p[axis]));
            high <= from || low >= to
        };
        if outside(0, left, right) || outside(1, top, bottom) {
            return true;
        }
        let area = [[left, top], [right, top], [right, bottom], [left, bottom]];
        edges(quad).filter(|(a, b)| a != b).any(|(a, b)| {
            let [low, high] = span(quad.iter().map(|&p| cross(a, b, p)));
            let [first, last] = span(area.iter().map(|&p| cross(a, b, p)));
            last <= low || first >= high
        })
    }

    pub(super) fn outside(&self, quad: &Quad) -> Option<Extent> {
        let extent = self.beyond(quad, 0).max(self.beyond(quad, 1))?;
        Some(if self.separated(quad, 0.) {
            Extent::Whole
        } else {
            extent
        })
    }

    pub(super) fn covers(&self, quad: &Quad, ellipse: bool) -> Option<Extent> {
        if self.separated(
            quad,
            TOLERANCE.min(self.size[0] / 4.).min(self.size[1] / 4.),
        ) {
            return None;
        }
        if !ellipse {
            let inside = (0..2).all(|axis| self.beyond(quad, axis).is_none());
            return Some(if inside {
                Extent::Whole
            } else {
                Extent::Partial
            });
        }
        let unit = quad.map(|p| [0, 1].map(|axis| 2. * p[axis] / self.size[axis] - 1.));
        if unit.iter().all(|p| p[0].hypot(p[1]) <= 1.) {
            return Some(Extent::Whole);
        }
        let sides = edges(&unit).map(|(a, b)| cross(a, b, [0., 0.]));
        let [low, high] = span(sides);
        let around = low >= 0. || high <= 0.;
        let near = edges(&unit).any(|(a, b)| distance_to_edge([a, b]) < 1.);
        (around || near).then_some(Extent::Partial)
    }
}
