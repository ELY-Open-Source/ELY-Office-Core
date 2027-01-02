use std::ops::Range;

use super::{Result, paths::line_style, slide_text};
use crate::{EMU_PER_LOGICAL_PX, RenderError};
use eoc_model::{
    Drawing, DrawingStyle, Fill, LineJoin, Model, Object, ObjectId, Segment, Shape, SlideId,
    SlideRect, SlideTransform, Snapshot, VectorPath, Version,
};
use eoc_text::Fonts;
use tiny_skia::{Path, PathBuilder, PathSegment};

type Spot = [f64; 2];

/// The part of an object being tested, so that playback can move each part separately.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SlideRegion {
    /// The whole object including its members, tested before its regions.
    Object,
    Body,
    /// UTF-8 bytes of the presented text.
    Text(Range<usize>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SlideHit {
    /// The innermost object whose painted outline contains the point.
    pub id: ObjectId,
    /// The top level object that holds it, or the object itself.
    pub root: ObjectId,
    /// EMU from the object's own top left corner, before its turn, flips and group scale.
    pub local_emu: [f64; 2],
}

struct Area {
    lines: Vec<(Vec<Spot>, bool)>,
    even_odd: bool,
    fill: bool,
    stroke: Option<f64>,
    // The painted stroke with the renderer's caps and joins.
    border: Option<Box<Area>>,
}

struct Region {
    kind: SlideRegion,
    area: Area,
}

struct Item {
    id: ObjectId,
    parent: Option<usize>,
    transform: SlideTransform,
    ink: SlideRect,
    clip: Option<Area>,
    regions: Vec<Region>,
}

/// Painted outlines of one slide in stacking order, all in slide EMU.
pub struct SlideHitMap {
    version: Version,
    slide: SlideId,
    items: Vec<Item>,
}

fn flatten(path: &VectorPath, transform: SlideTransform) -> Vec<(Vec<Spot>, bool)> {
    const STEPS: u32 = 24;
    let map = |[x, y]: [i64; 2]| transform.apply([x as f64, y as f64]);
    let mut lines: Vec<(Vec<Spot>, bool)> = Vec::new();
    for segment in &path.segments {
        if let Segment::Move(at) = segment {
            lines.push((vec![map(*at)], false));
            continue;
        }
        let Some((line, closed)) = lines.last_mut() else {
            continue;
        };
        let Some(&from) = line.last() else { continue };
        let mut curve = |[a, b, c]: [Spot; 3]| {
            for step in 1..=STEPS {
                let t = f64::from(step) / f64::from(STEPS);
                let u = 1. - t;
                line.push(std::array::from_fn(|i| {
                    u * u * u * from[i]
                        + 3. * u * u * t * a[i]
                        + 3. * u * t * t * b[i]
                        + t * t * t * c[i]
                }));
            }
        };
        match *segment {
            Segment::Move(_) => {}
            Segment::Line(at) => line.push(map(at)),
            Segment::Quadratic(control, at) => {
                let (control, at) = (map(control), map(at));
                let near = |end: Spot| std::array::from_fn(|i| (end[i] + 2. * control[i]) / 3.);
                curve([near(from), near(at), at]);
            }
            Segment::Cubic(a, b, c) => curve([map(a), map(b), map(c)]),
            Segment::Close => *closed = true,
        }
    }
    lines
}

fn trace(path: &Path, unit: f64) -> Vec<(Vec<Spot>, bool)> {
    const STEPS: u32 = 8;
    let map = |p: tiny_skia::Point| [f64::from(p.x) * unit, f64::from(p.y) * unit];
    let mut lines: Vec<(Vec<Spot>, bool)> = Vec::new();
    for segment in path.segments() {
        if let PathSegment::MoveTo(at) = segment {
            lines.push((vec![map(at)], true));
            continue;
        }
        let Some((line, _)) = lines.last_mut() else {
            continue;
        };
        let Some(&from) = line.last() else { continue };
        let steps = (1..=STEPS).map(|i| f64::from(i) / f64::from(STEPS));
        match segment {
            PathSegment::MoveTo(_) | PathSegment::Close => {}
            PathSegment::LineTo(at) => line.push(map(at)),
            PathSegment::QuadTo(a, b) => {
                let (a, b) = (map(a), map(b));
                line.extend(steps.map(|t| {
                    let u = 1. - t;
                    std::array::from_fn(|i| u * u * from[i] + 2. * u * t * a[i] + t * t * b[i])
                }));
            }
            PathSegment::CubicTo(a, b, c) => {
                let (a, b, c) = (map(a), map(b), map(c));
                line.extend(steps.map(|t| {
                    let u = 1. - t;
                    std::array::from_fn(|i| {
                        u * u * u * from[i]
                            + 3. * u * u * t * a[i]
                            + 3. * u * t * t * b[i]
                            + t * t * t * c[i]
                    })
                }));
            }
        }
    }
    lines
}

fn distance(at: Spot, a: Spot, b: Spot) -> f64 {
    let [dx, dy] = [b[0] - a[0], b[1] - a[1]];
    let length = dx * dx + dy * dy;
    let t = if length > 0. {
        (((at[0] - a[0]) * dx + (at[1] - a[1]) * dy) / length).clamp(0., 1.)
    } else {
        0.
    };
    (at[0] - a[0] - t * dx).hypot(at[1] - a[1] - t * dy)
}

impl Area {
    fn polygon(corners: [Spot; 4]) -> Self {
        Self {
            lines: vec![(corners.to_vec(), true)],
            even_odd: false,
            fill: true,
            stroke: None,
            border: None,
        }
    }

    // A line of no length has no painted border and is reachable by tolerance alone.
    fn stroked(mut self, half: Option<f64>, join: LineJoin) -> Self {
        let Some(half) = half else { return self };
        let unit = EMU_PER_LOGICAL_PX as f64;
        let mut source = PathBuilder::new();
        for (line, closed) in &self.lines {
            let mut points = line.iter().map(|at| at.map(|v| (v / unit) as f32));
            let Some([x, y]) = points.next() else {
                continue;
            };
            source.move_to(x, y);
            points.for_each(|[x, y]| source.line_to(x, y));
            if *closed {
                source.close();
            }
        }
        self.border = source
            .finish()
            .and_then(|path| path.stroke(&line_style((2. * half / unit) as f32, join), 4.))
            .map(|border| {
                Box::new(Self {
                    lines: trace(&border, unit),
                    even_odd: false,
                    fill: true,
                    stroke: None,
                    border: None,
                })
            });
        self.stroke = Some(half);
        self
    }

    fn inside(&self, at: Spot) -> bool {
        let mut winding = 0i32;
        for (line, _) in &self.lines {
            let Some(&last) = line.last() else { continue };
            let mut a = last;
            for &b in line {
                if (a[1] > at[1]) != (b[1] > at[1])
                    && at[0] < a[0] + (at[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
                {
                    winding += if b[1] > a[1] { 1 } else { -1 };
                }
                a = b;
            }
        }
        if self.even_odd {
            winding % 2 != 0
        } else {
            winding != 0
        }
    }

    fn contains(&self, at: Spot, tolerance: f64) -> bool {
        if self.fill && self.inside(at) {
            return true;
        }
        if self.border.as_ref().is_some_and(|area| area.inside(at)) {
            return true;
        }
        let Some(half) = self.stroke.filter(|_| tolerance > 0.) else {
            return false;
        };
        self.lines.iter().any(|(line, closed)| {
            let close = closed
                .then(|| Some((*line.last()?, *line.first()?)))
                .flatten();
            line.array_windows()
                .map(|&[a, b]| (a, b))
                .chain(close)
                .any(|(a, b)| distance(at, a, b) <= half + tolerance)
        })
    }
}

fn opaque(fill: &Fill) -> bool {
    match fill {
        Fill::Solid(rgba) => rgba[3] != 0,
        Fill::Linear { stops, .. } | Fill::Radial { stops, .. } | Fill::Center { stops, .. } => {
            stops.iter().any(|stop| stop.rgba[3] != 0)
        }
        Fill::Pattern {
            foreground,
            background,
            ..
        } => foreground[3] != 0 || background[3] != 0,
        Fill::Picture(picture) => picture.alpha != 0,
    }
}

fn rectangle(width: f64, height: f64, transform: SlideTransform) -> Area {
    Area::polygon(
        [[0., 0.], [width, 0.], [width, height], [0., height]].map(|at| transform.apply(at)),
    )
}

fn regions(
    model: &Model,
    fonts: &mut Fonts,
    id: ObjectId,
    transform: SlideTransform,
) -> Result<Vec<Region>> {
    let body = |area| Region {
        kind: SlideRegion::Body,
        area,
    };
    let outline = || -> Result<Area> {
        let path = model.slide_outline(id)?;
        Ok(Area {
            lines: flatten(&path, transform),
            even_odd: path.even_odd,
            fill: true,
            stroke: None,
            border: None,
        })
    };
    let Object::Drawing(Drawing { shape, .. }) = model.object(id)? else {
        return Ok(vec![body(outline()?)]);
    };
    let zoom = model.slide_zoom(id)?;
    let stroke = |style: &DrawingStyle| {
        style
            .stroke
            .filter(|s| s.rgba[3] != 0)
            .map(|s| s.width_emu as f64 / 2.)
    };
    if let Shape::TextBox(_) = shape {
        let (content, rows) = slide_text(model, fonts, id, zoom)?;
        let [width, height] = rows
            .as_ref()
            .map_or([content.width, content.height], |(size, _)| *size);
        let size = [width as f64 / zoom[0], height as f64 / zoom[1]];
        let mut area = rectangle(size[0], size[1], transform);
        if let Some(form) = &content.style.form {
            let layout = form.layout(size.map(|v| v.round() as u64));
            let path = layout.ok_or(RenderError::InvalidGeometry)?.outline();
            area.lines = flatten(&path, transform);
        }
        area.fill = content.style.fill.as_ref().is_some_and(opaque);
        let mut result = vec![body(
            area.stroked(stroke(&content.style), content.style.join),
        )];
        let mirrored = transform.mirrored();
        for row in rows.iter().flat_map(|(_, rows)| rows) {
            let start = content
                .paragraphs
                .get(row.paragraph)
                .ok_or(RenderError::InvalidGeometry)?
                .bytes
                .start;
            for cluster in row.line.clusters.iter().filter(|c| c.advance > 0) {
                let bytes = if row.label {
                    start..start + 1
                } else {
                    start + cluster.bytes.start..start + cluster.bytes.end
                };
                let span = cluster.start..cluster.start + cluster.advance;
                let corners = row.span_corners(span, [width, height]).map(|[x, y]| {
                    let x = if mirrored { width as f64 - x } else { x };
                    transform.apply([x / zoom[0], y / zoom[1]])
                });
                result.push(Region {
                    kind: SlideRegion::Text(bytes),
                    area: Area::polygon(corners),
                });
            }
        }
        return Ok(result);
    }
    let default = DrawingStyle::default();
    let style = model.drawing_style(id)?.unwrap_or(&default);
    let mut area = outline()?;
    let mut half = stroke(style);
    match shape {
        Shape::Group(_) => area.fill = style.fill.as_ref().is_some_and(opaque),
        Shape::Connector { .. } => {
            area.fill = false;
            if style.stroke.is_none() {
                half = Some(EMU_PER_LOGICAL_PX as f64 / 2.);
            }
        }
        Shape::Picture(_) => {}
        _ => area.fill = style.fill.as_ref().is_none_or(opaque),
    }
    Ok(vec![body(area.stroked(half, style.join))])
}

impl SlideHitMap {
    pub fn new(snapshot: &Snapshot, slide: SlideId, fonts: &mut Fonts) -> Result<Self> {
        let model = snapshot.model();
        let mut items: Vec<Item> = Vec::new();
        for layer in model.slide_layers(slide)? {
            let id = layer.id;
            if matches!(model.object(id)?, Object::Table(_)) && model.slide_frame(id)?.is_none() {
                continue;
            }
            // A group without ink has no visible members either.
            let Some(ink) = model.slide_geometry(id)?.visible_bounds else {
                continue;
            };
            let parent = layer
                .parent
                .map(|owner| {
                    items
                        .iter()
                        .rposition(|item| item.id == owner)
                        .ok_or(RenderError::InvalidGeometry)
                })
                .transpose()?;
            let transform = model.slide_transform(id)?;
            let clip = model
                .drawing_style(id)?
                .and_then(|style| style.clip.as_ref())
                .map(|path| Area {
                    lines: flatten(path, transform),
                    even_odd: path.even_odd,
                    fill: true,
                    stroke: None,
                    border: None,
                });
            items.push(Item {
                id,
                parent,
                transform,
                ink,
                clip,
                regions: regions(model, fonts, id, transform)?,
            });
        }
        Ok(Self {
            version: snapshot.version(),
            slide,
            items,
        })
    }

    pub fn version(&self) -> Version {
        self.version
    }

    pub fn slide(&self) -> SlideId {
        self.slide
    }

    /// The topmost object under a slide position. Shadows do not count.
    /// The tolerance in EMU widens strokes only, to make thin lines reachable.
    pub fn hit(&self, point_emu: [f64; 2], tolerance_emu: f64) -> Result<Option<SlideHit>> {
        self.hit_with(point_emu, tolerance_emu, |_, _, _, at| Some(at))
    }

    /// Map the point back through each object's playback pose, outermost group first.
    /// The callback receives the object, its part, its resting visible bounds and the point.
    /// It returns None where the part is hidden or clipped.
    pub fn hit_with(
        &self,
        point_emu: [f64; 2],
        tolerance_emu: f64,
        mut unproject: impl FnMut(ObjectId, &SlideRegion, SlideRect, [f64; 2]) -> Option<[f64; 2]>,
    ) -> Result<Option<SlideHit>> {
        if !point_emu.iter().all(|v| v.is_finite())
            || !tolerance_emu.is_finite()
            || tolerance_emu < 0.
        {
            return Err(RenderError::InvalidGeometry);
        }
        for (index, item) in self.items.iter().enumerate().rev() {
            let mut chain = vec![index];
            while let Some(parent) = self.items[chain[chain.len() - 1]].parent {
                chain.push(parent);
            }
            let mut at = Some(point_emu);
            for &level in chain.iter().rev() {
                let owner = &self.items[level];
                at = at
                    .and_then(|p| unproject(owner.id, &SlideRegion::Object, owner.ink, p))
                    .filter(|&p| owner.clip.as_ref().is_none_or(|clip| clip.inside(p)));
            }
            let Some(at) = at else { continue };
            for region in item.regions.iter().rev() {
                if let Some(at) = unproject(item.id, &region.kind, item.ink, at)
                    && region.area.contains(at, tolerance_emu)
                {
                    return Ok(Some(SlideHit {
                        id: item.id,
                        root: self.items[chain[chain.len() - 1]].id,
                        local_emu: item.transform.invert(at)?,
                    }));
                }
            }
        }
        Ok(None)
    }
}
