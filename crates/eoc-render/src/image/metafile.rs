mod dib;
mod emf;
mod path;
mod wmf;

use std::rc::Rc;

use tiny_skia::{
    FillRule, IntSize, LineCap, LineJoin, Mask, Path, PathBuilder, Pixmap, Point, Rect, Transform,
};

use eoc_model::memory::{Category, pledge, scratch};

use super::{ImageError, ImageFormat, ImagePage, pixel_bytes};
use ImageError::{InvalidData, ResourceLimit, Unsupported};

type Result<T> = std::result::Result<T, ImageError>;
type Rgb = [u8; 3];

const MAX_RECORDS: usize = 100_000;
const MAX_POINTS: usize = 262_144;
const MAX_COORDINATE: f32 = 8_388_608.0;

pub(super) fn decode(data: &[u8], format: ImageFormat) -> Result<ImagePage> {
    match format {
        ImageFormat::Emf => emf::decode(Record(data)),
        ImageFormat::Wmf => wmf::decode(Record(data)),
        _ => Err(Unsupported),
    }
}

fn require(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(InvalidData)
}

fn support(condition: bool) -> Result<()> {
    condition.then_some(()).ok_or(Unsupported)
}

#[derive(Clone, Copy)]
struct Record<'a>(&'a [u8]);

impl<'a> Record<'a> {
    fn len(self) -> usize {
        self.0.len()
    }

    fn exact(self, size: usize) -> Result<()> {
        require(self.len() == size)
    }

    fn slice(self, offset: usize, size: usize) -> Result<Self> {
        let end = offset.checked_add(size).ok_or(InvalidData)?;
        self.0.get(offset..end).map(Self).ok_or(InvalidData)
    }

    fn tail(self, offset: usize) -> Result<Self> {
        self.0.get(offset..).map(Self).ok_or(InvalidData)
    }

    fn bytes<const N: usize>(self, offset: usize) -> Result<[u8; N]> {
        self.slice(offset, N)?.0.try_into().map_err(|_| InvalidData)
    }

    fn u16(self, offset: usize) -> Result<u16> {
        Ok(u16::from_le_bytes(self.bytes(offset)?))
    }

    fn short(self, offset: usize) -> Result<i16> {
        Ok(i16::from_le_bytes(self.bytes(offset)?))
    }

    fn u32(self, offset: usize) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(offset)?))
    }

    fn int(self, offset: usize) -> Result<i32> {
        Ok(i32::from_le_bytes(self.bytes(offset)?))
    }

    fn color(self, offset: usize) -> Result<Rgb> {
        let [r, g, b, reserved] = self.bytes(offset)?;
        support(reserved == 0)?;
        Ok([r, g, b])
    }

    fn point(self, offset: usize) -> Result<Point> {
        Ok(Point::from_xy(
            self.int(offset)? as f32,
            self.int(offset + 4)? as f32,
        ))
    }

    fn point16(self, offset: usize) -> Result<Point> {
        Ok(Point::from_xy(
            f32::from(self.short(offset)?),
            f32::from(self.short(offset + 2)?),
        ))
    }

    fn yx(self, offset: usize) -> Result<Point> {
        let p = self.point16(offset)?;
        Ok(Point::from_xy(p.y, p.x))
    }
}

#[derive(Clone, Copy)]
struct Mapping {
    window: Point,
    window_size: Point,
    viewport: Point,
    viewport_size: Point,
    device: Transform,
    world: Transform,
    dpi: Point,
    mode: u32,
}

impl Mapping {
    fn new(size: Point) -> Self {
        Self {
            window: Point::zero(),
            window_size: size,
            viewport: Point::zero(),
            viewport_size: size,
            device: Transform::identity(),
            world: Transform::identity(),
            dpi: Point::from_xy(96.0, 96.0),
            mode: 8,
        }
    }

    fn set_mode(&mut self, mode: u32) -> Result<()> {
        require((1..=8).contains(&mode))?;
        self.mode = mode;
        Ok(())
    }

    fn extent(&mut self, viewport: bool, size: Point) -> Result<()> {
        require(size.x != 0.0 && size.y != 0.0 && size.x.is_finite() && size.y.is_finite())?;
        if self.mode >= 7 {
            if viewport {
                self.viewport_size = size;
            } else {
                self.window_size = size;
            }
        }
        Ok(())
    }

