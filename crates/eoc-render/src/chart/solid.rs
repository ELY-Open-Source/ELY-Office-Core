//! Bars with depth. The front of their box is the plot area, and depth is a slanted shift.

use super::{
    Builder, ChartHit, ChartPoint, LabelKind, Point, Rect, Result, Shape,
    axes::{BELOW, OVERHANG},
    depth::{Depth, Facing, Out, Space, cross, dot, middle, minus, unit},
    ink::Ink,
    invalid,
};
use eoc_model::{Axis, BarShape, TickLabels};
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
        let key = |body: &Self| {
            // Right, up and to the front.
            let (beside, along, ends) = if body.horizontal {
                (-body.across[0], 0, body.ends)
            } else {
                (body.across[0], 1, body.ends.map(|end| -end))
            };
            let front = -depth.row(body.row)[0];
            [
                depth.near(2, [front; 2]),
                depth.near(1 - along, [beside; 2]),
                depth.near(along, ends),
            ]
        };
        let (own, next) = (key(self), key(other));
        let places = own.iter().zip(next);
        places.fold(Ordering::Equal, |order, (a, b)| order.then(a.total_cmp(&b)))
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

impl Builder<'_> {
    fn rows_axis(&self) -> Option<&Axis> {
        let look = &self.chart.look;
        look.view.filter(|view| view.rows)?;
        let axis = look.rows_axis.as_ref()?;
        (!axis.hidden && axis.look.labels != TickLabels::None).then_some(axis)
    }

    /// The side on which the names of series behind each other need space, and how much.
    pub(super) fn row_names_space(&mut self) -> Result<Option<(Out, f64)>> {
        let (Some(axis), Some(view)) = (self.rows_axis(), self.chart.look.view) else {
            return Ok(None);
        };
        let out = match Facing::of(&view) {
            Some(facing) => facing.names(),
            None if (0..=90).contains(&view.rotation) => Out::Right,
            // Names on the left share the space of the value axis.
            None => return Ok(None),
        };
        let font = self.font(&axis.look.text, self.em * 0.8);
        let data = self.data;
        let over = OVERHANG * self.pt();
        if out == Out::Below {
            let line = self.measure("0", &font)?.1;
            return Ok(Some((out, ((BELOW + line) * font.em - over).max(0.))));
        }
        let mut wide = 0_f64;
        for row in &data.series {
            wide = wide.max(self.measure(&row.name, &font)?.0 * font.em);
        }
        Ok(Some((out, (wide + NAMES_TAKEN * font.em - over).max(0.))))
    }

    /// The names stand beside the floor at the middle of their rows.
    pub(super) fn row_names(&mut self) -> Result<()> {
        let (Some(axis), Some(depth)) = (self.rows_axis(), self.depth) else {
            return Ok(());
        };
        if depth.below() {
            return Ok(());
        }
        if let Some(facing) = depth.facing() {
            let axis = axis.clone();
            return self.edge_names(&axis, depth, facing);
        }
        let mut font = self.font(&axis.look.text, self.em * 0.8);
        let turn = font.angle.take().unwrap_or(0.);
        let data = self.data;
        let line = self.measure("0", &font)?.1 * font.em;
        let corner = Point { x: 0., y: 0. };
        let step = (depth.at(corner, 1.).y / depth.rows as f64).abs();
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
        if let Some(facing) = Facing::of(&view) {
            let (front, depth) = Depth::seen(&view, facing, [tall, deep], room, rows, gap);
            front.validate()?;
            return Ok(Some((front, depth)));
        }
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
        let depth = Depth::slanted(length, [right, up], rows, gap);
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
            .map(|i| {
                let at = middle(&[near[i], near[(i + 1) % count], far[i]]);
                normal(i).filter(|&n| depth.faces(n, at))
            })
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
            if depth.faces(normal, ring[0]) && dot(size, size) > 1e-6 {
                self.face(point, ring, normal, &ink)?;
                if let Some(pen) = &pen {
                    self.edges(point, ring, pen)?;
                }
            }
        }
        Ok(())
    }

    pub(super) fn face(
        &mut self,
        point: ChartPoint,
        face: &[Space],
        normal: Space,
        ink: &Ink,
    ) -> Result<()> {
        let depth = self.depth.ok_or_else(invalid)?;
        let Some(rgba) = ink.plain() else {
            return Ok(());
        };
        let at = middle(face);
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
                stop.rgba = depth.lit(stop.rgba, normal, at);
            }
            gradient
        });
        let hit = ChartHit {
            series: point.series,
            point: Some(point.point),
        };
        let rgba = depth.lit(rgba, normal, at);
        self.filled(Shape::Polygon(points), rgba, gradient, Some(hit), hit.point)
    }

    pub(super) fn edges(
        &mut self,
        point: ChartPoint,
        face: &[Space],
        pen: &super::ink::Pen,
    ) -> Result<()> {
        let depth = self.depth.ok_or_else(invalid)?;
        let points = face.iter().map(|&p| depth.project(p)).collect();
        let hit = ChartHit {
            series: point.series,
            point: Some(point.point),
        };
        self.stroke(points, true, pen, Some(hit), hit.point)
    }
}
