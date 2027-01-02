use eoc_model::{
    ColorStop, Crop, DrawingStyle, Effects, Fill, LineJoin, Model, ModelError, MorphMode, Object,
    ObjectId, Picture, ResolvedBox, Shadow, Shape, SlideRect, Stroke,
};
use eoc_render::gradient_color;
use eoc_text::Fonts;

use super::outline::{Outline, lerp};
use super::text::{Plan, Runs};
use super::{Error, Obstacle, Reason, Result};
use crate::timeline::{Part as Target, Pose};

pub(super) const TURN: f64 = 360. * 60_000.;
const CLEAR: Fill = Fill::Solid([0; 4]);

#[derive(Clone, Debug)]
pub(super) enum Body {
    Rectangle,
    Ellipse,
    Path(Outline),
    Picture(Picture),
    Line([[f64; 2]; 2]),
    Chart(ObjectId),
    Table(ObjectId),
}

/// Everything one object paints. A negative size is mirrored about the centre.
#[derive(Clone, Debug)]
pub(super) struct Look {
    pub center: [f64; 2],
    pub size: [f64; 2],
    pub angle: f64,
    pub opacity: f64,
    pub fill: Fill,
    pub stroke: Option<Stroke>,
    pub join: LineJoin,
    pub shadow: Option<Shadow>,
    pub clip: Option<Outline>,
    pub body: Body,
    /// The box in which text, stroke and body are laid out before scaling to `size`.
    pub content: [f64; 2],
    pub text: std::sync::Arc<Runs>,
}

fn alpha(fill: &Fill) -> bool {
    matches!(fill, Fill::Solid([.., 255]))
}

impl Look {
    pub fn plain(rect: SlideRect, body: Body) -> Self {
        let size = [rect.width_emu as f64, rect.height_emu as f64];
        Self {
            center: [
                rect.left_emu as f64 + size[0] / 2.,
                rect.top_emu as f64 + size[1] / 2.,
            ],
            size,
            angle: 0.,
            opacity: 1.,
            fill: CLEAR,
            stroke: None,
            join: LineJoin::default(),
            shadow: None,
            clip: None,
            body,
            content: size,
            text: Default::default(),
        }
    }

    pub fn field(fonts: &mut Fonts, rect: SlideRect, content: &ResolvedBox) -> Result<Self> {
        let mut look = Self::plain(rect, Body::Rectangle);
        look.fill = content.style.fill.clone().unwrap_or(CLEAR);
        if !content.text().is_empty() {
            look.text = Runs::new(fonts, content, &[])?.0.into();
        }
        Ok(look)
    }

    pub fn new(
        model: &Model,
        fonts: &mut Fonts,
        id: ObjectId,
        hidden: &[Target],
    ) -> std::result::Result<Self, Obstacle> {
        let (drawing, style) = match model.project_drawing(id) {
            Ok(value) => value,
            Err(ModelError::InvalidLocation) => {
                return Err(Obstacle::Finished(Reason::GroupEffect));
            }
            Err(error) => return Err(error.into()),
        };
        let rect = SlideRect::from(&drawing);
        let boxed = matches!(drawing.shape, Shape::TextBox(_));
        if !boxed && style.effects != Effects::default() {
            return Err(Obstacle::Finished(Reason::Effect));
        }
        let black = Fill::Solid([0, 0, 0, 255]);
        let size = [rect.width_emu as f64, rect.height_emu as f64];
        let mut look = match &drawing.shape {
            Shape::TextBox(_) => return Self::boxed(model, fonts, id, rect, &style, hidden),
            Shape::Group(_) | Shape::StoryBox(_) => {
                return Err(Error::UnsupportedObject(id).into());
            }
            Shape::Rectangle => Self::plain(rect, Body::Rectangle),
            Shape::Ellipse => Self::plain(rect, Body::Ellipse),
            Shape::Path(path) => Self::plain(rect, Body::Path(Outline::path(path, size))),
            Shape::Picture(picture) => Self::plain(rect, Body::Picture(picture.clone())),
            Shape::Connector { .. } => Self::plain(rect, Body::Line(model.connector_points(id)?)),
        };
        look.fill = match look.body {
            Body::Picture(_) => style.fill.clone().unwrap_or(CLEAR),
            Body::Line(_) => CLEAR,
            _ => style.fill.clone().unwrap_or(black),
        };
        if hidden.contains(&Target::Background) {
            look.fill = CLEAR;
        }
        look.stroke = style.stroke;
        look.join = style.join;
        look.shadow = style.shadow;
        look.clip = style.clip.as_ref().map(|path| Outline::path(path, size));
        look.turn(&style);
        Ok(look)
    }