    fn scale(&mut self, viewport: bool, num: Point, den: Point) -> Result<()> {
        require(den.x != 0.0 && den.y != 0.0)?;
        let p = if viewport {
            self.viewport_size
        } else {
            self.window_size
        };
        self.extent(
            viewport,
            Point::from_xy(p.x * num.x / den.x, p.y * num.y / den.y),
        )
    }

    fn transform(&self) -> Result<Transform> {
        let (sx, sy) = match self.mode {
            1 => (1.0, 1.0),
            2..=6 => {
                let units = [254.0, 2540.0, 100.0, 1000.0, 1440.0][self.mode as usize - 2];
                (self.dpi.x / units, -self.dpi.y / units)
            }
            _ => {
                let x = self.viewport_size.x / self.window_size.x;
                let y = self.viewport_size.y / self.window_size.y;
                if self.mode == 7 {
                    let scale = x.abs().min(y.abs());
                    (scale.copysign(x), scale.copysign(y))
                } else {
                    (x, y)
                }
            }
        };
        let page = Transform::from_row(
            sx,
            0.0,
            0.0,
            sy,
            self.viewport.x - self.window.x * sx,
            self.viewport.y - self.window.y * sy,
        );
        checked_transform(self.world.post_concat(page).post_concat(self.device))
    }
}

fn checked_transform(t: Transform) -> Result<Transform> {
    let determinant = f64::from(t.sx) * f64::from(t.sy) - f64::from(t.kx) * f64::from(t.ky);
    require(t.is_finite() && determinant != 0.0 && t.invert().is_some_and(|i| i.is_finite()))?;
    if [t.sx, t.sy, t.kx, t.ky, t.tx, t.ty]
        .iter()
        .any(|x| x.abs() > MAX_COORDINATE)
    {
        return Err(ResourceLimit);
    }
    Ok(t)
}

#[derive(Clone, Copy)]
struct Pen {
    color: Rgb,
    width: f32,
    cap: LineCap,
    join: LineJoin,
    dash: u32,
}

#[derive(Clone, Copy)]
enum Object {
    Brush(Option<Rgb>),
    Pen(Option<Pen>),
    Font,
}

impl Object {
    fn brush(style: u32, rgb: Rgb) -> Result<Self> {
        match style {
            0 => Ok(Self::Brush(Some(rgb))),
            1 => Ok(Self::Brush(None)),
            _ => Err(Unsupported),
        }
    }

    fn pen(style: u32, width: f32, color: Rgb) -> Result<Self> {
        support(style & !0x1_330f == 0)?;
        let dash = style & 15;
        if dash == 5 {
            return Ok(Self::Pen(None));
        }
        support(matches!(dash, 0..=4 | 8))?;
        let cap = match style & 0x300 {
            0 => LineCap::Round,
            0x100 => LineCap::Square,
            0x200 => LineCap::Butt,
            _ => return Err(InvalidData),
        };
        let join = match style & 0x3000 {
            0 => LineJoin::Round,
            0x1000 => LineJoin::Bevel,
            0x2000 => LineJoin::Miter,
            _ => return Err(InvalidData),
        };
        Ok(Self::Pen(Some(Pen {
            color,
            width: width.abs(),
            cap,
            join,
            dash,
        })))
    }

    fn stock(index: u32) -> Result<Self> {
        match index {
            0 | 18 => Self::brush(0, [255; 3]),
            1 => Self::brush(0, [192; 3]),
            2 => Self::brush(0, [128; 3]),
            3 => Self::brush(0, [64; 3]),
            4 => Self::brush(0, [0; 3]),
            5 => Ok(Self::Brush(None)),
            6 => Self::pen(0, 0.0, [255; 3]),
            7 | 19 => Self::pen(0, 0.0, [0; 3]),
            8 => Ok(Self::Pen(None)),
            10..=14 | 16 | 17 => Ok(Self::Font),
            _ => Err(Unsupported),
        }
    }
}

#[derive(Clone)]
struct State {
    map: Mapping,
    current: Point,
    pen: Option<Pen>,
    pen_handle: Option<usize>,
    brush: Option<Rgb>,
    brush_handle: Option<usize>,
    fill_rule: FillRule,
    clip: Option<Rc<Mask>>,
    background: Rgb,
    opaque: bool,
    stretch: u32,
    clockwise: bool,
    miter: f32,
}

impl State {
    fn select(&mut self, object: Object, index: Option<usize>) {
        match object {
            Object::Pen(pen) => {
                self.pen = pen;
                self.pen_handle = index;
            }
            Object::Brush(brush) => {
                self.brush = brush;
                self.brush_handle = index;
            }
            Object::Font => {}
        }
    }

