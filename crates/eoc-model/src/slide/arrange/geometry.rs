use super::*;

pub(super) type Point = [f64; 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlideRect {
    pub left_emu: i64,
    pub top_emu: i64,
    pub width_emu: u64,
    pub height_emu: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlideGeometry {
    // Top left, top right, bottom right and bottom left in the object's own direction.
    pub corners_emu: [Point; 4],
    /// The same order for a text box, in reading direction even when the shape is mirrored.
    pub text_corners_emu: Option<[Point; 4]>,
    /// The whole source picture, of which `corners_emu` is the part left by the crop.
    pub picture_corners_emu: Option<[Point; 4]>,
    pub bounds: SlideRect,
    /// Painted area with strokes, shadows and members that reach outside their group.
    pub visible_bounds: Option<SlideRect>,
    pub shadow_bounds: Option<SlideRect>,
}

impl From<&Drawing> for SlideRect {
    fn from(drawing: &Drawing) -> Self {
        Self {
            left_emu: drawing.left_emu,
            top_emu: drawing.top_emu,
            width_emu: drawing.width_emu,
            height_emu: drawing.height_emu,
        }
    }
}

pub(super) fn emu(v: f64) -> Result<i64> {
    if v.abs() <= LIMIT as f64 {
        Ok(v.round() as i64)
    } else {
        Err(ModelError::InvalidLocation)
    }
}

pub(super) fn turn(angle: i32) -> (f64, f64) {
    const QUARTER: i32 = 90 * 60_000;
    match angle.rem_euclid(4 * QUARTER) {
        0 => (0., 1.),
        QUARTER => (1., 0.),
        a if a == 2 * QUARTER => (0., -1.),
        a if a == 3 * QUARTER => (-1., 0.),
        other => (f64::from(other) / 60_000.).to_radians().sin_cos(),
    }
}

impl SlideRect {
    pub fn validate(self) -> Result<()> {
        for (p, extent) in [
            (self.left_emu, self.width_emu),
            (self.top_emu, self.height_emu),
        ] {
            if extent == 0 || p < -LIMIT || p.checked_add_unsigned(extent).is_none_or(|v| v > LIMIT)
            {
                return Err(ModelError::InvalidLocation);
            }
        }
        Ok(())
    }

    pub(super) fn drawing(self, shape: Shape) -> Drawing {
        Drawing {
            left_emu: self.left_emu,
            top_emu: self.top_emu,
            width_emu: self.width_emu,
            height_emu: self.height_emu,
            shape,
        }
    }

    /// A new size that keeps the object's own top left corner in place on the slide.
    pub fn resized(self, style: &DrawingStyle, width_emu: u64, height_emu: u64) -> Result<Self> {
        let frame = Frame::new(self, Some(style))?;
        let corner = frame.at([-0.5, -0.5]);
        let sx = width_emu as f64 / self.width_emu as f64;
        let sy = height_emu as f64 / self.height_emu as f64;
        let center = apply(corner, frame.x, frame.y, [sx / 2., sy / 2.]);
        let rect = Self {
            left_emu: emu(center[0] - width_emu as f64 / 2.)?,
            top_emu: emu(center[1] - height_emu as f64 / 2.)?,
            width_emu,
            height_emu,
        };
        rect.validate()?;
        Ok(rect)
    }

    pub(super) fn center(self) -> Point {
        [
            self.left_emu as f64 + self.width_emu as f64 * 0.5,
            self.top_emu as f64 + self.height_emu as f64 * 0.5,
        ]
    }

    pub(super) fn edges(self, axis: SlideAxis) -> [i64; 2] {
        match axis {
            SlideAxis::Horizontal => [self.left_emu, self.left_emu + self.width_emu as i64],
            SlideAxis::Vertical => [self.top_emu, self.top_emu + self.height_emu as i64],
        }
    }

    pub(super) fn union(self, other: Self) -> Self {
        let mut result = self;
        for axis in [SlideAxis::Horizontal, SlideAxis::Vertical] {
            let [a, b] = self.edges(axis);
            let [c, d] = other.edges(axis);
            let first = a.min(c);
            let size = (b.max(d) - first) as u64;
            match axis {
                SlideAxis::Horizontal => {
                    result.left_emu = first;
                    result.width_emu = size;
                }
                SlideAxis::Vertical => {
                    result.top_emu = first;
                    result.height_emu = size;
                }
            }
        }
        result
    }

    fn grown(self, by: f64) -> Result<Self> {
        let [l, r] = self.edges(SlideAxis::Horizontal).map(|v| v as f64);
        let [t, b] = self.edges(SlideAxis::Vertical).map(|v| v as f64);
        Self::around(&[[l - by, t - by], [r + by, b + by]])
    }

    /// Adds the mirror picture of this area below the lower edge of `body`.
    fn reflected(self, effect: Reflection, body: Self) -> Result<Self> {
        let [l, r] = self.edges(SlideAxis::Horizontal).map(|v| v as f64);
        let [t, b] = self.edges(SlideAxis::Vertical).map(|v| v as f64);
        let low = body.edges(SlideAxis::Vertical)[1] as f64;
        let start = low + effect.distance_emu as f64;
        let [near, far] =
            [b, t].map(|y| (low + start - y).clamp(start, start + body.height_emu as f64));
        let picture = Self::around(&[[l, near], [r, far]])?;
        Ok(self.union(picture.grown(effect.blur_emu as f64)?))
    }

    pub(super) fn around(points: &[Point]) -> Result<Self> {
        let extent = |axis: usize| -> Result<(i64, u64)> {
            let (mut min, mut max) = (LIMIT, -LIMIT);
            for p in points {
                // Rounding noise from composed transforms must not add a whole EMU.
                let whole = p[axis].round();
                let at = if (p[axis] - whole).abs() < 1e-6 {
                    whole
                } else {
                    p[axis]
                };
                min = min.min(emu(at.floor())?);
                max = max.max(emu(at.ceil())?);
            }
            if min > max {
                return Err(ModelError::InvalidLocation);
            }
            Ok((min, (max - min).max(1) as u64))
        };
        let (left_emu, width_emu) = extent(0)?;
        let (top_emu, height_emu) = extent(1)?;
        let rect = Self {
            left_emu,
            top_emu,
            width_emu,
            height_emu,
        };
        rect.validate()?;
        Ok(rect)
    }
}

// A transformed unit square. Keep the full linear map until the last group is applied.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    center: Point,
    pub(super) x: Point,
    pub(super) y: Point,
}

pub(super) fn apply(center: Point, x: Point, y: Point, at: Point) -> Point {
    [
        center[0] + x[0] * at[0] + y[0] * at[1],
        center[1] + x[1] * at[0] + y[1] * at[1],
    ]
}

pub(super) fn inverse(x: Point, y: Point, p: Point) -> Result<Point> {
    let det = x[0] * y[1] - y[0] * x[1];
    if !det.is_finite() || det == 0. {
        return Err(ModelError::InvalidLocation);
    }
    Ok([
        (p[0] * y[1] - p[1] * y[0]) / det,
        (p[1] * x[0] - p[0] * x[1]) / det,
    ])
}

impl Frame {
    fn new(rect: SlideRect, style: Option<&DrawingStyle>) -> Result<Self> {
        rect.validate()?;
        let (sin, cos) = turn(style.map_or(0, |s| s.angle));
        let width = rect.width_emu as f64
            * if style.is_some_and(|s| s.flip_x) {
                -1.
            } else {
                1.
            };
        let height = rect.height_emu as f64
            * if style.is_some_and(|s| s.flip_y) {
                -1.
            } else {
                1.
            };
        Ok(Self {
            center: rect.center(),
            x: [cos * width, sin * width],
            y: [-sin * height, cos * height],
        })
    }

    // PowerPoint 16.0.20625, measured at 24 angles and in nested groups: nothing is ever skewed. A
    // member takes the two factors of its group along its own axes, or along swapped ones when it is
    // turned by 45 to under 135 or 225 to under 315 degrees.
    fn inside(self, space: SlideRect, outer: Self) -> Self {
        let center = space.center();
        let x = outer.x.map(|v| v / space.width_emu as f64);
        let y = outer.y.map(|v| v / space.height_emu as f64);
        let offset = [self.center[0] - center[0], self.center[1] - center[1]];
        let angle = self.x[1].atan2(self.x[0]).to_degrees() * 60_000.;
        let angle = (angle.round() as i64).rem_euclid(180 * 60_000);
        let mut factors = [x, y].map(|v| v[0].hypot(v[1]));
        let directions = [x, y].map(|v| {
            let length = v[0].hypot(v[1]);
            v.map(|part| part / length)
        });
        if (45 * 60_000..135 * 60_000).contains(&angle) {
            factors.swap(0, 1);
        }
        let axis = |own: Point, factor: f64| {
            apply([0., 0.], directions[0], directions[1], own).map(|v| v * factor)
        };
        // Equal factors need no second rounding.
        let even = (factors[0] - factors[1]).abs() <= 1e-12 * factors[0].max(factors[1]);
        let [along, across] = if even {
            [self.x, self.y].map(|own| apply([0., 0.], x, y, own))
        } else {
            [axis(self.x, factors[0]), axis(self.y, factors[1])]
        };
        Self {
            center: apply(outer.center, x, y, offset),
            x: along,
            y: across,
        }
    }

    /// A position in halves of the size around the center.
    pub(super) fn at(self, ratio: Point) -> Point {
        apply(self.center, self.x, self.y, ratio)
    }

    fn corners(self) -> [Point; 4] {
        [[-0.5, -0.5], [0.5, -0.5], [0.5, 0.5], [-0.5, 0.5]].map(|ratio| self.at(ratio))
    }

    // Text reads left to right however the shape is flipped, and a vertical flip turns it over.
    fn text(self) -> Self {
        let mirrored = self.x[0] * self.y[1] < self.x[1] * self.y[0];
        Self {
            x: self.x.map(|v| if mirrored { -v } else { v }),
            ..self
        }
    }

    fn uncropped(self, crop: Crop) -> [Point; 4] {
        let axis = |start: u32, end: u32| {
            let kept = f64::from(Crop::SCALE - start - end);
            [-0.5 - f64::from(start) / kept, 0.5 + f64::from(end) / kept]
        };
        let [l, r] = axis(crop.left(), crop.right());
        let [t, b] = axis(crop.top(), crop.bottom());
        [[l, t], [r, t], [r, b], [l, b]].map(|ratio| self.at(ratio))
    }

    // Slide bounds of a left, top, right and bottom area in the object's own coordinates.
    pub(super) fn cover(self, rect: SlideRect, [l, t, r, b]: [f64; 4]) -> Result<SlideRect> {
        let size = [rect.width_emu as f64, rect.height_emu as f64];
        SlideRect::around(
            &[[l, t], [r, t], [r, b], [l, b]]
                .map(|[x, y]| self.at([x / size[0] - 0.5, y / size[1] - 0.5])),
        )
    }

    fn endpoint(self, other: Point, ellipse: bool) -> Result<Point> {
        let delta = [other[0] - self.center[0], other[1] - self.center[1]];
        let [dx, dy] = inverse(self.x, self.y, delta)?;
        let length = if ellipse {
            dx.hypot(dy)
        } else {
            dx.abs().max(dy.abs())
        };
        if !length.is_finite() || length == 0. {
            return Err(ModelError::InvalidLocation);
        }
        Ok(apply(
            self.center,
            self.x,
            self.y,
            [dx / (2. * length), dy / (2. * length)],
        ))
    }
}

impl SlideGeometry {
    pub fn local_fraction(&self, point_emu: [f64; 2]) -> Result<[f64; 2]> {
        let [origin, right, _, bottom] = self.corners_emu;
        let delta = |p: Point| [p[0] - origin[0], p[1] - origin[1]];
        let point = inverse(delta(right), delta(bottom), delta(point_emu))?;
        if !point.into_iter().all(f64::is_finite) {
            return Err(ModelError::InvalidLocation);
        }
        Ok(point)
    }
}

impl Model {
    pub(super) fn local_rect(&self, id: ObjectId) -> Result<SlideRect> {
        match self.object(id)? {
            Object::Table(_) | Object::Chart(_) => {
                self.slide_frame(id)?.ok_or(ModelError::InvalidLocation)
            }
            _ => {
                let drawing = self.slide_drawing(id)?;
                let mut rect = SlideRect::from(drawing);
                // Files store a level or upright connector without a height or width.
                if matches!(drawing.shape, Shape::Connector { .. }) {
                    rect.width_emu = rect.width_emu.max(1);
                    rect.height_emu = rect.height_emu.max(1);
                }
                Ok(rect)
            }
        }
    }

    fn local_frame(&self, id: ObjectId) -> Result<Frame> {
        Frame::new(self.local_rect(id)?, self.drawing_style(id)?)
    }

    pub fn group_space(&self, id: ObjectId) -> Result<SlideRect> {
        if let Some(space) = self.slide_object_settings(id)?.child_space {
            return Ok(space);
        }
        let Shape::Group(members) = &self.slide_drawing(id)?.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let mut bounds: Option<SlideRect> = None;
        for &member in members {
            let rect = SlideRect::around(&self.local_frame(member)?.corners())?;
            bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
        }
        bounds.ok_or(ModelError::InvalidLocation)
    }

    pub(super) fn world_frame(&self, id: ObjectId) -> Result<(Frame, bool, [bool; 2])> {
        let mut owners = Vec::new();
        let mut current = id;
        let mut visible = true;
        let mut flips = [false; 2];
        loop {
            let style = self.drawing_style(current)?;
            visible &= self.slide_object_visible(current)? && style.is_none_or(|s| s.opacity > 0);
            if current != id
                && let Some(style) = style
            {
                flips[0] ^= style.flip_x;
                flips[1] ^= style.flip_y;
            }
            let Some(owner) = self.group_parent(current)? else {
                break;
            };
            owners.push(owner);
            current = owner;
        }
        // The factors of an inner group are those it has on the slide.
        let mut frame = self.local_frame(current)?;
        while let Some(owner) = owners.pop() {
            let member = owners.last().copied().unwrap_or(id);
            let space = self.group_space(owner)?;
            frame = self.local_frame(member)?.inside(space, frame);
        }
        Ok((frame, visible, flips))
    }

    // A connector follows its end points and ignores the frame and turn it was stored with.
    pub(super) fn placed(&self, id: ObjectId) -> Result<(Frame, SlideRect, bool)> {
        let (frame, visible, _) = self.world_frame(id)?;
        if matches!(
            self.object(id)?,
            Object::Drawing(Drawing {
                shape: Shape::Connector { .. },
                ..
            })
        ) {
            let bounds = SlideRect::around(&self.connector_points(id)?)?;
            return Ok((Frame::new(bounds, None)?, bounds, visible));
        }
        Ok((frame, self.local_rect(id)?, visible))
    }

    pub fn slide_geometry(&self, id: ObjectId) -> Result<SlideGeometry> {
        let (frame, rect, visible) = self.placed(id)?;
        let shape = match self.object(id)? {
            Object::Drawing(drawing) => Some(&drawing.shape),
            _ => None,
        };
        let style = self.drawing_style(id)?;
        let effects = style
            .filter(|_| visible)
            .map_or(Effects::default(), |s| s.effects);
        let glow = (effects.glow).map_or(0., |glow| glow.radius_emu as f64);
        let shadow_bounds = style
            .and_then(|s| s.shadow)
            .filter(|s| visible && s.rgba[3] > 0)
            .map(|s| {
                let turn = outline::SlideTransform::new(frame, rect);
                let zoom = turn.zoom();
                let [l, t, r, b] =
                    outline::painted(shape.unwrap_or(&Shape::Rectangle), style, rect, zoom);
                let [wide, high] = zoom.map(|zoom| glow / zoom);
                let [l, t, r, b] = [l - wide, t - high, r + wide, b + high];
                let corners = [[l, t], [r, t], [r, b], [l, b]];
                let [xx, xy, yx, yy, x, y] = s
                    .place(&corners, turn.axes())
                    .ok_or(ModelError::InvalidLocation)?;
                let cast = corners.map(|[u, v]| [xx * u + xy * v + x, yx * u + yy * v + y]);
                let reach = |axis: usize| {
                    let (low, high) = cast.iter().fold((f64::MAX, f64::MIN), |(low, high), at| {
                        (low.min(at[axis]), high.max(at[axis]))
                    });
                    let blur = s.blur_emu as f64 / zoom[axis];
                    [low - blur, high + blur]
                };
                let [[l, r], [t, b]] = [reach(0), reach(1)];
                frame.cover(rect, [l, t, r, b])
            })
            .transpose()?;
        let corners_emu = frame.corners();
        let bounds = SlideRect::around(&corners_emu)?;
        let visible_bounds = (self.ink_bounds(id)?)
            .map(|ink| {
                let ink = ink.grown(glow)?;
                let ink = shadow_bounds.map_or(ink, |shadow| shadow.union(ink));
                match effects.reflection {
                    Some(reflection) => ink.reflected(reflection, bounds),
                    None => Ok(ink),
                }
            })
            .transpose()?;
        Ok(SlideGeometry {
            corners_emu,
            text_corners_emu: matches!(shape, Some(Shape::TextBox(_)))
                .then(|| frame.text().corners()),
            picture_corners_emu: match shape {
                Some(Shape::Picture(picture)) => Some(frame.uncropped(picture.crop)),
                _ => None,
            },
            bounds,
            visible_bounds,
            shadow_bounds,
        })
    }

    pub fn connector_points(&self, id: ObjectId) -> Result<[[f64; 2]; 2]> {
        let Shape::Connector { start, end } = self.slide_drawing(id)?.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let sites = self.slide_object_settings(id)?.connection;
        self.connection(Some(id), start, end, sites)
            .map(|(_, points)| points)
    }

    pub(super) fn connection(
        &self,
        line: Option<ObjectId>,
        start: ObjectId,
        end: ObjectId,
        sites: [Option<ConnectionSite>; 2],
    ) -> Result<(SlideId, [Point; 2])> {
        let slide = self.slide_of(start)?.ok_or(ModelError::InvalidLocation)?;
        if start == end || self.slide_of(end)? != Some(slide) {
            return Err(ModelError::InvalidLocation);
        }
        if let Some(id) = line {
            if self.slide_of(id)? != Some(slide) {
                return Err(ModelError::InvalidLocation);
            }
            let mut work = vec![start, end];
            let mut seen = BTreeSet::new();
            while let Some(next) = work.pop() {
                if next == id {
                    return Err(ModelError::SelfReference(id));
                }
                if seen.insert(next) {
                    work.extend(self.object(next)?.relations().map(|link| link.target()));
                }
            }
        }
        let endpoint = |id| {
            let shape = &self.slide_drawing(id)?.shape;
            if matches!(shape, Shape::Connector { .. }) {
                return Err(ModelError::InvalidLocation);
            }
            Ok((self.world_frame(id)?.0, matches!(shape, Shape::Ellipse)))
        };
        let (a, first_ellipse) = endpoint(start)?;
        let (b, second_ellipse) = endpoint(end)?;
        let points = [
            match self.attached_point(start, sites[0])? {
                Some(point) => point,
                None => a.endpoint(b.center, first_ellipse)?,
            },
            match self.attached_point(end, sites[1])? {
                Some(point) => point,
                None => b.endpoint(a.center, second_ellipse)?,
            },
        ];
        SlideRect::around(&points)?;
        Ok((slide, points))
    }

    pub(super) fn detached(
        &self,
        group: ObjectId,
        space: SlideRect,
        child: ObjectId,
    ) -> Result<(Drawing, DrawingStyle)> {
        let outer = self.local_frame(group)?;
        let frame = self.local_frame(child)?.inside(space, outer);
        let flips = self
            .drawing_style(group)?
            .map_or([false; 2], |s| [s.flip_x, s.flip_y]);
        self.project_frame(child, frame, flips)
    }

    pub fn project_drawing(&self, id: ObjectId) -> Result<(Drawing, DrawingStyle)> {
        if self.group_parent(id)?.is_none() {
            return Ok((
                self.slide_drawing(id)?.clone(),
                self.drawing_style(id)?.cloned().unwrap_or_default(),
            ));
        }
        let (frame, _, flips) = self.world_frame(id)?;
        self.project_frame(id, frame, flips)
    }

    /// A member as its group shows it, in a level space that begins at the corner of the group and
    /// is as large as the group is on the slide.
    pub fn member_drawing(&self, id: ObjectId) -> Result<(Drawing, DrawingStyle)> {
        let owner = self.group_parent(id)?.ok_or(ModelError::InvalidLocation)?;
        let (outer, ..) = self.world_frame(owner)?;
        let [width, height] = [outer.x, outer.y].map(|v| v[0].hypot(v[1]));
        let level = Frame {
            center: [width / 2., height / 2.],
            x: [width, 0.],
            y: [0., height],
        };
        let frame = self
            .local_frame(id)?
            .inside(self.group_space(owner)?, level);
        self.project_frame(id, frame, [false; 2])
    }

    fn project_frame(
        &self,
        child: ObjectId,
        frame: Frame,
        flips: [bool; 2],
    ) -> Result<(Drawing, DrawingStyle)> {
        let mut drawing = self.slide_drawing(child)?.clone();
        let mut style = self.drawing_style(child)?.cloned().unwrap_or_default();
        let width = frame.x[0].hypot(frame.x[1]);
        let height = frame.y[0].hypot(frame.y[1]);
        let dot = frame.x[0] * frame.y[0] + frame.x[1] * frame.y[1];
        if dot.abs() > width * height * 1e-12 || width.round() < 1. || height.round() < 1. {
            return Err(ModelError::InvalidLocation);
        }
        style.flip_x ^= flips[0];
        style.flip_y ^= flips[1];
        let sign = if style.flip_x { -1. } else { 1. };
        let angle = (sign * frame.x[1]).atan2(sign * frame.x[0]).to_degrees() * 60_000.;
        let angle = angle.round() as i32;
        if style.angle.rem_euclid(360 * 60_000) != angle.rem_euclid(360 * 60_000) {
            style.angle = angle;
        }
        let old = SlideRect::from(&drawing);
        drawing.width_emu = width.round() as u64;
        drawing.height_emu = height.round() as u64;
        drawing.left_emu = emu(frame.center[0] - drawing.width_emu as f64 * 0.5)?;
        drawing.top_emu = emu(frame.center[1] - drawing.height_emu as f64 * 0.5)?;
        SlideRect::from(&drawing).validate()?;
        // A group leaves the width of lines and the place of shadows as they are.
        scale_local(&mut drawing, &mut style, old, false)?;
        let size = [
            drawing.width_emu as f64 / old.width_emu as f64,
            drawing.height_emu as f64 / old.height_emu as f64,
        ];
        scale_fill(&mut style, size)?;
        Ok((drawing, style))
    }
}

pub(super) fn scale_local(
    drawing: &mut Drawing,
    style: &mut DrawingStyle,
    old: SlideRect,
    effects: bool,
) -> Result<()> {
    old.validate()?;
    let sx = drawing.width_emu as f64 / old.width_emu as f64;
    let sy = drawing.height_emu as f64 / old.height_emu as f64;
    scale_local_by(drawing, style, sx, sy, effects)
}

pub(in crate::slide) fn scale_local_by(
    drawing: &mut Drawing,
    style: &mut DrawingStyle,
    sx: f64,
    sy: f64,
    effects: bool,
) -> Result<()> {
    use crate::{Segment, VectorPath};

    if sx == 1. && sy == 1. {
        return Ok(());
    }
    let point = |p: &mut [i64; 2]| -> Result<()> {
        *p = [emu(p[0] as f64 * sx)?, emu(p[1] as f64 * sy)?];
        Ok(())
    };
    let path = |path: &mut VectorPath| -> Result<()> {
        for segment in &mut path.segments {
            match segment {
                Segment::Move(a) | Segment::Line(a) => point(a)?,
                Segment::Quadratic(a, b) => {
                    point(a)?;
                    point(b)?;
                }
                Segment::Cubic(a, b, c) => {
                    point(a)?;
                    point(b)?;
                    point(c)?;
                }
                Segment::Close => {}
            }
        }
        Ok(())
    };
    if let Shape::Path(p) = &mut drawing.shape {
        path(p)?;
    }
    if let Some(clip) = &mut style.clip {
        path(clip)?;
    }
    if !effects {
        return Ok(());
    }
    let scale = |v: u64| {
        if v == 0 {
            return Ok(0);
        }
        if (sx - sy).abs() > 1e-12 * sx.max(sy) {
            return Err(ModelError::InvalidLocation);
        }
        let scaled = emu(v as f64 * sx)? as u64;
        (scaled != 0)
            .then_some(scaled)
            .ok_or(ModelError::InvalidLocation)
    };
    if let Some(shadow) = &mut style.shadow {
        point(&mut shadow.offset_emu)?;
        shadow.blur_emu = scale(shadow.blur_emu)?;
    }
    let effects = &mut style.effects;
    effects.soft_edge_emu = scale(effects.soft_edge_emu)?;
    if let Some(glow) = &mut effects.glow {
        glow.radius_emu = scale(glow.radius_emu)?;
    }
    if let Some(inner) = &mut effects.inner_shadow {
        point(&mut inner.offset_emu)?;
        inner.blur_emu = scale(inner.blur_emu)?;
    }
    if let Some(reflection) = &mut effects.reflection {
        reflection.distance_emu = scale(reflection.distance_emu)?;
        reflection.blur_emu = scale(reflection.blur_emu)?;
    }
    if let Some(stroke) = &mut style.stroke {
        stroke.width_emu = scale(stroke.width_emu)?;
    }
    scale_fill(style, [sx, sy])
}

fn scale_fill(style: &mut DrawingStyle, [sx, sy]: [f64; 2]) -> Result<()> {
    use crate::Fill;

    match &mut style.fill {
        Some(Fill::Radial {
            center, radius_emu, ..
        }) => {
            *center = [emu(center[0] as f64 * sx)?, emu(center[1] as f64 * sy)?];
            // A circle stays one. Its size under unequal factors was not measured.
            *radius_emu = (emu(*radius_emu as f64 * (sx * sy).sqrt())? as u64).max(1);
        }
        Some(Fill::Linear { angle, .. }) if sx != sy => {
            let (y, x) = turn(*angle);
            *angle = ((y / sy).atan2(x / sx).to_degrees() * 60_000.).round() as i32;
        }
        _ => {}
    }
    Ok(())
}
