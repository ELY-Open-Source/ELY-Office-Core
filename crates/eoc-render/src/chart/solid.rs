//! Bars with depth. The front of their box is the plot area, and depth is a slanted shift.

use super::{
    Builder, ChartHit, ChartPoint, LabelKind, Point, Rect, Result, Shape, axes::OVERHANG, ink::Ink,
    invalid,
};
use eoc_model::{Axis, BarShape, TickLabels, View3d};
use std::cmp::Ordering;
use std::f64::consts::TAU;

/// The gap beside and behind bars in percent when the file states none.
pub(super) const GAP: u16 = 150;
/// The space around the box and the depth behind it in parts of its width. Excel 16.0.20625.
const BORDER: f64 = 0.0054;
const BEHIND: f64 = 0.011;
/// From the edge of the floor to the names of the rows, and the part of it that takes space, in ems.
const NAMES: f64 = 1.17;
const NAMES_TAKEN: f64 = 0.61;
/// Sides that stand in for a round body.
const SIDES: usize = 64;

/// Light on a face by the parts of its normal to the right, up and to the front.
/// Measured in Excel 16.0.20625, like the highlight.
const AMBIENT: f64 = 0.3745;
const LIGHT: Space = [0.2655, 0.3855, 0.6255];
const HIGHLIGHT: f64 = 42.;
const SHARPNESS: i32 = 33;

/// Right, up and to the front.
type Space = [f64; 3];

/// The depth of the box behind the plot area.
#[derive(Clone, Copy, Debug)]
pub(super) struct Depth {
    length: f64,
    /// How far one pixel of depth moves to the right and up.
    right: f64,
    up: f64,
    rows: usize,
    gap: f64,
}

impl Depth {
    /// A point moved to a part of the depth, which is 0 in front and 1 at the back.
    pub fn at(self, p: Point, part: f64) -> Point {
        Point {
            x: p.x + self.right * self.length * part,
            y: p.y - self.up * self.length * part,
        }
    }

    /// The middle and the half size of a body along the depth.
    fn row(self, row: usize) -> [f64; 2] {
        let slot = self.length / self.rows as f64;
        [(row as f64 + 0.5) * slot, 0.5 * slot / (1. + self.gap)]
    }

    /// The part of the depth where the bodies of a row begin.
    pub fn front(self, row: usize) -> f64 {
        let [middle, half] = self.row(row);
        (middle - half) / self.length
    }

    fn project(self, [right, up, front]: Space) -> Point {
        Point {
            x: right - self.right * front,
            y: self.up * front - up,
        }
    }

    /// Seen from the other side, the value axis stands at the back.
    pub fn turned(self) -> bool {
        self.right < 0.
    }

    /// Seen from below, the floor and everything along it are hidden.
    pub fn below(self) -> bool {
        self.up < 0.
    }

    fn faces(self, normal: Space) -> bool {
        dot(normal, [self.right, self.up, 1.]) > 1e-9
    }

    fn lit(self, rgba: [u8; 4], normal: Space) -> [u8; 4] {
        let view = unit([self.right, self.up, 1.]);
        let sun = unit(LIGHT);
        let half = unit([0, 1, 2].map(|i| view[i] + sun[i]));
        let light = AMBIENT + dot(normal, LIGHT).max(0.);
        let shine = HIGHLIGHT * dot(normal, half).max(0.).powi(SHARPNESS);
        let [r, g, b, a] = rgba;
        let [r, g, b] = [r, g, b].map(|c| (f64::from(c) * light + shine).round().min(255.) as u8);
        [r, g, b, a]
    }
}

fn dot(a: Space, b: Space) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn minus(a: Space, b: Space) -> Space {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: Space, b: Space) -> Space {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: Space) -> Space {
    let length = dot(a, a).sqrt();
    a.map(|v| v / length)
}

/// One bar before it is drawn, in pixels of the front of the box.
#[derive(Clone, Copy, Debug)]
pub(super) struct Body {
    /// Its place in the points of the chart.
    pub index: usize,
    pub row: usize,
    /// The bar grows along x instead of y.
    pub horizontal: bool,
    /// Middle and half size beside its neighbours.
    pub across: [f64; 2],
    /// Where the value starts and ends.
    pub ends: [f64; 2],
    /// Where a cone or pyramid has its full width and where its tip is.
    pub taper: [f64; 2],
}