    fn turn(&mut self, style: &DrawingStyle) {
        self.angle = f64::from(style.angle);
        self.opacity = f64::from(style.opacity) / 255.;
        for (size, flip) in self.size.iter_mut().zip([style.flip_x, style.flip_y]) {
            if flip {
                *size = -*size;
            }
        }
    }

    fn boxed(
        model: &Model,
        fonts: &mut Fonts,
        id: ObjectId,
        rect: SlideRect,
        projected: &DrawingStyle,
        hidden: &[Target],
    ) -> std::result::Result<Self, Obstacle> {
        let content = model.presented_box(id)?;
        if content.style.effects != Effects::default() {
            return Err(Obstacle::Finished(Reason::Effect));
        }
        let Object::Drawing(original) = model.object(id)? else {
            return Err(Error::UnsupportedObject(id).into());
        };
        let own = [original.width_emu, original.height_emu];
        let mut rect = rect;
        let mut size = own;
        let mut text = Runs::default();
        if !content.text().is_empty() {
            let ranges: Vec<_> = hidden
                .iter()
                .filter_map(|part| match part {
                    Target::Text { start, end } => Some(*start..*end),
                    _ => None,
                })
                .collect();
            (text, size) = Runs::new(fonts, &content, &ranges)?;
            if text.divided {
                return Err(Obstacle::Finished(Reason::Animation));
            }
        }
        let scaled = [rect.width_emu, rect.height_emu] != own;
        if size != own {
            if scaled {
                return Err(Obstacle::Finished(Reason::GroupEffect));
            }
            [rect.width_emu, rect.height_emu] = size;
        }
        let style = &content.style;
        let effects = content.paragraphs.iter().any(|p| {
            p.formats.iter().any(|f| {
                f.format.highlight_rgb.is_some()
                    || f.format.underline.is_some()
                    || f.format.strike.is_some()
            })
        });
        let body = match &style.form {
            Some(form) => {
                let outline = form
                    .layout(size)
                    .ok_or(ModelError::InvalidLocation)?
                    .outline();
                Body::Path(Outline::path(&outline, size.map(|v| v as f64)))
            }
            None => Body::Rectangle,
        };
        let mut look = Self::plain(rect, body);
        look.content = size.map(|v| v as f64);
        look.fill = style.fill.clone().unwrap_or(CLEAR);
        look.stroke = style.stroke;
        look.join = style.join;
        look.shadow = style.shadow;
        look.clip = style
            .clip
            .as_ref()
            .map(|path| Outline::path(path, look.content));
        look.turn(projected);
        let uneven = (look.size[0].abs() * look.content[1] / look.size[1].abs() / look.content[0]
            - 1.)
            .abs()
            > 0.01;
        if !text.runs.is_empty() {
            if effects || (look.shadow.is_some() && (scaled || !look.casts_from_body())) {
                return Err(Obstacle::Finished(Reason::TextEffect));
            }
            if look.clip.is_some() {
                return Err(Obstacle::Finished(Reason::Clip));
            }
            if uneven && content.rotation != 0 {
                return Err(Obstacle::Finished(Reason::GroupEffect));
            }
        }
        if hidden.contains(&Target::Background) {
            look.fill = CLEAR;
            look.stroke = None;
            look.shadow = None;
        }
        look.text = text.into();
        Ok(look)
    }

    /// Text adds nothing to the shadow of an opaque box.
    fn casts_from_body(&self) -> bool {
        self.shadow.is_none() || alpha(&self.fill) && self.opacity == 1. && self.clip.is_none()
    }

    pub fn pose(&mut self, pose: &Pose) {
        let (sin, cos) = pose.turn.to_radians().sin_cos();
        let center = self.center;
        for axis in 0..2 {
            self.center[axis] += pose.offset_emu[axis];
            self.size[axis] *= pose.scale * pose.stretch[axis];
        }
        self.angle += pose.turn * TURN / 360.;
        if let Body::Line(points) = &mut self.body {
            for point in points {
                let [x, y] = [0, 1].map(|axis| (point[axis] - center[axis]) * pose.stretch[axis]);
                point[0] = self.center[0] + x * cos - y * sin;
                point[1] = self.center[1] + x * sin + y * cos;
            }
        }
        self.opacity *= pose.opacity;
    }
}

