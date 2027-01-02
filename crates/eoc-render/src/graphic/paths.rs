use super::picture_fill::FillPicture;
use super::scaling::Medium;
use super::{Point, Rect, RenderError, Result, Rotation, bounds, drawing, multiply};
use crate::{EMU_PER_LOGICAL_PX, MAX_EMU};
use eoc_model::{
    ColorStop, DrawingStyle, Fill, LineJoin, Model, ObjectId, PictureFill, Segment, Shape,
    SlideTransform, Stroke, VectorPath,
};
use eoc_text::Fonts;
use tiny_skia::{FillRule, Mask, Paint, Path, PathBuilder, Pixmap, Transform};

#[derive(Clone, Copy)]
pub(super) struct Scale {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Pixels before the object's top left corner.
    pub origin: [f64; 2],
}

impl Scale {
    pub(super) fn new(width: u32, height: u32, bounds: Rect) -> Self {
        let w = bounds.right - bounds.left;
        let h = bounds.bottom - bounds.top;
        Self {
            x: f64::from(width) / w,
            y: f64::from(height) / h,
            width: w,
            height: h,
            origin: [0.; 2],
        }
    }

    pub(super) fn at(self, origin: [f64; 2]) -> Self {
        Self { origin, ..self }
    }

    pub(super) fn center(&self) -> (f64, f64) {
        (
            self.origin[0] + self.width * self.x * 0.5,
            self.origin[1] + self.height * self.y * 0.5,
        )
    }

    fn xy(&self, [x, y]: [i64; 2]) -> Result<(f32, f32)> {
        if x.unsigned_abs() > MAX_EMU || y.unsigned_abs() > MAX_EMU {
            return Err(RenderError::InvalidGeometry);
        }
        Ok((
            (self.origin[0] + x as f64 * self.x) as f32,
            (self.origin[1] + y as f64 * self.y) as f32,
        ))
    }

    fn path(self, p: &VectorPath) -> Result<(Path, FillRule)> {
        let mut b = PathBuilder::new();
        for &segment in &p.segments {
            match segment {
                Segment::Move(at) => {
                    let (x, y) = self.xy(at)?;
                    b.move_to(x, y);
                }
                Segment::Line(at) => {
                    let (x, y) = self.xy(at)?;
                    b.line_to(x, y);
                }
                Segment::Quadratic(control, at) => {
                    let (cx, cy) = self.xy(control)?;
                    let (x, y) = self.xy(at)?;
                    b.quad_to(cx, cy, x, y);
                }
                Segment::Cubic(first, second, at) => {
                    let (x1, y1) = self.xy(first)?;
                    let (x2, y2) = self.xy(second)?;
                    let (x, y) = self.xy(at)?;
                    b.cubic_to(x1, y1, x2, y2, x, y);
                }
                Segment::Close => b.close(),
            }
        }
        let rule = if p.even_odd {
            FillRule::EvenOdd
        } else {
            FillRule::Winding
        };
        Ok((b.finish().ok_or(RenderError::InvalidGeometry)?, rule))
    }

    fn geometry(self, shape: &Shape) -> Result<(Path, FillRule)> {
        let rect = tiny_skia::Rect::from_xywh(
            self.origin[0] as f32,
            self.origin[1] as f32,
            (self.width * self.x) as f32,
            (self.height * self.y) as f32,
        )
        .ok_or(RenderError::InvalidGeometry)?;
        match shape {
            Shape::Path(p) => self.path(p),
            Shape::Ellipse => Ok((
                PathBuilder::from_oval(rect).ok_or(RenderError::InvalidGeometry)?,
                FillRule::Winding,
            )),
            _ => Ok((PathBuilder::from_rect(rect), FillRule::Winding)),
        }
    }
}

