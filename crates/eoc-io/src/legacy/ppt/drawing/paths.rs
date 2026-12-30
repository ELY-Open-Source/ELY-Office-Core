//! MS-ODRAW §§2.2.51, 2.2.53, 2.3.6, 2.4.30. Paths use local EMU coordinates.
use eoc_model::{Segment, Shape, SlideRect, VectorPath};

use super::super::records::{u16_at, u32_at};
use super::super::{Error, Result, Work};
use super::properties::Properties;
use Error::InvalidPackage as Invalid;

type Point = [i64; 2];

fn path(segments: Vec<Segment>) -> Shape {
    Shape::Path(VectorPath {
        segments,
        even_odd: false,
    })
}

fn polygon(points: [Point; 3], last: Option<Point>) -> Shape {
    let [a, b, c] = points;
    let mut segments = vec![Segment::Move(a), Segment::Line(b), Segment::Line(c)];
    if let Some(d) = last {
        segments.push(Segment::Line(d));
    }
    segments.push(Segment::Close);
    path(segments)
}

pub(super) fn shape(
    preset: u16,
    props: &Properties<'_>,
    bounds: &mut SlideRect,
    work: &mut Work,
) -> Result<Option<Shape>> {
    if let Some(vertices) = props.bytes(0x145) {
        return custom(vertices, props, *bounds, work);
    }
    let (w, h) = (bounds.width_emu as i64, bounds.height_emu as i64);
    Ok(match preset {
        1 => Some(Shape::Rectangle),
        3 => Some(Shape::Ellipse),
        4 => Some(polygon(
            [[w / 2, 0], [w, h / 2], [w / 2, h]],
            Some([0, h / 2]),
        )),
        5 => Some(polygon([[w / 2, 0], [w, h], [0, h]], None)),
        6 => Some(polygon([[0, 0], [w, h], [0, h]], None)),
        0x14 | 0x20 if w > 0 || h > 0 => {
            // Keep horizontal and vertical centerlines on their original coordinates.
            let thickness = i64::from(props.get(0x1cb).unwrap_or(0x2535));
            let mut start = [0, 0];
            if w == 0 {
                start[0] = thickness / 2;
                bounds.left_emu -= start[0];
                bounds.width_emu = thickness as u64;
            }
            if h == 0 {
                start[1] = thickness / 2;
                bounds.top_emu -= start[1];
                bounds.height_emu = thickness as u64;
            }
            let end = [start[0] + w, start[1] + h];
            Some(path(vec![Segment::Move(start), Segment::Line(end)]))
        }
        0xca => Some(Shape::TextBox(String::new())),
        _ => None,
    })
}

fn array(bytes: &[u8]) -> Result<(usize, &[u8])> {
    let len = usize::from(u16_at(bytes, 0)?);
    let cap = usize::from(u16_at(bytes, 2)?);
    let stride = match u16_at(bytes, 4)? {
        0xfff0 => 4,
        n => usize::from(n),
    };
    let data = &bytes[6..];
    if len > cap || len * stride != data.len() || stride == 0 {
        return Err(Invalid);
    }
    Ok((stride, data))
}

fn scale(x: i32, start: i32, end: i32, length: u64) -> Option<i64> {
    if (i32::MIN..=i32::MIN + 127).contains(&x) || end <= start {
        return None;
    }
    let n = (i128::from(x) - i128::from(start)) * i128::from(length);
    let d = i128::from(end) - i128::from(start);
    i64::try_from((n + n.signum() * (d / 2)) / d).ok()
}

fn custom(
    vertices: &[u8],
    props: &Properties<'_>,
    bounds: SlideRect,
    work: &mut Work,
) -> Result<Option<Shape>> {
    let (stride, data) = array(vertices)?;
    if !matches!(stride, 4 | 8) || data.is_empty() {
        return Ok(None);
    }
    let mut points = Vec::new();
    let left = props.get(0x140).unwrap_or(0) as i32;
    let top = props.get(0x141).unwrap_or(0) as i32;
    let right = props.get(0x142).unwrap_or(21600) as i32;
    let bottom = props.get(0x143).unwrap_or(21600) as i32;
    work.charge(
        data.len() / stride * (std::mem::size_of::<Point>() + std::mem::size_of::<Segment>()),
    )?;
    for point in data.chunks_exact(stride) {
        work.count()?;
        let (x, y) = if stride == 4 {
            (
                i32::from(u16_at(point, 0)? as i16),
                i32::from(u16_at(point, 2)? as i16),
            )
        } else {
            (u32_at(point, 0)? as i32, u32_at(point, 4)? as i32)
        };
        let Some(x) = scale(x, left, right, bounds.width_emu) else {
            return Ok(None);
        };
        let Some(y) = scale(y, top, bottom, bounds.height_emu) else {
            return Ok(None);
        };
        points.push([x, y]);
    }
    let mut points = points.into_iter();
    let mut segments = Vec::new();
    if let Some(data) = props.bytes(0x146).filter(|data| !data.is_empty()) {
        let (width, data) = array(data)?;
        if width != 2 {
            return Ok(None);
        }
        let mut open = false;
        for &code in data.as_chunks::<2>().0 {
            work.count()?;
            let word = u16::from_le_bytes(code);
            let count = word & 0x1fff;
            match word >> 13 {
                0 if open => {
                    for _ in 0..count {
                        segments.push(Segment::Line(points.next().ok_or(Invalid)?));
                    }
                }
                1 if open => {
                    for _ in 0..count {
                        segments.push(Segment::Cubic(
                            points.next().ok_or(Invalid)?,
                            points.next().ok_or(Invalid)?,
                            points.next().ok_or(Invalid)?,
                        ));
                    }
                }
                2 if count == 0 => {
                    segments.push(Segment::Move(points.next().ok_or(Invalid)?));
                    open = true;
                }
                3 if open && count == 1 => {
                    segments.push(Segment::Close);
                    open = false;
                }
                4 if count == 0 => open = false,
                _ => return Ok(None),
            }
        }
        if points.next().is_some() {
            return Ok(None);
        }
    } else {
        segments.push(Segment::Move(points.next().ok_or(Invalid)?));
        let mode = props.get(0x144).unwrap_or(1);
        match mode {
            0 | 1 => segments.extend(points.map(Segment::Line)),
            2 | 3 => {
                while let Some(a) = points.next() {
                    segments.push(Segment::Cubic(
                        a,
                        points.next().ok_or(Invalid)?,
                        points.next().ok_or(Invalid)?,
                    ));
                }
            }
            _ => return Ok(None),
        }
        if matches!(mode, 1 | 3) {
            segments.push(Segment::Close);
        }
    }
    let edge = segments
        .iter()
        .any(|s| matches!(s, Segment::Line(_) | Segment::Cubic(..)));
    Ok(edge.then(|| path(segments)))
}
