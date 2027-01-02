use super::geometry::{Frame, Point};
use super::*;
use crate::{EMU_PER_LOGICAL_PX, Segment, VectorPath};

/// The composed map from an object's own EMU, measured from its top left corner, to the slide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlideTransform {
    origin: Point,
    x: Point,
    y: Point,
}

impl SlideTransform {
    /// The steps on the slide for one unit along each edge of the object.
    pub fn axes(&self) -> [Point; 2] {
        [self.x, self.y]
    }

    pub(super) fn new(frame: Frame, rect: SlideRect) -> Self {
        Self {
            origin: frame.at([-0.5, -0.5]),
            x: frame.x.map(|v| v / rect.width_emu as f64),
            y: frame.y.map(|v| v / rect.height_emu as f64),
        }
    }

    pub fn apply(self, at: [f64; 2]) -> [f64; 2] {
        geometry::apply(self.origin, self.x, self.y, at)
    }

    pub fn invert(self, at: [f64; 2]) -> Result<[f64; 2]> {
        let offset = [at[0] - self.origin[0], at[1] - self.origin[1]];
        geometry::inverse(self.x, self.y, offset)
    }

    pub fn inverse(self) -> Result<Self> {
        let origin = self.invert([0., 0.])?;
        let basis = |at| -> Result<Point> { geometry::inverse(self.x, self.y, at) };
        Ok(Self {
            origin,
            x: basis([1., 0.])?,
            y: basis([0., 1.])?,
        })
    }

    /// Accept coordinates in which the object's top left corner is `corner`.
    pub fn from_corner(self, corner: [f64; 2]) -> Self {
        Self {
            origin: self.apply(corner.map(|v| -v)),
            ..self
        }
    }

    /// Follow this map with a clockwise turn in 1/60000 degree around a slide position.
    pub fn turned(self, angle: i32, center: [f64; 2]) -> Self {
        let (sin, cos) = geometry::turn(angle);
        let turn = |[x, y]: Point| [x * cos - y * sin, x * sin + y * cos];
        let [x, y] = turn([self.origin[0] - center[0], self.origin[1] - center[1]]);
        Self {
            origin: [center[0] + x, center[1] + y],
            x: turn(self.x),
            y: turn(self.y),
        }
    }

    /// Slide EMU covered by one object EMU along each of the object's axes.
    pub fn zoom(self) -> [f64; 2] {
        [self.x, self.y].map(|v| v[0].hypot(v[1]))
    }

    /// The same map for an object that was already enlarged by `zoom`.
    pub fn enlarged(self, [x, y]: [f64; 2]) -> Self {
        Self {
            origin: self.origin,
            x: self.x.map(|v| v / x),
            y: self.y.map(|v| v / y),
        }
    }

    /// An odd number of flips. Text ignores the mirroring.
    pub fn mirrored(self) -> bool {
        self.x[0] * self.y[1] < self.x[1] * self.y[0]
    }
}

fn rectangle(w: i64, h: i64) -> Vec<Segment> {
    vec![
        Segment::Move([0, 0]),
        Segment::Line([w, 0]),
        Segment::Line([w, h]),
        Segment::Line([0, h]),
        Segment::Close,
    ]
}

fn ellipse(w: i64, h: i64) -> Vec<Segment> {
    const K: f64 = 0.552_284_749_830_793_4;
    let at = |x: f64, y: f64| {
        [(x, w), (y, h)].map(|(v, size)| ((1. + v) * size as f64 / 2.).round() as i64)
    };
    vec![
        Segment::Move(at(1., 0.)),
        Segment::Cubic(at(1., K), at(K, 1.), at(0., 1.)),
        Segment::Cubic(at(-K, 1.), at(-1., K), at(-1., 0.)),
        Segment::Cubic(at(-1., -K), at(-K, -1.), at(0., -1.)),
        Segment::Cubic(at(K, -1.), at(1., -K), at(1., 0.)),
        Segment::Close,
    ]
}

impl VectorPath {
    /// The box around every anchor and control point as left, top, right and bottom.
    pub fn hull(&self) -> Option<[i64; 4]> {
        let mut area: Option<[i64; 4]> = None;
        let mut include = |[x, y]: [i64; 2]| {
            let [l, t, r, b] = area.unwrap_or([x, y, x, y]);
            area = Some([l.min(x), t.min(y), r.max(x), b.max(y)]);
        };
        for segment in &self.segments {
            match *segment {
                Segment::Move(a) | Segment::Line(a) => include(a),
                Segment::Quadratic(a, b) => [a, b].into_iter().for_each(&mut include),
                Segment::Cubic(a, b, c) => [a, b, c].into_iter().for_each(&mut include),
                Segment::Close => {}
            }
        }
        area
    }
}