pub fn gradient_color(stops: &[ColorStop], amount: f64) -> Result<[u8; 4]> {
    if stops.is_empty() || !amount.is_finite() {
        return Err(RenderError::InvalidGeometry);
    }
    let at = amount * 100_000.;
    let next = stops.partition_point(|s| f64::from(s.offset) <= at);
    if next == 0 {
        return Ok(stops[0].rgba);
    }
    let a = stops[next - 1];
    let Some(b) = stops.get(next) else {
        return Ok(a.rgba);
    };
    let distance = b
        .offset
        .checked_sub(a.offset)
        .filter(|&d| d != 0)
        .ok_or(RenderError::InvalidGeometry)?;
    let fraction = (at - f64::from(a.offset)) / f64::from(distance);
    Ok(std::array::from_fn(|i| {
        (f64::from(a.rgba[i]) * (1. - fraction) + f64::from(b.rgba[i]) * fraction).round() as u8
    }))
}

pub(super) fn color([r, g, b, a]: [u8; 4]) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color_rgba8(r, g, b, a);
    paint
}

pub(super) fn fill(
    canvas: &mut Pixmap,
    shape: &Shape,
    fill: Option<&Fill>,
    scale: Scale,
    base: [u8; 4],
    on_slide: Option<SlideTransform>,
    (fonts, medium): (&Fonts, Medium),
) -> Result<()> {
    let (path, rule) = scale.geometry(shape)?;
    let Some(fill) = fill else {
        canvas.fill_path(&path, &color(base), rule, Transform::identity(), None);
        return Ok(());
    };
    if let Fill::Solid(rgba) = *fill {
        canvas.fill_path(&path, &color(rgba), rule, Transform::identity(), None);
        return Ok(());
    }
    let mut mask = Mask::new(canvas.width(), canvas.height()).ok_or(RenderError::ResourceLimit)?;
    mask.fill_path(&path, rule, true, Transform::identity());
    if let Fill::Picture(picture) = fill {
        let straight = !matches!(shape, Shape::Ellipse | Shape::Path(_));
        return pictured(
            canvas,
            &mask,
            picture,
            scale,
            on_slide,
            straight,
            (fonts, medium),
        );
    }
    let (vx, vy, mixed) = if let Fill::Linear { angle, stops } = fill {
        let (x, y) = Rotation::new(*angle).apply(1., 0., 0., 0.);
        (x, y, super::blended(stops))
    } else if let Fill::Center { stops, .. } = fill {
        (0., 0., super::blended(stops))
    } else {
        (0., 0., Default::default())
    };
    let center = super::CenterAxis::new(fill, [scale.width, scale.height]);
    let span = vx.abs() * scale.width + vy.abs() * scale.height;
    let width = canvas.width() as usize;
    let pixels = canvas.data_mut().as_chunks_mut::<4>().0;
    for (i, (out, &alpha)) in pixels.iter_mut().zip(mask.data()).enumerate() {
        if alpha == 0 {
            continue;
        }
        let x = ((i % width) as f64 + 0.5 - scale.origin[0]) / scale.x;
        let y = ((i / width) as f64 + 0.5 - scale.origin[1]) / scale.y;
        let [r, g, b, a] = match fill {
            Fill::Solid(rgba) => *rgba,
            Fill::Picture(_) => return Err(RenderError::InvalidGeometry),
            Fill::Linear { .. } => {
                let pos =
                    ((x - 0.5 * scale.width) * vx + (y - 0.5 * scale.height) * vy) / span + 0.5;
                gradient_color(&mixed, pos)?
            }
            Fill::Center { .. } => {
                let axis = center.ok_or(RenderError::InvalidGeometry)?;
                gradient_color(&mixed, axis.share([x, y]))?
            }
            Fill::Radial {
                center,
                radius_emu,
                stops,
            } => {
                let distance = (x - center[0] as f64).hypot(y - center[1] as f64);
                gradient_color(stops, distance / *radius_emu as f64)?
            }
            Fill::Pattern { .. } => super::pattern_color(fill, |[u, v]| {
                let at = [x + (u - 0.5) / scale.x, y + (v - 0.5) / scale.y];
                on_slide.map_or(at, |transform| transform.apply(at))
            })
            .ok_or(RenderError::InvalidGeometry)?,
        };
        let a = multiply(a, alpha);
        *out = [multiply(r, a), multiply(g, a), multiply(b, a), a];
    }
    Ok(())
}