    fn fill_mode(&mut self, mode: u32) -> Result<()> {
        self.fill_rule = match mode {
            1 => FillRule::EvenOdd,
            2 => FillRule::Winding,
            _ => return Err(InvalidData),
        };
        Ok(())
    }

    fn background_mode(&mut self, mode: u32) -> Result<()> {
        require(matches!(mode, 1 | 2))?;
        self.opaque = mode == 2;
        Ok(())
    }

    fn stretch_mode(&mut self, mode: u32) -> Result<()> {
        require((1..=4).contains(&mode))?;
        self.stretch = mode;
        Ok(())
    }
}

struct Canvas {
    pixels: Pixmap,
    state: State,
    saved: Vec<State>,
    objects: Vec<Option<Object>>,
    path: Option<PathBuilder>,
    ready: Option<Path>,
    path_transform: Transform,
    points_left: usize,
    work_left: u64,
    mask_bytes_left: usize,
}

fn pixmap(width: u32, height: u32) -> Result<Pixmap> {
    let len = pixel_bytes(width, height)?;
    let size = IntSize::from_wh(width, height).ok_or(InvalidData)?;
    let (mut data, room) = scratch(Category::Decode, len)?;
    pledge(room);
    data.resize(len, 0);
    Pixmap::from_vec(data, size).ok_or(ResourceLimit)
}

impl Canvas {
    fn new(width: u32, height: u32, map: Mapping, handles: u16) -> Result<Self> {
        let mut state = State {
            map,
            current: Point::zero(),
            pen: None,
            pen_handle: None,
            brush: Some([255; 3]),
            brush_handle: None,
            fill_rule: FillRule::EvenOdd,
            clip: None,
            background: [255; 3],
            opaque: true,
            stretch: 1,
            clockwise: false,
            miter: 10.0,
        };
        state.select(Object::stock(7)?, None);
        Ok(Self {
            pixels: pixmap(width, height)?,
            state,
            saved: Vec::new(),
            objects: vec![None; usize::from(handles)],
            path: None,
            ready: None,
            path_transform: Transform::identity(),
            points_left: MAX_POINTS,
            work_left: 512 * 1024 * 1024,
            mask_bytes_left: 128 * 1024 * 1024,
        })
    }

    fn save(&mut self) -> Result<()> {
        if self.saved.len() == 256 {
            return Err(ResourceLimit);
        }
        self.saved.push(self.state.clone());
        Ok(())
    }

    fn restore(&mut self, level: i32) -> Result<()> {
        let index = if level < 0 {
            self.saved.len().checked_sub(level.unsigned_abs() as usize)
        } else {
            (level as usize).checked_sub(1)
        }
        .ok_or(InvalidData)?;
        self.state = self.saved.get(index).ok_or(InvalidData)?.clone();
        self.saved.truncate(index);
        Ok(())
    }

    fn create(&mut self, index: usize, object: Object) -> Result<()> {
        let slot = self.objects.get_mut(index).ok_or(InvalidData)?;
        require(slot.is_none())?;
        *slot = Some(object);
        Ok(())
    }

    fn select(&mut self, index: usize) -> Result<()> {
        let object = self
            .objects
            .get(index)
            .copied()
            .flatten()
            .ok_or(InvalidData)?;
        self.state.select(object, Some(index));
        Ok(())
    }

    fn delete(&mut self, index: usize) -> Result<()> {
        self.objects
            .get_mut(index)
            .and_then(Option::take)
            .ok_or(InvalidData)?;
        for state in self.saved.iter_mut().chain([&mut self.state]) {
            if state.pen_handle == Some(index) {
                state.select(Object::stock(7)?, None);
            }
            if state.brush_handle == Some(index) {
                state.select(Object::stock(0)?, None);
            }
        }
        Ok(())
    }

    fn points(&mut self, count: usize) -> Result<()> {
        self.points_left = self.points_left.checked_sub(count).ok_or(ResourceLimit)?;
        Ok(())
    }

    fn work(&mut self, count: u64) -> Result<()> {
        self.work_left = self.work_left.checked_sub(count).ok_or(ResourceLimit)?;
        Ok(())
    }

    fn finish(self) -> Result<ImagePage> {
        require(self.path.is_none())?;
        Ok(ImagePage {
            width: self.pixels.width(),
            height: self.pixels.height(),
            rgba: self.pixels.take_demultiplied(),
        })
    }
}

#[cfg(test)]
mod tests;
