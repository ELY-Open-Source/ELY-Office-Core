use super::{AnimationEffect, ModelError, Result, SlideAnimation, SlideSize, VectorPath};
use crate::{Model, ObjectId, Segment};

const INVALID: ModelError = ModelError::InvalidAnimation;

type Point = [f64; 2];

/// The point to which uppercase path coordinates refer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MotionOrigin {
    /// The laid out center of the animated object.
    #[default]
    Layout,
    /// The top left corner of the enclosing group, or of the slide.
    Parent,
}

/// Placement and authoring properties of a motion path, stored by PresentationML animMotion.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MotionGuide {
    pub origin: MotionOrigin,
    /// Keeps the path in place on the slide when its object moves.
    pub fixed: bool,
    pub angle: i32,
    /// Thousandths of a percent of the slide dimensions.
    pub center: Option<[i32; 2]>,
    pub points: String,
}

enum Step {
    Move(Point),
    Line(Point),
    Curve([Point; 3]),
    Close,
}

fn number(input: &mut &str) -> Result<f64> {
    let text = input.trim_start();
    let text = text.strip_prefix(',').unwrap_or(text).trim_start();
    let bytes = text.as_bytes();
    let mut n = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut digits = 0;
    while bytes.get(n).is_some_and(u8::is_ascii_digit) {
        n += 1;
        digits += 1;
    }
    if bytes.get(n) == Some(&b'.') {
        n += 1;
        while bytes.get(n).is_some_and(u8::is_ascii_digit) {
            n += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return Err(INVALID);
    }
    if matches!(bytes.get(n), Some(b'e' | b'E'))
        && matches!(bytes.get(n + 1), Some(b'+' | b'-' | b'0'..=b'9'))
    {
        n += 1;
        if matches!(bytes.get(n), Some(b'+' | b'-')) {
            n += 1
        }
        while bytes.get(n).is_some_and(u8::is_ascii_digit) {
            n += 1
        }
    }
    let result = text[..n].parse::<f64>().map_err(|_| INVALID)?;
    *input = &text[n..];
    if !result.is_finite() {
        return Err(INVALID);
    }
    Ok(result)
}

fn scaled([x, y]: Point, size: SlideSize) -> Result<[i64; 2]> {
    let x = x * size.width_emu as f64;
    let y = y * size.height_emu as f64;
    if x.abs().max(y.abs()) > (1u64 << 52) as f64 {
        return Err(INVALID);
    }
    Ok([x.round() as i64, y.round() as i64])
}

fn parse(mut path: &str) -> Result<Vec<Step>> {
    if path.len() > 1 << 20 {
        return Err(ModelError::ResourceLimit);
    }
    let mut current = [0., 0.];
    let mut origin = None;
    let mut steps = Vec::new();
    let mut command = b' ';
    let mut edges = 0;
    loop {
        path = path.trim_start();
        let Some(&byte) = path.as_bytes().first() else {
            break;
        };
        if byte.is_ascii_alphabetic() {
            command = byte;
            path = &path[1..];
        }
        if steps.len() >= 65536 {
            return Err(ModelError::ResourceLimit);
        }
        let mut pair = || -> Result<Point> {
            let mut point = [number(&mut path)?, number(&mut path)?];
            if command.is_ascii_lowercase() {
                point[0] += current[0];
                point[1] += current[1];
            }
            Ok(point)
        };
        match command.to_ascii_uppercase() {
            b'M' => {
                current = pair()?;
                origin = Some(current);
                steps.push(Step::Move(current));
                command = if command == b'M' { b'L' } else { b'l' };
            }
            b'L' if origin.is_some() => {
                current = pair()?;
                steps.push(Step::Line(current));
                edges += 1;
            }
            b'C' if origin.is_some() => {
                let points = [pair()?, pair()?, pair()?];
                current = points[2];
                steps.push(Step::Curve(points));
                edges += 1;
            }
            b'Z' => {
                current = origin.take().ok_or(INVALID)?;
                steps.push(Step::Close);
                command = b' ';
            }
            b'E' => break,
            _ => return Err(INVALID),
        }
    }
    if edges == 0 {
        return Err(INVALID);
    }
    Ok(steps)
}

fn write(steps: &[Step], shift: Point) -> String {
    let mut path = String::new();
    let mut put = |command: &str, points: &[Point]| {
        path.push_str(command);
        for point in points {
            for (value, delta) in point.iter().zip(shift) {
                // Twelve decimals keep far less than one EMU without printing binary noise.
                let value = ((value + delta) * 1e12).round() / 1e12 + 0.;
                path.push_str(&format!(" {value}"));
            }
        }
        path.push(' ');
    };
    for step in steps {
        match step {
            Step::Move(at) => put("M", &[*at]),
            Step::Line(at) => put("L", &[*at]),
            Step::Curve(points) => put("C", points),
            Step::Close => put("Z", &[]),
        }
    }
    path.push('E');
    path
}

fn reverse(steps: Vec<Step>) -> Vec<Step> {
    let mut parts: Vec<Vec<Step>> = Vec::new();
    for step in steps {
        match (step, parts.last_mut()) {
            (step @ Step::Move(_), _) => parts.push(vec![step]),
            (step, Some(part)) => part.push(step),
            (_, None) => unreachable!("parse starts every path with a move"),
        }
    }
    let mut result = Vec::new();
    for mut part in parts.into_iter().rev() {
        let closed = part.pop_if(|step| matches!(step, Step::Close)).is_some();
        let ends = part
            .iter()
            .filter_map(|step| match step {
                Step::Move(at) | Step::Line(at) | Step::Curve([_, _, at]) => Some(*at),
                Step::Close => None,
            })
            .collect::<Vec<_>>();
        let last = ends[ends.len() - 1];
        if closed {
            result.push(Step::Move(ends[0]));
            if last != ends[0] {
                result.push(Step::Line(last));
            }
        } else {
            result.push(Step::Move(last));
        }
        for (step, to) in part[1..].iter().zip(&ends).rev() {
            result.push(match step {
                Step::Curve([first, second, _]) => Step::Curve([*second, *first, *to]),
                _ => Step::Line(*to),
            });
        }
        if closed {
            result.push(Step::Close);
        }
    }
    result
}

impl AnimationEffect {
    /// The same motion path from its end back to its start.
    pub fn reversed_path(&self) -> Result<Self> {
        let Self::Path(path) = self else {
            return Err(INVALID);
        };
        Ok(Self::Path(write(&reverse(parse(path)?), [0., 0.])))
    }
}

impl VectorPath {
    /// Coordinates in a motion path refer to fractions of the two slide dimensions.
    pub fn motion(path: &str, size: SlideSize) -> Result<Self> {
        if size.width_emu == 0 || size.height_emu == 0 {
            return Err(INVALID);
        }
        let segments = parse(path)?
            .into_iter()
            .map(|step| {
                Ok(match step {
                    Step::Move(at) => Segment::Move(scaled(at, size)?),
                    Step::Line(at) => Segment::Line(scaled(at, size)?),
                    Step::Curve([a, b, at]) => {
                        Segment::Cubic(scaled(a, size)?, scaled(b, size)?, scaled(at, size)?)
                    }
                    Step::Close => Segment::Close,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            segments,
            even_odd: false,
        })
    }
}

fn held(item: &SlideAnimation) -> bool {
    item.motion.fixed && item.motion.origin == MotionOrigin::Layout
}

impl Model {
    fn laid_out_center(&self, id: ObjectId) -> Result<Point> {
        let [a, _, b, _] = self.slide_geometry(id)?.corners_emu;
        Ok([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5])
    }

    /// Added to a path coordinate, in EMU, to obtain the displacement of its object.
    pub fn motion_offset(&self, target: ObjectId, origin: MotionOrigin) -> Result<[f64; 2]> {
        if origin == MotionOrigin::Layout {
            return Ok([0., 0.]);
        }
        let center = self.laid_out_center(target)?;
        let corner = match self.group_parent(target)? {
            Some(group) => {
                let bounds = self.slide_geometry(group)?.bounds;
                [bounds.left_emu as f64, bounds.top_emu as f64]
            }
            None => [0., 0.],
        };
        Ok([corner[0] - center[0], corner[1] - center[1]])
    }

    /// Rewrites unchanged fixed paths whose object has moved since the given state.
    pub(crate) fn hold_fixed_paths(&mut self, before: &Self) -> Result<()> {
        let mut updates = Vec::new();
        for (&slide, items) in self.deck.animations.iter() {
            if !items.iter().any(held) {
                continue;
            }
            let (Some(old), Some(size), Some(from)) = (
                before.deck.animations.get(&slide),
                self.slide_size(),
                before.slide_size(),
            ) else {
                continue;
            };
            let mut next = items.to_vec();
            for item in next.iter_mut().filter(|item| held(item)) {
                let unchanged = old.iter().any(|was| {
                    was.target == item.target
                        && was.effect == item.effect
                        && was.motion == item.motion
                });
                // A removed target is refused later, when the finished model is checked.
                if !unchanged || self.object(item.target).is_err() {
                    continue;
                }
                let place = |model: &Self, size: SlideSize| -> Result<Point> {
                    let [x, y] = model.laid_out_center(item.target)?;
                    Ok([x / size.width_emu as f64, y / size.height_emu as f64])
                };
                let start = place(before, from)?;
                let end = place(self, size)?;
                let shift = [start[0] - end[0], start[1] - end[1]];
                // Rotation about the center leaves less than half an EMU of rounding noise.
                if (shift[0] * size.width_emu as f64).abs() < 0.5
                    && (shift[1] * size.height_emu as f64).abs() < 0.5
                {
                    continue;
                }
                let AnimationEffect::Path(path) = &mut item.effect else {
                    return Err(INVALID);
                };
                *path = write(&parse(path)?, shift);
                if let Some(center) = &mut item.motion.center {
                    for (value, delta) in center.iter_mut().zip(shift) {
                        *value = (f64::from(*value) + delta * 100_000.).round() as i32;
                    }
                }
            }
            if next != items[..] {
                updates.push((slide, next));
            }
        }
        for (slide, items) in updates {
            self.deck.animations.insert(slide, items.into());
        }
        Ok(())
    }
}
