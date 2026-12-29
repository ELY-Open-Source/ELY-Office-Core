// [MS-WMF] §§2.3.2, 3.1.4.1. Record sizes are in words and handles start at zero.
use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::path::{Arc, Draw, Poly, rect};
use super::*;

fn record(data: Record<'_>) -> Result<Record<'_>> {
    let words = data.u32(0)? as usize;
    require(words >= 3 && words <= data.len() / 2)?;
    data.slice(0, words * 2)
}

fn placeable(r: Record<'_>) -> Result<Canvas> {
    let mut checksum = 0;
    for i in 0..10 {
        checksum ^= r.u16(i * 2)?;
    }
    require(checksum == r.u16(20)? && r.u32(16)? == 0)?;
    require(r.u16(22)? != 2 || r.u16(4)? == 0)?;
    let inch = u32::from(r.u16(14)?);
    let origin = r.point16(6)?;
    let size = r.point16(10)? - origin;
    require(inch > 0 && size.x > 0.0 && size.y > 0.0)?;
    let pixels = |units: f32| ((units as u32 * 96 + inch / 2) / inch).max(1);
    let (w, h) = (pixels(size.x), pixels(size.y));
    let mut map = Mapping::new(size);
    map.window = origin;
    map.dpi = Point::from_xy(inch as f32, inch as f32);
    map.device = Transform::from_scale(w as f32 / size.x, h as f32 / size.y);
    Canvas::new(w, h, map, r.u16(32)?)
}

fn standard(size: Point, handles: u16) -> Result<Canvas> {
    let (w, h) = (size.x.abs() as u32, size.y.abs() as u32);
    let map = Mapping::new(Point::from_xy(w as f32, h as f32));
    Canvas::new(w, h, map, handles)
}

fn scan(mut bytes: Record<'_>, largest: u32) -> Result<Option<Point>> {
    let mut max_words = 0;
    let mut window = None;
    let mut viewport = None;
    for _ in 0..MAX_RECORDS {
        let r = record(bytes)?;
        max_words = max_words.max(r.u32(0)?);
        bytes = bytes.tail(r.len())?;
        match r.u16(4)? {
            0 => {
                require(r.len() == 6 && bytes.len() == 0 && max_words == largest)?;
                return Ok(viewport.or(window));
            }
            0x020c if window.is_none() => window = Some(r.yx(6)?),
            0x020e if viewport.is_none() => viewport = Some(r.yx(6)?),
            _ => {}
        }
    }
    Err(ResourceLimit)
}

pub(super) fn decode(data: Record<'_>) -> Result<ImagePage> {
    let placed = data.u32(0)? == 0x9ac6_cdd7;
    let standard_data = if placed { data.tail(22)? } else { data };
    let header = standard_data.slice(0, 18)?;
    require(matches!(header.u16(0)?, 1 | 2) && header.u16(2)? == 9)?;
    support(matches!(header.u16(4)?, 0x100 | 0x300))?;
    require(
        standard_data.len().is_multiple_of(2) && header.u32(6)? as usize == standard_data.len() / 2,
    )?;
    let mut bytes = standard_data.tail(18)?;
    let size = scan(bytes, header.u32(12)?)?;
    let mut canvas = if placed {
        placeable(data)?
    } else {
        standard(size.ok_or(Unsupported)?, header.u16(10)?)?
    };
    let mut free = BinaryHeap::<Reverse<usize>>::new();
    let mut next = 0;
    while bytes.len() != 0 {
        let r = record(bytes)?;
        let kind = r.u16(4)?;
        match kind {
            0 => return canvas.finish(),
            0x012d => {
                r.exact(8)?;
                let handle = r.u16(6)?;
                if handle & 0x8000 != 0 && usize::from(handle) >= canvas.objects.len() {
                    canvas
                        .state
                        .select(Object::stock(u32::from(handle & 0x7fff))?, None);
                } else {
                    canvas.select(usize::from(handle))?;
                }
            }
            0x01f0 => {
                r.exact(8)?;
                let index = usize::from(r.u16(6)?);
                canvas.delete(index)?;
                free.push(Reverse(index));
            }
            0x02fa..=0x02fc => {
                let index = if let Some(Reverse(recycled)) = free.pop() {
                    recycled
                } else {
                    next += 1;
                    next - 1
                };
                canvas.create(index, object(kind, r)?)?;
            }
            0x0324 | 0x0325 => {
                r.exact(8 + usize::from(r.u16(6)?) * 4)?;
                let shape = if kind == 0x0324 {
                    Poly::Polygon
                } else {
                    Poly::Line
                };
                canvas.poly(shape, r.tail(8)?, true)?;
            }
            0x0538 => {
                let count = usize::from(r.u16(6)?);
                require(count > 0)?;
                let lengths = (0..count).map(|i| r.u16(8 + 2 * i).map(usize::from));
                canvas.multi_poly(r.tail(8 + count * 2)?, true, lengths, true)?;
            }
            0x0626 => return Err(ImageError::ExternalContent),
            0x0940 | 0x0b41 | 0x0d33 | 0x0f43 => dib::wmf(&mut canvas, kind, r)?,
            _ => command(&mut canvas, kind, r)?,
        }
        bytes = bytes.tail(r.len())?;
    }
    Err(InvalidData)
}

fn object(kind: u16, r: Record<'_>) -> Result<Object> {
    match kind {
        0x02fa => {
            r.exact(16)?;
            Object::pen(u32::from(r.u16(6)?), f32::from(r.short(8)?), r.color(12)?)
        }
        0x02fb => {
            require((24..=56).contains(&r.len()))?;
            Ok(Object::Font)
        }
        0x02fc => {
            r.exact(14)?;
            Object::brush(u32::from(r.u16(6)?), r.color(8)?)
        }
        _ => Err(Unsupported),
    }
}

fn command(c: &mut Canvas, kind: u16, r: Record<'_>) -> Result<()> {
    let len = match kind {
        0x001e => 6,
        0x0102 | 0x0104 | 0x0106 | 0x0107 | 0x012e if r.len() == 10 => 10,
        0x0102..=0x0108 | 0x0127 | 0x012e | 0x0149 => 8,
        0x0201 | 0x0209 | 0x020b..=0x020f | 0x0211 | 0x0213 | 0x0214 | 0x0231 => 10,
        0x0410 | 0x0412 | 0x0415 | 0x0416 | 0x0418 | 0x041b | 0x041f => 14,
        0x061c | 0x061d => 18,
        0x0817 | 0x081a | 0x0830 => 22,
        _ => return Err(Unsupported),
    };
    r.exact(len)?;
    let word = || r.u16(6).map(u32::from);
    let bounds = || rect(r.yx(len - 4)?, r.yx(len - 8)?);
    match kind {
        0x001e => c.save()?,
        0x0102 => c.state.background_mode(word()?)?,
        0x0103 => c.state.map.set_mode(word()?)?,
        0x0104 => support(word()? == 13)?,
        0x0105 => support(word()? == 1)?,
        0x0106 => c.state.fill_mode(word()?)?,
        0x0107 => c.state.stretch_mode(word()?)?,
        0x0108 | 0x012e | 0x0209 | 0x0231 => {}
        0x0127 => c.restore(i32::from(r.short(6)?))?,
        0x0149 => support(word()? == 0)?,
        0x0201 => c.state.background = r.color(6)?,
        0x020b => c.state.map.window = r.yx(6)?,
        0x020c | 0x020e => c.state.map.extent(kind == 0x020e, r.yx(6)?)?,
        0x020d => c.state.map.viewport = r.yx(6)?,
        0x020f => c.state.map.window += r.yx(6)?,
        0x0211 => c.state.map.viewport += r.yx(6)?,
        0x0213 => {
            let p = r.yx(6)?;
            let mut line = PathBuilder::new();
            line.move_to(c.state.current.x, c.state.current.y);
            line.line_to(p.x, p.y);
            c.draw(line.finish().ok_or(InvalidData)?, Draw::Stroke)?;
            c.state.current = p;
        }
        0x0214 => c.move_to(r.yx(6)?)?,
        0x0410 | 0x0412 => {
            let num = Point::from_xy(f32::from(r.short(12)?), f32::from(r.short(8)?));
            let den = Point::from_xy(f32::from(r.short(10)?), f32::from(r.short(6)?));
            c.state.map.scale(kind == 0x0412, num, den)?;
        }
        0x0415 | 0x0416 => c.clip(
            PathBuilder::from_rect(bounds()?),
            c.state.map.transform()?,
            if kind == 0x0415 { 4 } else { 1 },
        )?,
        0x0418 => c.draw(
            PathBuilder::from_oval(bounds()?).ok_or(InvalidData)?,
            Draw::Both,
        )?,
        0x041b => c.draw(PathBuilder::from_rect(bounds()?), Draw::Both)?,
        0x041f => c.pixel(r.yx(10)?, r.color(6)?)?,
        0x061c => c.round_rect(bounds()?, r.yx(6)?)?,
        0x061d => dib::pattern(c, r.yx(14)?, r.yx(10)?, r.u32(6)?)?,
        0x0817 | 0x081a | 0x0830 => {
            let arc = match kind {
                0x0817 => Arc::Open,
                0x081a => Arc::Pie,
                _ => Arc::Chord,
            };
            c.arc(bounds()?, r.yx(10)?, r.yx(6)?, arc)?;
        }
        _ => return Err(Unsupported),
    }
    Ok(())
}
