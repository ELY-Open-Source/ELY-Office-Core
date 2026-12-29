// [MS-EMF] §§2.2.9, 2.3.4. Bounds include the last row and column.
use super::path::{Arc, Draw, Poly, rect};
use super::*;

fn record(data: Record<'_>) -> Result<Record<'_>> {
    let size = data.u32(4)? as usize;
    require(size >= 8 && size.is_multiple_of(4))?;
    data.slice(0, size)
}

fn dimension(lo: i32, hi: i32) -> Result<u32> {
    let size = i64::from(hi) - i64::from(lo) + 1;
    require(size > 0)?;
    size.try_into().map_err(|_| ResourceLimit)
}

fn header(r: Record<'_>) -> Result<Canvas> {
    require(r.len() >= 88 && r.u32(0)? == 1 && r.u32(40)? == 0x464d_4520)?;
    support(r.u32(44)? == 0x10000)?;
    let chars = r.u32(60)? as usize;
    let fixed = if chars > 0 {
        let offset = r.u32(64)? as usize;
        require(offset >= 88 && offset.is_multiple_of(2))?;
        let description = r.slice(offset, chars * 2)?;
        require(description.u16(description.len() - 2)? == 0)?;
        offset
    } else {
        r.len()
    };
    if fixed >= 100 {
        support(r.u32(88)? == 0 && r.u32(96)? == 0)?;
    }
    let width = dimension(r.int(8)?, r.int(16)?)?;
    let height = dimension(r.int(12)?, r.int(20)?)?;
    let origin = r.point(8)?;
    let mut map = Mapping::new(Point::from_xy(width as f32, height as f32));
    map.mode = 1;
    map.device = Transform::from_translate(-origin.x, -origin.y);
    let pixels = r.point(72)?;
    let mm = r.point(80)?;
    if pixels.x > 0.0 && pixels.y > 0.0 && mm.x > 0.0 && mm.y > 0.0 {
        map.dpi = Point::from_xy(pixels.x * 25.4 / mm.x, pixels.y * 25.4 / mm.y);
    }
    Canvas::new(width, height, map, r.u16(56)?)
}

fn eof(r: Record<'_>, palette: u32) -> Result<()> {
    require(r.len() >= 20 && r.u32(8)? == palette && r.u32(r.len() - 4)? as usize == r.len())?;
    if palette != 0 {
        let offset = r.u32(12)? as usize;
        require(offset >= 16)?;
        r.slice(0, r.len() - 4)?
            .slice(offset, palette as usize * 4)?;
    }
    Ok(())
}

fn group(r: Record<'_>, depth: &mut usize) -> Result<()> {
    let size = r.u32(8)? as usize;
    r.exact(12 + size.next_multiple_of(4))?;
    require(size >= 4)?;
    support(r.u32(12)? == 0x4349_4447)?;
    match r.u32(16)? {
        2 => {
            let chars = r.u32(36)? as usize;
            require(size == 28 + chars * 2)?;
            if chars != 0 {
                require(r.u16(38 + chars * 2)? == 0)?;
            }
            *depth += 1;
        }
        3 => {
            require(size == 8 && *depth > 0)?;
            *depth -= 1;
        }
        _ => return Err(Unsupported),
    }
    Ok(())
}

pub(super) fn decode(data: Record<'_>) -> Result<ImagePage> {
    let first = record(data)?;
    data.exact(first.u32(48)? as usize)?;
    let count = first.u32(52)? as usize;
    require(count >= 2 && count <= (data.len() - first.len()) / 8 + 1)?;
    if count > MAX_RECORDS {
        return Err(ResourceLimit);
    }
    let mut canvas = header(first)?;
    let mut rest = data.tail(first.len())?;
    let mut groups = 0;
    for i in 1..count {
        let r = record(rest)?;
        let kind = r.u32(0)?;
        rest = rest.tail(r.len())?;
        if kind == 14 {
            require(i + 1 == count && rest.len() == 0 && groups == 0)?;
            eof(r, first.u32(68)?)?;
            return canvas.finish();
        }
        match kind {
            1 => return Err(InvalidData),
            2..=8 | 85..=91 => poly(&mut canvas, kind, r)?,
            37..=40 | 82 | 95 => object(&mut canvas, kind, r)?,
            70 => group(r, &mut groups)?,
            75 => region(&mut canvas, r)?,
            76 | 77 | 80 | 81 | 114 => dib::emf(&mut canvas, kind, r)?,
            99 | 105 | 106 | 110 | 112 | 113 | 119 | 121 | 122 => {
                return Err(ImageError::ExternalContent);
            }
            _ => command(&mut canvas, kind, r)?,
        }
    }
    Err(InvalidData)
}

fn poly(c: &mut Canvas, kind: u32, r: Record<'_>) -> Result<()> {
    let short = kind >= 85;
    let kind = if short { kind - 83 } else { kind };
    let step = if short { 4 } else { 8 };
    let count = r.u32(24)? as usize;
    if kind >= 7 {
        let total = r.u32(28)? as usize;
        require(count > 0 && count <= total / 2)?;
        let offset = 32 + count * 4;
        r.exact(offset + total * step)?;
        let lengths = (0..count).map(|i| r.u32(32 + i * 4).map(|n| n as usize));
        return c.multi_poly(r.tail(offset)?, short, lengths, kind == 8);
    }
    r.exact(28 + count * step)?;
    let shape = match kind {
        2 => Poly::Bezier,
        3 => Poly::Polygon,
        4 => Poly::Line,
        5 => Poly::BezierTo,
        6 => Poly::LineTo,
        _ => return Err(InvalidData),
    };
    c.poly(shape, r.tail(28)?, short)
}

fn object(c: &mut Canvas, kind: u32, r: Record<'_>) -> Result<()> {
    let handle = r.u32(8)?;
    require(handle != 0)?;
    let index = handle as usize;
    let item = match kind {
        37 => {
            r.exact(12)?;
            if handle & 0x8000_0000 != 0 {
                c.state.select(Object::stock(handle & 0x7fff_ffff)?, None);
                return Ok(());
            }
            return c.select(index);
        }
        38 => {
            r.exact(28)?;
            Object::pen(r.u32(12)?, r.int(16)? as f32, r.color(24)?)?
        }
        39 => {
            r.exact(24)?;
            Object::brush(r.u32(12)?, r.color(16)?)?
        }
        40 => {
            r.exact(12)?;
            return c.delete(index);
        }
        82 => {
            require(r.len() >= 104)?;
            Object::Font
        }
        95 => {
            require(r.len() >= 52)?;
            support(r.u32(16)? == 0 && r.u32(24)? == 0 && r.u32(48)? == 0)?;
            let style = r.u32(28)?;
            support(r.u32(36)? == 0 || style & 15 == 5)?;
            let width = if style & 0x10000 == 0 {
                0.0
            } else {
                r.u32(32)? as f32
            };
            Object::pen(style, width, r.color(40)?)?
        }
        _ => return Err(Unsupported),
    };
    c.create(index, item)
}

pub(super) fn xform(r: Record<'_>, start: usize) -> Result<Transform> {
    let f = |i| r.u32(start + i).map(f32::from_bits);
    checked_transform(Transform::from_row(
        f(0)?,
        f(4)?,
        f(8)?,
        f(12)?,
        f(16)?,
        f(20)?,
    ))
}

fn modify_transform(c: &mut Canvas, r: Record<'_>) -> Result<()> {
    let world = c.state.map.world;
    c.state.map.world = checked_transform(match r.u32(32)? {
        1 => Transform::identity(),
        2 => world.pre_concat(xform(r, 8)?),
        3 => world.post_concat(xform(r, 8)?),
        4 => xform(r, 8)?,
        _ => return Err(InvalidData),
    })?;
    Ok(())
}

fn region(c: &mut Canvas, r: Record<'_>) -> Result<()> {
    let len = r.u32(8)? as usize;
    r.exact(16 + len)?;
    let mode = r.u32(12)?;
    if len == 0 {
        require(mode == 5)?;
        c.state.clip = None;
        return Ok(());
    }
    let count = r.u32(24)? as usize;
    require(r.u32(16)? == 32 && r.u32(20)? == 1 && len == 32 + count * 16)?;
    require(r.u32(28)? as usize >= count * 16)?;
    c.points(count * 4)?;
    let mut path = PathBuilder::new();
    for i in 0..count {
        let start = 48 + i * 16;
        path.push_rect(rect(r.point(start)?, r.point(start + 8)?)?);
    }
    c.clip(path.finish().ok_or(InvalidData)?, c.state.map.device, mode)
}

fn command(c: &mut Canvas, kind: u32, r: Record<'_>) -> Result<()> {
    r.exact(match kind {
        33 | 59..=61 | 68 => 8,
        16..=22 | 24 | 25 | 34 | 57 | 58 | 67 | 98 | 115 => 12,
        9..=13 | 27 | 54 => 16,
        15 => 20,
        29..=32 | 42 | 43 | 62..=64 => 24,
        35 | 44 => 32,
        36 => 36,
        45..=47 => 40,
        _ => return Err(Unsupported),
    })?;
    let bounds = || rect(r.point(8)?, r.point(16)?);
    match kind {
        9 | 11 => c.state.map.extent(kind == 11, r.point(8)?)?,
        10 => c.state.map.window = r.point(8)?,
        12 => c.state.map.viewport = r.point(8)?,
        13 | 16 | 22 | 24 => {}
        15 => c.pixel(r.point(8)?, r.color(16)?)?,
        17 => c.state.map.set_mode(r.u32(8)?)?,
        18 => c.state.background_mode(r.u32(8)?)?,
        19 => c.state.fill_mode(r.u32(8)?)?,
        20 => support(r.u32(8)? == 13)?,
        21 => c.state.stretch_mode(r.u32(8)?)?,
        25 => c.state.background = r.color(8)?,
        27 => c.move_to(r.point(8)?)?,
        29 | 30 => c.clip(
            PathBuilder::from_rect(bounds()?),
            c.state.map.transform()?,
            if kind == 29 { 4 } else { 1 },
        )?,
        31 | 32 => {
            let num = Point::from_xy(r.int(8)? as f32, r.int(16)? as f32);
            let den = Point::from_xy(r.int(12)? as f32, r.int(20)? as f32);
            c.state.map.scale(kind == 31, num, den)?;
        }
        33 => c.save()?,
        34 => c.restore(r.int(8)?)?,
        35 => c.state.map.world = xform(r, 8)?,
        36 => modify_transform(c, r)?,
        42 => c.draw(
            PathBuilder::from_oval(bounds()?).ok_or(InvalidData)?,
            Draw::Both,
        )?,
        43 => c.draw(PathBuilder::from_rect(bounds()?), Draw::Both)?,
        44 => c.round_rect(bounds()?, r.point(24)?)?,
        45..=47 => {
            let arc = match kind {
                45 => Arc::Open,
                46 => Arc::Chord,
                _ => Arc::Pie,
            };
            c.arc(bounds()?, r.point(24)?, r.point(32)?, arc)?;
        }
        54 => c.poly(Poly::LineTo, r.tail(8)?, false)?,
        57 => {
            require(matches!(r.u32(8)?, 1 | 2))?;
            c.state.clockwise = r.u32(8)? == 2;
        }
        58 => {
            let value = r.u32(8)?;
            let limit = if value < 0x3f80_0000 {
                value as f32
            } else {
                f32::from_bits(value)
            };
            require((1.0..=65536.0).contains(&limit))?;
            c.state.miter = limit;
        }
        59 => c.begin_path()?,
        60 => c.end_path()?,
        61 => c.close_figure()?,
        62 => c.paint_path(Draw::Fill)?,
        63 => c.paint_path(Draw::Both)?,
        64 => c.paint_path(Draw::Stroke)?,
        67 => {
            let path = c.ready.take().ok_or(InvalidData)?;
            c.clip(path, c.path_transform, r.u32(8)?)?;
        }
        68 => {
            c.path = None;
            c.ready = None;
        }
        98 => support(r.u32(8)? == 1)?,
        115 => support(r.u32(8)? == 0)?,
        _ => return Err(Unsupported),
    }
    Ok(())
}
