use std::f32::consts::{FRAC_PI_2, TAU};

use tiny_skia::{Paint, Stroke, StrokeDash};

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Draw {
    Fill,
    Stroke,
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Poly {
    Polygon,
    Line,
    Bezier,
    LineTo,
    BezierTo,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Arc {
    Open,
    Chord,
    Pie,
}

pub(super) fn rect(a: Point, b: Point) -> Result<Rect> {
    Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
        .filter(|r| !r.is_empty())
        .ok_or(InvalidData)
}

fn paint([r, g, b]: Rgb) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    paint
}

fn rounded(r: Rect, diameter: Point) -> PathBuilder {
    let x = diameter.x.abs().min(r.width()) * 0.5;
    let y = diameter.y.abs().min(r.height()) * 0.5;
    let (l, t, b, right) = (r.left(), r.top(), r.bottom(), r.right());
    let (a, c) = (x * 0.44771525, y * 0.44771525);
    let mut p = PathBuilder::new();
    p.move_to(l + x, t);
    p.line_to(right - x, t);
    p.cubic_to(right - a, t, right, t + c, right, t + y);
    p.line_to(right, b - y);
    p.cubic_to(right, b - c, right - a, b, right - x, b);
    p.line_to(l + x, b);
    p.cubic_to(l + a, b, l, b - c, l, b - y);
    p.line_to(l, t + y);
    p.cubic_to(l, t + c, l + a, t, l + x, t);
    p.close();
    p
}

fn dash_pattern(pen: Pen, path: &Path) -> Result<StrokeDash> {
    let unit = pen.width.max(1.0);
    let length: f32 = path.points().windows(2).map(|p| p[0].distance(p[1])).sum();
    if length > unit * 65_536.0 {
        return Err(ResourceLimit);
    }
    let pattern: &[f32] = match pen.dash {
        1 => &[3.0, 1.0],
        2 | 8 => &[1.0, 1.0],
        3 => &[3.0, 1.0, 1.0, 1.0],
        4 => &[3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
        _ => return Err(Unsupported),
    };
    StrokeDash::new(pattern.iter().map(|n| n * unit).collect(), 0.0).ok_or(InvalidData)
}

impl Canvas {
    pub(super) fn reserve_area(
        &mut self,
        bounds: Rect,
        transform: Transform,
        margin: f32,
    ) -> Result<()> {
        let b = bounds.transform(transform).ok_or(InvalidData)?;
        if [b.left(), b.right(), b.top(), b.bottom(), margin]
            .iter()
            .any(|x| !x.is_finite() || x.abs() > MAX_COORDINATE)
        {
            return Err(ResourceLimit);
        }
        let w = (b.width() + 2.0 * margin)
            .ceil()
            .min(self.pixels.width() as f32);
        let h = (b.height() + 2.0 * margin)
            .ceil()
            .min(self.pixels.height() as f32);
        self.work(w as u64 * h as u64)
    }

    fn render(&mut self, path: Path, draw: Draw) -> Result<()> {
        let t = self.state.map.transform()?;
        let pen = self.state.pen.filter(|_| draw != Draw::Fill);
        let (sx, sy) = t.get_scale();
        let margin = pen.map_or(1.0, |p| 1.0 + p.width * sx.max(sy));
        self.reserve_area(path.bounds(), t, margin)?;
        let s = &self.state;
        let clip = s.clip.as_deref();
        if draw != Draw::Stroke
            && let Some(color) = s.brush
        {
            self.pixels
                .fill_path(&path, &paint(color), s.fill_rule, t, clip);
        }
        if let Some(pen) = pen {
            let (path, transform, width) = if pen.width == 0.0 {
                let device = path.transform(t).ok_or(InvalidData)?;
                (device, Transform::from_translate(0.5, 0.5), 1.0)
            } else {
                (path, t, pen.width)
            };
            let mut stroke = Stroke {
                width,
                miter_limit: s.miter,
                line_cap: pen.cap,
                line_join: pen.join,
                dash: None,
            };
            if pen.dash != 0 {
                if s.opaque {
                    self.pixels
                        .stroke_path(&path, &paint(s.background), &stroke, transform, clip);
                }
                stroke.dash = Some(dash_pattern(pen, &path)?);
                stroke.line_cap = LineCap::Butt;
            }
            self.pixels
                .stroke_path(&path, &paint(pen.color), &stroke, transform, clip);
        }
        Ok(())
    }

    pub(super) fn draw(&mut self, path: Path, draw: Draw) -> Result<()> {
        if let Some(builder) = &mut self.path {
            support(self.path_transform == self.state.map.transform()?)?;
            builder.push_path(&path);
            Ok(())
        } else {
            self.render(path, draw)
        }
    }

    pub(super) fn round_rect(&mut self, r: Rect, diameter: Point) -> Result<()> {
        self.draw(
            rounded(r, diameter).finish().ok_or(InvalidData)?,
            Draw::Both,
        )
    }

    pub(super) fn arc(&mut self, r: Rect, start: Point, end: Point, shape: Arc) -> Result<()> {
        let radii = Point::from_xy(r.width() * 0.5, r.height() * 0.5);
        let center = Point::from_xy(r.left() + radii.x, r.top() + radii.y);
        let angle = |p: Point| ((p.y - center.y) / radii.y).atan2((p.x - center.x) / radii.x);
        let mut a = angle(start);
        let sign = if self.state.clockwise { 1.0 } else { -1.0 };
        let mut sweep = (sign * (angle(end) - a)).rem_euclid(TAU);
        if sweep == 0.0 {
            sweep = TAU;
        }
        let count = (sweep / FRAC_PI_2).ceil() as usize;
        let step = sign * sweep / count as f32;
        let k = (step * 0.25).tan() * 4.0 / 3.0;
        let point = |theta: f32, tangent: f32| {
            let (sin, cos) = theta.sin_cos();
            center
                + Point::from_xy(
                    radii.x * (cos - tangent * sin),
                    radii.y * (sin + tangent * cos),
                )
        };
        let mut builder = PathBuilder::new();
        let p = point(a, 0.0);
        builder.move_to(p.x, p.y);
        for _ in 0..count {
            let first = point(a, k);
            a += step;
            let second = point(a, -k);
            let p = point(a, 0.0);
            builder.cubic_to(first.x, first.y, second.x, second.y, p.x, p.y);
        }
        if shape == Arc::Pie {
            builder.line_to(center.x, center.y);
        }
        let draw = if shape == Arc::Open {
            Draw::Stroke
        } else {
            builder.close();
            Draw::Both
        };
        self.draw(builder.finish().ok_or(InvalidData)?, draw)
    }

    pub(super) fn pixel(&mut self, mut point: Point, rgb: Rgb) -> Result<()> {
        support(self.path.is_none())?;
        self.state.map.transform()?.map_point(&mut point);
        let r = Rect::from_xywh(point.x.round(), point.y.round(), 1.0, 1.0).ok_or(InvalidData)?;
        self.pixels.fill_rect(
            r,
            &paint(rgb),
            Transform::identity(),
            self.state.clip.as_deref(),
        );
        Ok(())
    }

    pub(super) fn move_to(&mut self, p: Point) -> Result<()> {
        self.state.current = p;
        if let Some(path) = &mut self.path {
            support(self.path_transform == self.state.map.transform()?)?;
            path.move_to(p.x, p.y);
        }
        Ok(())
    }

    pub(super) fn poly(&mut self, kind: Poly, points: Record<'_>, short: bool) -> Result<()> {
        let step = if short { 4 } else { 8 };
        let count = points.len() / step;
        self.points(count)?;
        let connected = matches!(kind, Poly::LineTo | Poly::BezierTo);
        let cubic = matches!(kind, Poly::Bezier | Poly::BezierTo);
        let start = usize::from(!connected);
        require(count > start && points.len().is_multiple_of(step))?;
        require(!cubic || (count - start).is_multiple_of(3))?;
        let at = |i| {
            if short {
                points.point16(i * step)
            } else {
                points.point(i * step)
            }
        };
        let recording = self.path.is_some();
        if recording {
            support(self.path_transform == self.state.map.transform()?)?;
        }
        let mut builder = self.path.take().unwrap_or_default();
        let first = if connected {
            self.state.current
        } else {
            at(0)?
        };
        if !connected || builder.last_point() != Some(first) {
            builder.move_to(first.x, first.y);
        }
        if cubic {
            for i in (start..count).step_by(3) {
                let (a, b, p) = (at(i)?, at(i + 1)?, at(i + 2)?);
                builder.cubic_to(a.x, a.y, b.x, b.y, p.x, p.y);
            }
        } else {
            for i in start..count {
                let p = at(i)?;
                builder.line_to(p.x, p.y);
            }
        }
        if connected {
            self.state.current = at(count - 1)?;
        }
        let draw = if kind == Poly::Polygon {
            builder.close();
            Draw::Both
        } else {
            Draw::Stroke
        };
        if recording {
            self.path = Some(builder);
            Ok(())
        } else {
            self.render(builder.finish().ok_or(InvalidData)?, draw)
        }
    }

    pub(super) fn multi_poly(
        &mut self,
        mut points: Record<'_>,
        short: bool,
        counts: impl Iterator<Item = Result<usize>>,
        close: bool,
    ) -> Result<()> {
        let recording = self.path.is_some();
        if !recording {
            self.begin_path()?;
        }
        for count in counts {
            let len = count?
                .checked_mul(if short { 4 } else { 8 })
                .ok_or(InvalidData)?;
            let kind = if close { Poly::Polygon } else { Poly::Line };
            self.poly(kind, points.slice(0, len)?, short)?;
            points = points.tail(len)?;
        }
        points.exact(0)?;
        if !recording {
            self.end_path()?;
            self.paint_path(if close { Draw::Both } else { Draw::Stroke })?;
        }
        Ok(())
    }

    pub(super) fn begin_path(&mut self) -> Result<()> {
        require(self.path.is_none())?;
        self.path_transform = self.state.map.transform()?;
        self.path = Some(PathBuilder::new());
        self.ready = None;
        Ok(())
    }

    pub(super) fn close_figure(&mut self) -> Result<()> {
        let p = self.path.as_mut().ok_or(InvalidData)?;
        require(!p.is_empty())?;
        p.close();
        Ok(())
    }

    pub(super) fn end_path(&mut self) -> Result<()> {
        let builder = self.path.take().ok_or(InvalidData)?;
        self.ready = Some(builder.finish().ok_or(InvalidData)?);
        Ok(())
    }

    pub(super) fn paint_path(&mut self, draw: Draw) -> Result<()> {
        let path = self.ready.take().ok_or(InvalidData)?;
        support(self.path_transform == self.state.map.transform()?)?;
        self.render(path, draw)
    }

    pub(super) fn clip(&mut self, path: Path, transform: Transform, mode: u32) -> Result<()> {
        support(matches!(mode, 1 | 4 | 5))?;
        self.reserve_area(path.bounds(), transform, 1.0)?;
        let (w, h) = (self.pixels.width(), self.pixels.height());
        let bytes = pixel_bytes(w, h)? / 4;
        self.mask_bytes_left = self
            .mask_bytes_left
            .checked_sub(bytes)
            .ok_or(ResourceLimit)?;
        let mut mask = Mask::new(w, h).ok_or(ResourceLimit)?;
        mask.fill_path(&path, self.state.fill_rule, false, transform);
        if mode == 4 {
            mask.invert();
        }
        if mode != 5
            && let Some(previous) = &self.state.clip
        {
            for (a, b) in mask.data_mut().iter_mut().zip(previous.data()) {
                *a &= *b;
            }
        }
        self.state.clip = Some(Rc::new(mask));
        Ok(())
    }
}