// The painted area before shadows, in the object's own coordinates.
pub(super) fn painted(
    shape: &Shape,
    style: Option<&DrawingStyle>,
    rect: SlideRect,
    zoom: [f64; 2],
) -> [f64; 4] {
    let mut area = [0., 0., rect.width_emu as f64, rect.height_emu as f64];
    let form = style
        .and_then(|s| s.form.as_ref())
        .and_then(|form| form.layout([rect.width_emu, rect.height_emu]));
    let hull = match (shape, form) {
        (Shape::Path(path), _) => path.hull(),
        (_, Some(layout)) => layout.outline().hull(),
        _ => None,
    };
    if let Some([l, t, r, b]) = hull {
        area = [
            area[0].min(l as f64),
            area[1].min(t as f64),
            area[2].max(r as f64),
            area[3].max(b as f64),
        ];
    }
    let half = style
        .and_then(|s| s.stroke)
        .map_or(0., |s| s.width_emu as f64 / 2.);
    // A line is as wide on the slide as its style says, whatever the group does to the shape.
    let [wide, high] = zoom.map(|v| half / v);
    let [l, t, r, b] = area;
    [l - wide, t - high, r + wide, b + high]
}

impl Model {
    pub fn slide_transform(&self, id: ObjectId) -> Result<SlideTransform> {
        let (frame, rect, _) = self.placed(id)?;
        Ok(SlideTransform::new(frame, rect))
    }

    /// The accumulated group scale along the object's axes, also for connectors.
    pub fn slide_zoom(&self, id: ObjectId) -> Result<[f64; 2]> {
        let (frame, ..) = self.world_frame(id)?;
        Ok(SlideTransform::new(frame, self.local_rect(id)?).zoom())
    }

    /// The unstroked outline in the coordinates accepted by the object's `SlideTransform`.
    pub fn slide_outline(&self, id: ObjectId) -> Result<VectorPath> {
        let (_, rect, _) = self.placed(id)?;
        let (w, h) = (rect.width_emu as i64, rect.height_emu as i64);
        let segments = match self.object(id)? {
            Object::Drawing(Drawing {
                shape: Shape::Path(path),
                ..
            }) => return Ok(path.clone()),
            Object::Drawing(Drawing {
                shape: Shape::Ellipse,
                ..
            }) => ellipse(w, h),
            Object::Drawing(Drawing {
                shape: Shape::Connector { .. },
                ..
            }) => {
                let [start, end] = self.connector_points(id)?.map(|[x, y]| {
                    [
                        x.round() as i64 - rect.left_emu,
                        y.round() as i64 - rect.top_emu,
                    ]
                });
                vec![Segment::Move(start), Segment::Line(end)]
            }
            _ => {
                if let Some(form) = self.drawing_style(id)?.and_then(|s| s.form.as_ref()) {
                    let layout = form.layout([rect.width_emu, rect.height_emu]);
                    return Ok(layout.ok_or(ModelError::InvalidLocation)?.outline());
                }
                rectangle(w, h)
            }
        };
        Ok(VectorPath {
            segments,
            even_odd: false,
        })
    }

    /// Slide positions in the `idx` order of the DrawingML rect and ellipse presets.
    pub fn connection_sites(&self, id: ObjectId) -> Result<Vec<[f64; 2]>> {
        let shape = &self.slide_drawing(id)?.shape;
        let (frame, ..) = self.placed(id)?;
        let sites: &[Point] = match shape {
            Shape::Rectangle | Shape::TextBox(_) | Shape::Picture(_) | Shape::StoryBox(_) => {
                &[[0., -0.5], [-0.5, 0.], [0., 0.5], [0.5, 0.]]
            }
            Shape::Ellipse => {
                const D: f64 = std::f64::consts::FRAC_1_SQRT_2 / 2.;
                &[
                    [0., -0.5],
                    [-D, -D],
                    [-0.5, 0.],
                    [-D, D],
                    [0., 0.5],
                    [D, D],
                    [0.5, 0.],
                    [D, -D],
                ]
            }
            Shape::Group(_) | Shape::Path(_) | Shape::Connector { .. } => &[],
        };
        Ok(sites.iter().map(|&at| frame.at(at)).collect())
    }

    // Slide bounds of the ink without its shadow, or None when nothing is painted.
    pub(super) fn ink_bounds(&self, id: ObjectId) -> Result<Option<SlideRect>> {
        let (frame, rect, visible) = self.placed(id)?;
        if !visible {
            return Ok(None);
        }
        let style = self.drawing_style(id)?;
        let Object::Drawing(Drawing { shape, .. }) = self.object(id)? else {
            return frame
                .cover(rect, painted(&Shape::Rectangle, None, rect, [1.; 2]))
                .map(Some);
        };
        let zoom = SlideTransform::new(frame, rect).zoom();
        let own = frame.cover(rect, painted(shape, style, rect, zoom))?;
        match shape {
            Shape::Group(members) if style.is_none_or(|s| s.clip.is_none()) => {
                let mut area = style
                    .filter(|s| s.fill.is_some() || s.stroke.is_some() || s.shadow.is_some())
                    .map(|_| own);
                for &member in members {
                    if let Some(next) = self.slide_geometry(member)?.visible_bounds {
                        area = Some(area.map_or(next, |a| a.union(next)));
                    }
                }
                Ok(area)
            }
            Shape::Connector { .. } => {
                let width = style
                    .and_then(|s| s.stroke)
                    .map_or(EMU_PER_LOGICAL_PX as f64, |s| s.width_emu as f64);
                let half = width / 2.;
                let (w, h) = (rect.width_emu as f64, rect.height_emu as f64);
                frame
                    .cover(rect, [-half, -half, w + half, h + half])
                    .map(Some)
            }
            _ => Ok(Some(own)),
        }
    }
}
