use super::{ModelError, Result, SlideSize, VectorPath};
use crate::Segment;

const INVALID: ModelError = ModelError::InvalidAnimation;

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

fn scaled([x, y]: [f64; 2], size: SlideSize) -> Result<[i64; 2]> {
    let x = x * size.width_emu as f64;
    let y = y * size.height_emu as f64;
    if x.abs().max(y.abs()) > (1u64 << 52) as f64 {
        return Err(INVALID);
    }
    Ok([x.round() as i64, y.round() as i64])
}

impl VectorPath {
    /// Coordinates in a motion path refer to fractions of the two slide dimensions.
    pub fn motion(mut path: &str, size: SlideSize) -> Result<Self> {
        if path.len() > 1 << 20 {
            return Err(ModelError::ResourceLimit);
        }
        if size.width_emu == 0 || size.height_emu == 0 {
            return Err(INVALID);
        }
        let mut current = [0., 0.];
        let mut origin = None;
        let mut segments = Vec::new();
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
            if segments.len() >= 65536 {
                return Err(ModelError::ResourceLimit);
            }
            let mut pair = || -> Result<[f64; 2]> {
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
                    segments.push(Segment::Move(scaled(current, size)?));
                    command = if command == b'M' { b'L' } else { b'l' };
                }
                b'L' if origin.is_some() => {
                    current = pair()?;
                    segments.push(Segment::Line(scaled(current, size)?));
                    edges += 1;
                }
                b'C' if origin.is_some() => {
                    let a = scaled(pair()?, size)?;
                    let b = scaled(pair()?, size)?;
                    current = pair()?;
                    segments.push(Segment::Cubic(a, b, scaled(current, size)?));
                    edges += 1;
                }
                b'Z' => {
                    current = origin.take().ok_or(INVALID)?;
                    segments.push(Segment::Close);
                    command = b' ';
                }
                b'E' => break,
                _ => return Err(INVALID),
            }
        }
        if edges == 0 {
            return Err(INVALID);
        }
        Ok(Self {
            segments,
            even_odd: false,
        })
    }
}