fn pictured(
    canvas: &mut Pixmap,
    mask: &Mask,
    fill: &PictureFill,
    scale: Scale,
    on_slide: Option<SlideTransform>,
    rectangle: bool,
    (fonts, medium): (&Fonts, Medium),
) -> Result<()> {
    // The corner and size of the upright box around a turned shape.
    let around = on_slide.filter(|_| fill.upright).map(|transform| {
        let (w, h) = (scale.width, scale.height);
        let corners = [[0., 0.], [w, 0.], [w, h], [0., h]].map(|at| transform.apply(at));
        let edge = |axis: usize, start: f64, pick: fn(f64, f64) -> f64| {
            corners.iter().map(|at| at[axis]).fold(start, pick)
        };
        let low = [0, 1].map(|axis| edge(axis, f64::MAX, f64::min));
        let high = [0, 1].map(|axis| edge(axis, f64::MIN, f64::max));
        (transform, low, [high[0] - low[0], high[1] - low[1]])
    });
    let size = around.map_or([scale.width, scale.height], |(_, _, size)| size);
    let unit = [scale.x, scale.y];
    let area = [size[0] * unit[0], size[1] * unit[1]];
    let turned = around.is_some_and(|(transform, ..)| {
        let [[_, across], [down, _]] = transform.axes();
        across != 0. || down != 0.
    });
    let Some(picture) = FillPicture::new(fill, [area, unit], [!turned, rectangle], fonts, medium)?
    else {
        return Ok(());
    };
    let width = canvas.width() as usize;
    let pixels = canvas.data_mut().as_chunks_mut::<4>().0;
    for (i, (out, &coverage)) in pixels.iter_mut().zip(mask.data()).enumerate() {
        if coverage == 0 {
            continue;
        }
        let mut at = [
            (i % width) as f64 + 0.5 - scale.origin[0],
            (i / width) as f64 + 0.5 - scale.origin[1],
        ];
        if let Some((transform, low, _)) = around {
            let place = transform.apply([at[0] / unit[0], at[1] / unit[1]]);
            at = [0, 1].map(|axis| (place[axis] - low[axis]) * unit[axis]);
        }
        *out = picture.at(at).map(|channel| multiply(channel, coverage));
    }
    Ok(())
}

pub(super) fn outline(
    canvas: &mut Pixmap,
    shape: &Shape,
    scale: Scale,
    stroke: Stroke,
    join: LineJoin,
) -> Result<()> {
    let (path, _) = scale.geometry(shape)?;
    line(canvas, &path, scale, stroke, join)
}

pub(super) fn line_style(width: f32, join: LineJoin) -> tiny_skia::Stroke {
    let mut style = tiny_skia::Stroke {
        width,
        line_cap: tiny_skia::LineCap::Round,
        ..Default::default()
    };
    style.line_join = match join {
        LineJoin::Round => tiny_skia::LineJoin::Round,
        LineJoin::Bevel => tiny_skia::LineJoin::Bevel,
        LineJoin::Miter(limit) => {
            style.miter_limit = (limit as f32 / 100_000.).max(1.);
            tiny_skia::LineJoin::Miter
        }
    };
    style
}

fn line(
    canvas: &mut Pixmap,
    path: &Path,
    scale: Scale,
    stroke: Stroke,
    join: LineJoin,
) -> Result<()> {
    if stroke.width_emu > MAX_EMU {
        return Err(RenderError::InvalidGeometry);
    }
    let stroke_style = line_style(
        (stroke.width_emu as f64 * scale.x.min(scale.y)) as f32,
        join,
    );
    canvas.stroke_path(
        path,
        &color(stroke.rgba),
        &stroke_style,
        Transform::identity(),
        None,
    );
    Ok(())
}

