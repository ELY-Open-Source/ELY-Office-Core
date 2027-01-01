use super::{Error, Result};
use eoc_model::{Segment, SlideSize, VectorPath};

type Point = [f64; 2];

#[derive(Clone)]
struct Edge {
    from: Point,
    to: Point,
    end: f64,
}

#[derive(Clone)]
pub(super) struct Motion {
    edges: Vec<Edge>,
    last: Point,
    length: f64,
    /// PowerPoint 16.0.20625 measures the way in shares of the page, so that a tenth of its height
    /// takes as long as a tenth of its width.
    page: Point,
}

fn distance(a: Point, b: Point) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn midpoint(a: Point, b: Point) -> Point {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

impl Motion {
    /// The offset turns path coordinates into displacements of the object.
    pub(super) fn new(path: VectorPath, offset: Point, size: SlideSize) -> Result<Self> {
        let point = |[x, y]: [i64; 2]| [x as f64 + offset[0], y as f64 + offset[1]];
        let mut motion = Self {
            edges: Vec::new(),
            last: [0., 0.],
            length: 0.,
            page: [size.width_emu as f64, size.height_emu as f64],
        };
        let mut first = [0., 0.];
        for segment in path.segments {
            match segment {
                Segment::Move(to) => {
                    first = point(to);
                    motion.last = first;
                }
                Segment::Line(to) => motion.line(point(to))?,
                Segment::Close => motion.line(first)?,
                Segment::Cubic(a, b, to) => motion.cubic(point(a), point(b), point(to), 0)?,
                Segment::Quadratic(..) => {
                    return Err(Error::Model(eoc_model::ModelError::InvalidAnimation));
                }
            }
        }
        Ok(motion)
    }

    fn line(&mut self, to: Point) -> Result<()> {
        let share = |at: Point| [at[0] / self.page[0], at[1] / self.page[1]];
        let len = distance(share(self.last), share(to));
        if len > 0. {
            if self.edges.len() >= 262_144 {
                return Err(Error::Limit);
            }
            self.length += len;
            self.edges.push(Edge {
                from: self.last,
                to,
                end: self.length,
            });
        }
        self.last = to;
        Ok(())
    }

    fn cubic(&mut self, a: Point, b: Point, to: Point, depth: u8) -> Result<()> {
        let start = self.last;
        let chord = distance(start, to);
        let polygon = distance(start, a) + distance(a, b) + distance(b, to);
        if polygon - chord <= 0.01 || depth == 20 {
            return self.line(to);
        }
        let s = midpoint(start, a);
        let m = midpoint(a, b);
        let e = midpoint(b, to);
        let l = midpoint(s, m);
        let r = midpoint(m, e);
        self.cubic(s, l, midpoint(l, r), depth + 1)?;
        self.cubic(r, e, to, depth + 1)
    }

    pub(super) fn position(&self, t: f64) -> Point {
        let distance = t * self.length;
        let index = self.edges.partition_point(|edge| edge.end <= distance);
        let Some(edge) = self.edges.get(index) else {
            return self.last;
        };
        let prev = if index == 0 {
            0.
        } else {
            self.edges[index - 1].end
        };
        let ratio = (distance - prev) / (edge.end - prev);
        // Shares of the page are no whole numbers, and their rounding must not show in EMU.
        std::array::from_fn(|i| {
            let at = edge.from[i] + ratio * (edge.to[i] - edge.from[i]);
            (at * 1e6).round() / 1e6
        })
    }
}