/// Two looks whose corresponding properties can be mixed one by one.
#[derive(Debug)]
pub(super) struct Pair {
    pub from: Look,
    pub to: Look,
    pub text: Plan,
}

/// Interpolates premultiplied, so that a transparent end contributes no colour.
fn color(a: [u8; 4], b: [u8; 4], t: f64) -> [u8; 4] {
    let (x, y) = (f64::from(a[3]) * (1. - t), f64::from(b[3]) * t);
    let sum = x + y;
    if sum == 0. {
        return [0; 4];
    }
    let mut out = [0; 4];
    for i in 0..3 {
        out[i] = ((f64::from(a[i]) * x + f64::from(b[i]) * y) / sum).round() as u8;
    }
    out[3] = sum.round() as u8;
    out
}

pub(super) fn tint(a: [u8; 3], b: [u8; 3], t: f64) -> [u8; 3] {
    std::array::from_fn(|i| lerp(f64::from(a[i]), f64::from(b[i]), t).round() as u8)
}

pub(super) fn angle(a: f64, b: f64, t: f64) -> f64 {
    let mut turn = (b - a).rem_euclid(TURN);
    if turn > TURN / 2. {
        turn -= TURN;
    }
    a + turn * t
}

fn between(from: i32, to: i32, t: f64) -> i32 {
    lerp(from.into(), to.into(), t).round() as i32
}

fn whole(a: u64, b: u64, t: f64) -> u64 {
    lerp(a as f64, b as f64, t).round() as u64
}

fn stops(fill: &Fill) -> Option<&Vec<ColorStop>> {
    match fill {
        Fill::Linear { stops, .. } | Fill::Radial { stops, .. } | Fill::Center { stops, .. } => {
            Some(stops)
        }
        _ => None,
    }
}

fn with_stops(fill: &Fill, stops: Vec<ColorStop>) -> Fill {
    match fill {
        Fill::Linear { angle, .. } => Fill::Linear {
            angle: *angle,
            stops,
        },
        Fill::Radial {
            center, radius_emu, ..
        } => Fill::Radial {
            center: *center,
            radius_emu: *radius_emu,
            stops,
        },
        Fill::Center {
            form, focus, area, ..
        } => Fill::Center {
            form: *form,
            focus: *focus,
            area: *area,
            stops,
        },
        other => other.clone(),
    }
}

/// Rewrites two fills to one structure without changing how either looks.
fn fills(a: &Fill, b: &Fill) -> Option<(Fill, Fill)> {
    match (a, b) {
        _ if a == b => Some((a.clone(), b.clone())),
        (Fill::Solid(_), Fill::Solid(_)) => Some((a.clone(), b.clone())),
        (Fill::Solid(rgba), _) => {
            let flat = stops(b)?
                .iter()
                .map(|s| ColorStop { rgba: *rgba, ..*s })
                .collect();
            Some((with_stops(b, flat), b.clone()))
        }
        (_, Fill::Solid(_)) => fills(b, a).map(|(x, y)| (y, x)),
        (Fill::Center { .. }, Fill::Center { .. })
            if with_stops(a, Vec::new()) != with_stops(b, Vec::new()) =>
        {
            None
        }
        (Fill::Linear { .. }, Fill::Linear { .. })
        | (Fill::Radial { .. }, Fill::Radial { .. })
        | (Fill::Center { .. }, Fill::Center { .. }) => {
            let (x, y) = (stops(a)?, stops(b)?);
            if x.len() == y.len() {
                return Some((a.clone(), b.clone()));
            }
            // Gradients are piecewise linear, so extra stops are exact unless a stop is doubled.
            if [x, y]
                .iter()
                .any(|s| s.windows(2).any(|w| w[0].offset == w[1].offset))
            {
                return None;
            }
            let mut offsets: Vec<_> = x.iter().chain(y).map(|s| s.offset).collect();
            offsets.sort_unstable();
            offsets.dedup();
            let dense = |fill: &Fill, own: &[ColorStop]| -> Option<Fill> {
                let stops = offsets
                    .iter()
                    .map(|&offset| {
                        let rgba = gradient_color(own, f64::from(offset) / 100_000.).ok()?;
                        Some(ColorStop { offset, rgba })
                    })
                    .collect::<Option<_>>()?;
                Some(with_stops(fill, stops))
            };
            Some((dense(a, x)?, dense(b, y)?))
        }
        (
            Fill::Pattern { rows, unit_emu, .. },
            Fill::Pattern {
                rows: other,
                unit_emu: unit,
                ..
            },
        ) if rows == other && unit_emu == unit => Some((a.clone(), b.clone())),
        _ => None,
    }
}