pub(super) fn clip(canvas: &mut Pixmap, clip: &VectorPath, scale: Scale) -> Result<()> {
    let (path, rule) = scale.path(clip)?;
    let mut mask = Mask::new(canvas.width(), canvas.height()).ok_or(RenderError::ResourceLimit)?;
    mask.fill_path(&path, rule, true, Transform::identity());
    canvas.apply_mask(&mask);
    Ok(())
}

pub(super) struct Connector {
    pub bounds: Rect,
    start: Point,
    end: Point,
    stroke: Option<Stroke>,
}

fn endpoint(model: &Model, id: ObjectId, toward: Point) -> Result<Point> {
    let object = drawing(model, id)?;
    let rect = bounds(object)?;
    let center = rect.center();
    let rotation = Rotation::new(model.drawing_style(id)?.map_or(0, |style| style.angle));
    let (x, y) = rotation
        .inverse()
        .apply(toward.x - center.x, toward.y - center.y, 0., 0.);
    let dx = 2. * x.abs() / (rect.right - rect.left);
    let dy = 2. * y.abs() / (rect.bottom - rect.top);
    let t = if matches!(object.shape, Shape::Ellipse) {
        dx.hypot(dy)
    } else {
        dx.max(dy)
    };
    if t == 0. {
        return Err(RenderError::InvalidGeometry);
    }
    let (x, y) = rotation.apply(x / t, y / t, 0., 0.);
    Ok(Point {
        x: center.x + x,
        y: center.y + y,
    })
}

impl Connector {
    pub(super) fn new(
        model: &Model,
        id: ObjectId,
        [a, b]: [ObjectId; 2],
        style: &DrawingStyle,
        parent: Option<ObjectId>,
    ) -> Result<Self> {
        let (start, end) = if model.slide_of(id)?.is_some() {
            let mut points = model.connector_points(id)?;
            if let Some(owner) = parent {
                let transform = model.slide_geometry(owner)?;
                let size = |to: usize| {
                    let [a, b] = [0, to].map(|i| transform.corners_emu[i]);
                    (b[0] - a[0]).hypot(b[1] - a[1])
                };
                let (width, height) = (size(1), size(3));
                for point in &mut points {
                    let [x, y] = transform.local_fraction(*point)?;
                    *point = [x * width, y * height];
                }
            }
            let [start, end] = points.map(|[x, y]| Point { x, y });
            (start, end)
        } else {
            (
                endpoint(model, a, bounds(drawing(model, b)?)?.center())?,
                endpoint(model, b, bounds(drawing(model, a)?)?.center())?,
            )
        };
        let margin = style
            .stroke
            .map_or(EMU_PER_LOGICAL_PX as u64, |s| s.width_emu) as f64
            / 2.;
        let bounds = Rect {
            left: start.x.min(end.x) - margin,
            right: start.x.max(end.x) + margin,
            top: start.y.min(end.y) - margin,
            bottom: start.y.max(end.y) + margin,
        };
        bounds.validate()?;
        Ok(Self {
            start,
            end,
            bounds,
            stroke: style.stroke,
        })
    }

    pub(super) fn draw(&self, canvas: &mut Pixmap, scale: Scale, base: [u8; 4]) -> Result<()> {
        let point = |p: Point| {
            (
                ((p.x - self.bounds.left) * scale.x) as f32,
                ((p.y - self.bounds.top) * scale.y) as f32,
            )
        };
        let (x, y) = point(self.start);
        let (u, v) = point(self.end);
        let mut b = PathBuilder::new();
        b.move_to(x, y);
        b.line_to(u, v);
        let stroke = self.stroke.unwrap_or(Stroke {
            width_emu: EMU_PER_LOGICAL_PX as u64,
            rgba: base,
        });
        line(
            canvas,
            &b.finish().ok_or(RenderError::InvalidGeometry)?,
            scale,
            stroke,
            LineJoin::default(),
        )
    }
}