impl Body {
    /// Bodies farther away come first, and then those that the next one hides in part.
    fn order(&self, other: &Self, depth: Depth) -> Ordering {
        let [right, up] = [depth.right, depth.up].map(|slant| if slant < 0. { -1. } else { 1. });
        let key = |body: &Self| {
            let low = body.ends[0].min(body.ends[1]);
            let high = body.ends[0].max(body.ends[1]);
            if body.horizontal {
                (
                    -up * body.across[0],
                    right * if right < 0. { high } else { low },
                )
            } else {
                (
                    right * body.across[0],
                    -up * if up < 0. { low } else { high },
                )
            }
        };
        let ((a, b), (c, d)) = (key(self), key(other));
        let rows = other.row.cmp(&self.row);
        rows.then(a.total_cmp(&c)).then(b.total_cmp(&d))
    }

    /// The outline at one end, as far as the body is still wide there.
    fn ring(&self, end: f64, corners: &[[f64; 2]], tapered: bool, depth: [f64; 2]) -> Vec<Space> {
        let [base, tip] = self.taper;
        let scale = if tapered && base != tip {
            ((tip - end) / (tip - base)).clamp(0., 1.)
        } else {
            1.
        };
        let [middle, half] = self.across;
        let place = |&[u, v]: &[f64; 2]| {
            let front = -(depth[0] + depth[1] * scale * v);
            if self.horizontal {
                [end, -middle + half * scale * u, front]
            } else {
                [middle + half * scale * u, -end, front]
            }
        };
        corners.iter().map(place).collect()
    }
}

fn middle(points: &[Space]) -> Space {
    let sum = points.iter().fold([0.; 3], |sum, p| {
        [sum[0] + p[0], sum[1] + p[1], sum[2] + p[2]]
    });
    sum.map(|v| v / points.len() as f64)
}