fn mix_fill(a: &Fill, b: &Fill, t: f64, sizes: [[f64; 2]; 3]) -> Fill {
    let blend = |x: &[ColorStop], y: &[ColorStop]| {
        x.iter()
            .zip(y)
            .map(|(p, q)| ColorStop {
                offset: whole(p.offset.into(), q.offset.into(), t) as u32,
                rgba: color(p.rgba, q.rgba, t),
            })
            .collect()
    };
    match (a, b) {
        (Fill::Solid(x), Fill::Solid(y)) => Fill::Solid(color(*x, *y, t)),
        (Fill::Linear { angle: x, stops: p }, Fill::Linear { angle: y, stops: q }) => {
            Fill::Linear {
                angle: angle(f64::from(*x), f64::from(*y), t).round() as i32,
                stops: blend(p, q),
            }
        }
        (
            Fill::Radial {
                center: x,
                radius_emu: r,
                stops: p,
            },
            Fill::Radial {
                center: y,
                radius_emu: s,
                stops: q,
            },
        ) => Fill::Radial {
            center: std::array::from_fn(|i| {
                let [first, last, now] = sizes.map(|size| size[i]);
                (lerp(x[i] as f64 / first, y[i] as f64 / last, t) * now).round() as i64
            }),
            radius_emu: whole(*r, *s, t).max(1),
            stops: blend(p, q),
        },
        (
            Fill::Pattern {
                rows,
                foreground,
                background,
                unit_emu,
            },
            Fill::Pattern {
                foreground: f,
                background: g,
                ..
            },
        ) => Fill::Pattern {
            rows: *rows,
            foreground: color(*foreground, *f, t),
            background: color(*background, *g, t),
            unit_emu: *unit_emu,
        },
        (Fill::Center { stops: p, .. }, Fill::Center { stops: q, .. }) => {
            with_stops(a, blend(p, q))
        }
        _ => a.clone(),
    }
}

fn faint([r, g, b, _]: [u8; 4]) -> [u8; 4] {
    [r, g, b, 0]
}

impl Pair {
    pub fn new(a: &Look, b: &Look, mode: MorphMode) -> std::result::Result<Self, Reason> {
        let (mut from, mut to) = (a.clone(), b.clone());
        // A picture as a fill does not turn into another fill.
        let pictured = [a, b]
            .iter()
            .any(|look| matches!(look.fill, Fill::Picture(_)));
        if pictured && a.fill != b.fill {
            return Err(Reason::Fill);
        }
        match (&a.body, &b.body) {
            (Body::Rectangle, Body::Rectangle)
            | (Body::Ellipse, Body::Ellipse)
            | (Body::Line(_), Body::Line(_)) => {}
            (Body::Picture(x), Body::Picture(y)) if x.data == y.data => {}
            (Body::Picture(_), Body::Picture(_)) => return Err(Reason::PictureContent),
            (Body::Chart(_), _) => return Err(Reason::ChartContent),
            (Body::Table(_), _) => return Err(Reason::TableContent),
            _ => {
                let shape = |body: &Body| match body {
                    Body::Rectangle => Some(Outline::rectangle()),
                    Body::Ellipse => Some(Outline::ellipse()),
                    Body::Path(outline) => Some(outline.clone()),
                    _ => None,
                };
                let (x, y) = shape(&a.body)
                    .zip(shape(&b.body))
                    .and_then(|(x, y)| x.correspond(&y))
                    .ok_or(Reason::Outline)?;
                from.body = Body::Path(x);
                to.body = Body::Path(y);
            }
        }
        (from.fill, to.fill) = fills(&a.fill, &b.fill).ok_or(Reason::Fill)?;
        let clips = (&a.clip, &b.clip);
        (from.clip, to.clip) = match clips {
            (None, None) => (None, None),
            (Some(x), Some(y)) => {
                let (x, y) = x.correspond(y).ok_or(Reason::Clip)?;
                (Some(x), Some(y))
            }
            _ => return Err(Reason::Clip),
        };
        if !(a.text.runs.is_empty() && b.text.runs.is_empty()) {
            if a.clip.is_some() {
                return Err(Reason::Clip);
            }
            if !a.casts_from_body() || !b.casts_from_body() {
                return Err(Reason::TextEffect);
            }
        }
        if !matches!(a.body, Body::Line(_)) {
            for (x, y) in [(a, &mut to), (b, &mut from)] {
                if y.stroke.is_none() {
                    y.stroke = x.stroke.map(|s| Stroke {
                        rgba: faint(s.rgba),
                        ..s
                    });
                }
            }
        }
        for (x, y) in [(a, &mut to), (b, &mut from)] {
            if y.shadow.is_none() {
                y.shadow = x.shadow.map(|s| Shadow {
                    rgba: faint(s.rgba),
                    ..s
                });
            }
        }
        // Mirroring both axes is half a turn and needs no passage through zero width.
        if (0..2).all(|i| from.size[i].signum() != to.size[i].signum()) {
            to.size = to.size.map(|v| -v);
            to.angle += TURN / 2.;
        }
        let text = Plan::new(&a.text, &b.text, mode);
        Ok(Self { from, to, text })
    }

