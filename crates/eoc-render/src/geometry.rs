use crate::RenderError;

pub use eoc_model::{
    EMU_PER_LOGICAL_PX, EMU_PER_PT, EMU_PER_TWIP, TWIPS_PER_INCH, TWIPS_PER_LOGICAL_PX,
};

pub const DEFAULT_TILE_TWIPS: i32 = 3840;
pub const MAX_EMU: u64 = 1 << 52;

/// Far above rounding noise in 32-bit shaders and far below one visible sample.
pub(crate) const TIE: f64 = 1. / 1024.;

/// The sample that covers a position. On the border of two samples every backend takes the later.
pub fn nearest(position: f64) -> f64 {
    (position + TIE).floor()
}

// Layout and hit coordinates are continuous EMUs. Original integer dimensions stay in the model.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DevicePoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Point {
    pub fn from_emu(x: i64, y: i64) -> Result<Self, RenderError> {
        if x.unsigned_abs() > MAX_EMU || y.unsigned_abs() > MAX_EMU {
            return Err(RenderError::InvalidGeometry);
        }
        Ok(Self {
            x: x as f64,
            y: y as f64,
        })
    }

    pub fn from_twips(x: i32, y: i32) -> Self {
        Self {
            x: (i64::from(x) * EMU_PER_TWIP) as f64,
            y: (i64::from(y) * EMU_PER_TWIP) as f64,
        }
    }

    pub fn to_twips(self) -> Result<(i32, i32), RenderError> {
        fn convert(value: f64) -> Result<i32, RenderError> {
            let twips = (value / EMU_PER_TWIP as f64).round();
            if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&twips) {
                return Err(RenderError::InvalidGeometry);
            }
            Ok(twips as i32)
        }
        Ok((convert(self.x)?, convert(self.y)?))
    }

    pub fn from_points(x: f64, y: f64) -> Result<Self, RenderError> {
        let point = Self {
            x: x * EMU_PER_PT as f64,
            y: y * EMU_PER_PT as f64,
        };
        point.validate()?;
        Ok(point)
    }

    pub fn from_logical_px(x: f64, y: f64) -> Result<Self, RenderError> {
        let point = Self {
            x: x * EMU_PER_LOGICAL_PX as f64,
            y: y * EMU_PER_LOGICAL_PX as f64,
        };
        point.validate()?;
        Ok(point)
    }

    pub fn to_logical_px(self) -> Result<(f64, f64), RenderError> {
        self.validate()?;
        Ok((
            self.x / EMU_PER_LOGICAL_PX as f64,
            self.y / EMU_PER_LOGICAL_PX as f64,
        ))
    }

    pub(crate) fn validate(self) -> Result<(), RenderError> {
        if self.x.abs() <= MAX_EMU as f64 && self.y.abs() <= MAX_EMU as f64 {
            Ok(())
        } else {
            Err(RenderError::InvalidGeometry)
        }
    }
}

impl Rect {
    pub fn from_emu(left: i64, top: i64, width: u64, height: u64) -> Result<Self, RenderError> {
        let min = Point::from_emu(left, top)?;
        let max = Point::from_emu(
            left.checked_add_unsigned(width)
                .ok_or(RenderError::InvalidGeometry)?,
            top.checked_add_unsigned(height)
                .ok_or(RenderError::InvalidGeometry)?,
        )?;
        let rect = Self {
            left: min.x,
            top: min.y,
            right: max.x,
            bottom: max.y,
        };
        rect.validate()?;
        Ok(rect)
    }

    pub fn validate(self) -> Result<(), RenderError> {
        if !(self.left < self.right && self.top < self.bottom) {
            return Err(RenderError::InvalidGeometry);
        }
        Point {
            x: self.left,
            y: self.top,
        }
        .validate()?;
        Point {
            x: self.right,
            y: self.bottom,
        }
        .validate()
    }

    pub fn contains(self, point: Point) -> bool {
        (self.left..self.right).contains(&point.x) && (self.top..self.bottom).contains(&point.y)
    }

    pub(crate) fn center(self) -> Point {
        Point {
            x: self.left.midpoint(self.right),
            y: self.top.midpoint(self.bottom),
        }
    }

    pub(crate) fn corners(self) -> [Point; 4] {
        [
            Point {
                x: self.left,
                y: self.top,
            },
            Point {
                x: self.right,
                y: self.top,
            },
            Point {
                x: self.right,
                y: self.bottom,
            },
            Point {
                x: self.left,
                y: self.bottom,
            },
        ]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rotation {
    sin: f64,
    cos: f64,
}

impl Rotation {
    pub fn new(angle: i32) -> Self {
        const QUARTER: i32 = 90 * 60_000;
        let (sin, cos) = match angle.rem_euclid(4 * QUARTER) {
            0 => (0., 1.),
            QUARTER => (1., 0.),
            half if half == 2 * QUARTER => (0., -1.),
            three if three == 3 * QUARTER => (-1., 0.),
            other => (f64::from(other) / 60_000.).to_radians().sin_cos(),
        };
        Self { sin, cos }
    }

    pub fn apply(self, x: f64, y: f64, cx: f64, cy: f64) -> (f64, f64) {
        if self.cos == 1. && self.sin == 0. {
            return (x, y);
        }
        let dx = x - cx;
        let dy = y - cy;
        (
            cx + self.cos * dx - self.sin * dy,
            cy + self.sin * dx + self.cos * dy,
        )
    }

    pub(crate) fn inverse(self) -> Self {
        Self {
            sin: -self.sin,
            cos: self.cos,
        }
    }
}