impl Builder<'_> {
    fn rows_axis(&self) -> Option<&Axis> {
        let look = &self.chart.look;
        look.view.filter(|view| view.rows)?;
        let axis = look.rows_axis.as_ref()?;
        (!axis.hidden && axis.look.labels != TickLabels::None).then_some(axis)
    }

    /// The space on the right that the names of series behind each other need.
    pub(super) fn row_names_width(&mut self) -> Result<f64> {
        // Names on the left share the space of the value axis.
        let beside = |view: View3d| (0..=90).contains(&view.rotation);
        let Some(axis) = self
            .rows_axis()
            .filter(|_| self.chart.look.view.is_some_and(beside))
        else {
            return Ok(0.);
        };
        let font = self.font(&axis.look.text, self.em * 0.8);
        let data = self.data;
        let mut wide = 0_f64;
        for row in &data.series {
            wide = wide.max(self.measure(&row.name, &font)?.0 * font.em);
        }
        Ok((wide + NAMES_TAKEN * font.em - OVERHANG * self.pt()).max(0.))
    }

    /// The names stand beside the floor at the middle of their rows.
    pub(super) fn row_names(&mut self) -> Result<()> {
        let (Some(axis), Some(depth)) = (self.rows_axis(), self.depth) else {
            return Ok(());
        };
        if depth.below() {
            return Ok(());
        }
        let mut font = self.font(&axis.look.text, self.em * 0.8);
        let turn = font.angle.take().unwrap_or(0.);
        let data = self.data;
        let line = self.measure("0", &font)?.1 * font.em;
        let step = (depth.up * depth.length / depth.rows as f64).abs();
        // Names closer than a line leave some out.
        let skip = (line / step)
            .ceil()
            .clamp(1., data.series.len().max(1) as f64) as usize;
        let edge = Point {
            x: if depth.turned() {
                self.plot.left
            } else {
                self.plot.right
            },
            y: self.plot.bottom,
        };
        let side = if depth.turned() { -1. } else { 1. };
        for (row, series) in data.series.iter().enumerate().step_by(skip) {
            let wide = self.measure(&series.name, &font)?.0 * font.em;
            let at = depth.at(edge, depth.row(row)[0] / depth.length);
            let center = Point {
                x: at.x + side * (NAMES * font.em + 0.5 * wide),
                y: at.y,
            };
            let kind = LabelKind::Tick {
                secondary: false,
                x: true,
            };
            let slot = (wide * 1.01, 1.5 * line);
            self.label(kind, series.name.clone(), center, slot, &font, turn)?;
        }
        Ok(())
    }

    /// Takes the space for the depth from the plot area, which becomes the front of the box.
    pub(super) fn deepen(&mut self) -> Result<()> {
        if let Some((front, depth)) = self.boxed_plot()? {
            self.plot = front;
            self.depth = Some(depth);
        }
        Ok(())
    }

    /// The front and the depth of the box that fits into the plot area.
    pub(super) fn boxed_plot(&self) -> Result<Option<(Rect, Depth)>> {
        let chart = self.chart;
        let Some(view) = chart.look.view else {
            return Ok(None);
        };
        let axes = self.axes[0].ok_or_else(invalid)?;
        let [group, _] = self.bar_groups()?;
        let width = group.ok_or_else(invalid)?.width;
        let room = self.plot;
        let (wide, high) = (room.right - room.left, room.bottom - room.top);
        let along = if axes.horizontal { high } else { wide };
        let rows = if view.rows { chart.series.len() } else { 1 };
        let gap = f64::from(view.gap_depth.unwrap_or(GAP)) / 100.;
        let (up, _) = f64::from(view.elevation).to_radians().sin_cos();
        let (right, _) = f64::from(view.rotation).to_radians().sin_cos();
        // A single bar stands on a square at a depth of 100 percent.
        let share = width / along * (1. + gap) * rows as f64 * f64::from(view.depth) / 100.;
        // The front has the proportions of the room, and the whole box is made to fit it.
        let mut tall = match view.height {
            Some(height) => f64::from(height) / 100.,
            None => high / wide,
        };
        if view.rows {
            // Excel counts whole steps between the numbers of categories and of rows.
            let categories = axes.category_span().round().max(1.);
            tall *= ((categories + rows as f64) / 2.).floor() / categories;
        }
        let deep = share * if axes.horizontal { tall } else { 1. };
        let behind = [right, up].map(|slant| slant.abs() * (deep + BEHIND));
        let size = [1. + 2. * BORDER + behind[0], tall + 2. * BORDER + behind[1]];
        let scale = (wide / size[0]).min(high / size[1]);
        let length = scale * deep;
        let middle = room.center();
        // The back sticks out where it is shifted to, and the front stands at the other end.
        let before = |slant: f64, behind: f64| BORDER + if slant < 0. { behind } else { 0. };
        let left = middle.x - scale * (0.5 * size[0] - before(right, behind[0]));
        let bottom = middle.y + scale * (0.5 * size[1] - before(up, behind[1]));
        let front = Rect {
            left,
            top: bottom - scale * tall,
            right: left + scale,
            bottom,
        };
        front.validate()?;
        let depth = Depth {
            length,
            right,
            up,
            rows,
            gap,
        };
        Ok(Some((front, depth)))
    }

    pub(super) fn bodies(&mut self, mut bodies: Vec<Body>) -> Result<()> {
        let Some(depth) = self.depth else {
            return Ok(());
        };
        bodies.sort_by(|a, b| a.order(b, depth));
        bodies.iter().try_for_each(|body| self.body(body))
    }

    fn body(&mut self, body: &Body) -> Result<()> {
        let depth = self.depth.ok_or_else(invalid)?;
        let point = self.points[body.index];
        let look = &self.chart.series[point.series].look;
        let shape = look.solid.unwrap_or(BarShape::Box);
        let round = matches!(
            shape,
            BarShape::Cylinder | BarShape::Cone | BarShape::ConeToMax
        );
        let tapered = !matches!(shape, BarShape::Box | BarShape::Cylinder);
        let corners: Vec<[f64; 2]> = if round {
            let angle = |i| i as f64 / SIDES as f64 * TAU;
            (0..SIDES)
                .map(|i| [angle(i).cos(), angle(i).sin()])
                .collect()
        } else {
            vec![[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]]
        };
        let place = depth.row(body.row);
        let [near, far] = body
            .ends
            .map(|end| body.ring(end, &corners, tapered, place));
        let count = corners.len();
        let (inner, outer) = (middle(&near), middle(&far));
        let normal = |i: usize| -> Option<Space> {
            let next = (i + 1) % count;
            // The narrow end of a cone is a single point, so the wide one gives the direction.
            let size = |ring: &[Space], center: Space| {
                let d = minus(ring[i], center);
                dot(d, d)
            };
            let (wide, thin, center) = if size(&near, inner) >= size(&far, outer) {
                (&near, &far, inner)
            } else {
                (&far, &near, outer)
            };
            let normal = cross(minus(wide[next], wide[i]), minus(thin[i], wide[i]));
            let out = minus(middle(&[wide[i], wide[next]]), center);
            let flat = dot(normal, normal) < 1e-12;
            (!flat).then(|| unit(normal.map(|v| v * dot(normal, out).signum())))
        };
        let shown: Vec<Option<Space>> = (0..count)
            .map(|i| normal(i).filter(|&n| depth.faces(n)))
            .collect();
        let (ink, pen) = self.bar_look(point);
        let hidden = |i: usize| shown[(i + count - 1) % count].is_none();
        let first = (0..count).find(|&i| shown[i].is_some() && hidden(i));
        let see_through = ink.plain().is_some_and(|[.., a]| a < 255);
        for i in first.into_iter().flat_map(|first| first..first + count) {
            let Some(normal) = shown[i % count] else {
                continue;
            };
            // Each side of a round body reaches below the next one, which leaves no seam.
            let more = round && !see_through && shown[(i + 1) % count].is_some();
            let last = i + 1 + usize::from(more);
            let forth = (i..=last).map(|k| near[k % count]);
            let back = (i..=last).rev().map(|k| far[k % count]);
            let face: Vec<_> = forth.chain(back).collect();
            self.face(point, &face, normal, &ink)?;
            if let Some(pen) = pen.as_ref().filter(|_| !round) {
                self.edges(point, &face, pen)?;
            }
        }
        let axis = unit(if body.ends[0] == body.ends[1] {
            if body.horizontal {
                [1., 0., 0.]
            } else {
                [0., 1., 0.]
            }
        } else {
            minus(outer, inner)
        });
        for (ring, normal) in [(&near, axis.map(|v| -v)), (&far, axis)] {
            let size = minus(ring[0], middle(ring));
            if depth.faces(normal) && dot(size, size) > 1e-6 {
                self.face(point, ring, normal, &ink)?;
                if let Some(pen) = &pen {
                    self.edges(point, ring, pen)?;
                }
            }
        }
        Ok(())
    }

    fn face(&mut self, point: ChartPoint, face: &[Space], normal: Space, ink: &Ink) -> Result<()> {
        let depth = self.depth.ok_or_else(invalid)?;
        let Some(rgba) = ink.plain() else {
            return Ok(());
        };
        let points: Vec<_> = face.iter().map(|&p| depth.project(p)).collect();
        let mut area = Rect {
            left: f64::INFINITY,
            top: f64::INFINITY,
            right: f64::NEG_INFINITY,
            bottom: f64::NEG_INFINITY,
        };
        for p in &points {
            area.left = area.left.min(p.x);
            area.top = area.top.min(p.y);
            area.right = area.right.max(p.x);
            area.bottom = area.bottom.max(p.y);
        }
        let gradient = ink.gradient(area).map(|mut gradient| {
            for stop in &mut gradient.stops {
                stop.rgba = depth.lit(stop.rgba, normal);
            }
            gradient
        });
        let hit = ChartHit {
            series: point.series,
            point: Some(point.point),
        };
        let rgba = depth.lit(rgba, normal);
        self.filled(Shape::Polygon(points), rgba, gradient, Some(hit), hit.point)
    }

    fn edges(&mut self, point: ChartPoint, face: &[Space], pen: &super::ink::Pen) -> Result<()> {
        let depth = self.depth.ok_or_else(invalid)?;
        let points = face.iter().map(|&p| depth.project(p)).collect();
        let hit = ChartHit {
            series: point.series,
            point: Some(point.point),
        };
        self.stroke(points, true, pen, Some(hit), hit.point)
    }
}