    pub fn mix(&self, t: f64) -> Look {
        let (a, b) = (&self.from, &self.to);
        let mut look = a.clone();
        look.place(a, b, t);
        look.content = std::array::from_fn(|i| lerp(a.content[i], b.content[i], t));
        look.opacity = lerp(a.opacity, b.opacity, t);
        look.fill = mix_fill(&a.fill, &b.fill, t, [a.content, b.content, look.content]);
        if let (Some(x), Some(y)) = (a.stroke, b.stroke) {
            look.stroke = Some(Stroke {
                width_emu: whole(x.width_emu, y.width_emu, t).max(1),
                rgba: color(x.rgba, y.rgba, t),
            });
        }
        if let (Some(x), Some(y)) = (a.shadow, b.shadow) {
            look.shadow = Some(Shadow {
                offset_emu: std::array::from_fn(|i| {
                    lerp(x.offset_emu[i] as f64, y.offset_emu[i] as f64, t).round() as i64
                }),
                blur_emu: whole(x.blur_emu, y.blur_emu, t),
                rgba: color(x.rgba, y.rgba, t),
                scale: std::array::from_fn(|i| between(x.scale[i], y.scale[i], t)),
                skew: std::array::from_fn(|i| between(x.skew[i], y.skew[i], t)),
                ..if t < 0.5 { x } else { y }
            });
        }
        if let (Some(x), Some(y)) = (&a.clip, &b.clip) {
            look.clip = Some(x.mix(y, t));
        }
        match (&mut look.body, &b.body) {
            (Body::Path(x), Body::Path(y)) => *x = x.mix(y, t),
            (Body::Picture(x), Body::Picture(y)) => {
                let edge = |get: fn(Crop) -> u32| {
                    lerp(f64::from(get(x.crop)), f64::from(get(y.crop)), t).floor() as u32
                };
                let crop = Crop::new(
                    edge(Crop::left),
                    edge(Crop::top),
                    edge(Crop::right),
                    edge(Crop::bottom),
                );
                // Both ends are valid and rounding down only widens the remaining picture.
                if let Ok(crop) = crop {
                    x.crop = crop;
                }
            }
            _ => {}
        }
        look
    }
}

impl Look {
    /// Moves this look onto the box between two others.
    pub fn place(&mut self, a: &Self, b: &Self, t: f64) {
        self.center = std::array::from_fn(|i| lerp(a.center[i], b.center[i], t));
        self.size = std::array::from_fn(|i| lerp(a.size[i], b.size[i], t));
        self.angle = angle(a.angle, b.angle, t);
        if let (Body::Line(x), Body::Line(y)) = (&a.body, &b.body) {
            self.body = Body::Line(std::array::from_fn(|p| {
                std::array::from_fn(|i| lerp(x[p][i], y[p][i], t))
            }));
        }
    }
}
