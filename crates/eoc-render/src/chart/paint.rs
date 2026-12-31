use super::{ChartHit, Point, Rect, RenderError, Result};
use std::f64::consts::{FRAC_PI_2, TAU};
use tiny_skia::{FillRule, LineJoin, Paint, PathBuilder, Pixmap, Stroke, StrokeDash, Transform};

#[derive(Debug)]
pub struct Mark {
    pub shape: Shape,
    pub rgba: [u8; 4],
    pub hit: Option<ChartHit>,
    /// The point that completes this mark, if it is not drawn from all points.
    pub step: Option<usize>,
}

#[derive(Debug)]
pub enum Shape {
    Box(Rect),
    Dot(Point, f64),
    Line(Point, Point, f64),
    Area([Point; 4]),
    Trend(Vec<Point>),
    Sector {
        center: Point,
        inner: f64,
        outer: f64,
        start: f64,
        end: f64,
    },
}

fn distance(at: Point, a: Point, b: Point) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let length = dx * dx + dy * dy;
    let t = if length > 0. {
        (((at.x - a.x) * dx + (at.y - a.y) * dy) / length).clamp(0., 1.)
    } else {
        0.
    };
    (at.x - a.x - t * dx).hypot(at.y - a.y - t * dy)
}

impl Shape {
    pub(super) fn contains(&self, at: Point) -> bool {
        match *self {
            Self::Box(bounds) => bounds.contains(at),
            Self::Dot(p, radius) => (at.x - p.x).hypot(at.y - p.y) <= radius,
            Self::Line(a, b, width) => distance(at, a, b) <= width * 0.5 + 1.,
            Self::Area(points) => {
                let mut inside = false;
                let mut a = points[3];
                for b in points {
                    if (a.y > at.y) != (b.y > at.y)
                        && at.x < a.x + (at.y - a.y) * (b.x - a.x) / (b.y - a.y)
                    {
                        inside = !inside;
                    }
                    a = b;
                }
                inside
            }
            Self::Trend(ref points) => points
                .windows(2)
                .any(|pair| distance(at, pair[0], pair[1]) < 2.),
            Self::Sector {
                center,
                inner,
                outer,
                start,
                end,
            } => {
                let dx = at.x - center.x;
                let dy = at.y - center.y;
                let angle = dx.atan2(-dy).rem_euclid(TAU);
                (inner..=outer).contains(&dx.hypot(dy)) && (start..end).contains(&angle)
            }
        }
    }
}

pub(super) fn color([r, g, b, a]: [u8; 4]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

pub(super) fn polar(center: Point, r: f64, angle: f64) -> Point {
    Point {
        x: center.x + r * angle.sin(),
        y: center.y - r * angle.cos(),
    }
}

/// Cubic segments of a chart arc in radians clockwise from the top.
pub fn arc_segments(
    center: Point,
    radius: f64,
    start: f64,
    end: f64,
) -> impl Iterator<Item = [Point; 4]> {
    let parts = ((end - start).abs() / FRAC_PI_2).ceil().max(1.) as usize;
    let step = (end - start) / parts as f64;
    let tangent = radius * 4. / 3. * (step * 0.25).tan();
    (0..parts).map(move |i| {
        let t = start + i as f64 * step;
        let u = t + step;
        let a = polar(center, radius, t);
        let b = polar(center, radius, u);
        [
            a,
            Point {
                x: a.x + tangent * t.cos(),
                y: a.y + tangent * t.sin(),
            },
            Point {
                x: b.x - tangent * u.cos(),
                y: b.y - tangent * u.sin(),
            },
            b,
        ]
    })
}

fn arc(p: &mut PathBuilder, center: Point, radius: f64, start: f64, end: f64) {
    for [_, a, b, c] in arc_segments(center, radius, start, end) {
        p.cubic_to(
            a.x as f32, a.y as f32, b.x as f32, b.y as f32, c.x as f32, c.y as f32,
        );
    }
}

impl Mark {
    pub(super) fn draw(&self, canvas: &mut Pixmap, scale: Transform) -> Result<()> {
        let paint = color(self.rgba);
        let mut p = PathBuilder::new();
        let mut stroke = None;
        match self.shape {
            Shape::Box(b) => {
                let bounds = tiny_skia::Rect::from_xywh(
                    b.left as f32,
                    b.top as f32,
                    (b.right - b.left) as f32,
                    (b.bottom - b.top) as f32,
                )
                .ok_or(RenderError::InvalidGeometry)?;
                canvas.fill_rect(bounds, &paint, scale, None);
                return Ok(());
            }
            Shape::Dot(center, radius) => {
                p.push_circle(center.x as f32, center.y as f32, radius as f32)
            }
            Shape::Line(a, b, width) => {
                p.move_to(a.x as f32, a.y as f32);
                p.line_to(b.x as f32, b.y as f32);
                stroke = Some(Stroke {
                    width: width as f32,
                    ..Stroke::default()
                });
            }
            Shape::Area([a, b, c, d]) => {
                p.move_to(a.x as f32, a.y as f32);
                for v in [b, c, d] {
                    p.line_to(v.x as f32, v.y as f32);
                }
                p.close();
            }
            Shape::Trend(ref points) => {
                let first = points.first().ok_or(RenderError::InvalidGeometry)?;
                p.move_to(first.x as f32, first.y as f32);
                for v in &points[1..] {
                    p.line_to(v.x as f32, v.y as f32);
                }
                stroke = Some(Stroke {
                    width: 2.,
                    line_join: LineJoin::Round,
                    dash: StrokeDash::new(vec![6., 3.5], 0.),
                    ..Stroke::default()
                });
            }
            Shape::Sector {
                center,
                inner,
                outer,
                start,
                end,
            } => {
                let a = polar(center, outer, start);
                p.move_to(a.x as f32, a.y as f32);
                arc(&mut p, center, outer, start, end);
                let b = polar(center, inner, end);
                p.line_to(b.x as f32, b.y as f32);
                if inner > 0. {
                    arc(&mut p, center, inner, end, start);
                }
                p.close();
            }
        }
        let path = p.finish().ok_or(RenderError::InvalidGeometry)?;
        if let Some(stroke) = stroke {
            canvas.stroke_path(&path, &paint, &stroke, scale, None);
        } else {
            canvas.fill_path(&path, &paint, FillRule::EvenOdd, scale, None);
        }
        Ok(())
    }
}
