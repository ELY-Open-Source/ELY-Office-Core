use crate::geometry::Rotation;
use crate::{
    DEFAULT_TILE_TWIPS, DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, EMU_PER_TWIP, MAX_EMU, Point,
    Rect, RenderError, TWIPS_PER_LOGICAL_PX,
};

const TILE_PX: f64 = DEFAULT_TILE_TWIPS as f64 / TWIPS_PER_LOGICAL_PX as f64;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    width: u32,
    height: u32,
    zoom: f64,
    system_scale: f64,
    scroll: Point,
    frozen: Point,
    rtl: bool,
    angle: i32,
    rotation: Rotation,
}

fn axis(value: f64, frozen: f64, scroll: f64) -> f64 {
    if frozen == 0.0 {
        value - scroll
    } else if value < frozen {
        value
    } else if value <= frozen + scroll {
        frozen
    } else {
        value - scroll
    }
}

fn hidden(value: f64, frozen: f64, scroll: f64) -> bool {
    frozen > 0.0 && (frozen..frozen + scroll).contains(&value)
}

fn project_axis(value: f64, ratio: f64, mirror: Option<f64>) -> f64 {
    let device = value * ratio / EMU_PER_LOGICAL_PX as f64;
    mirror.map_or(device, |width| width - device)
}

fn unscroll(
    device: f64,
    frozen: f64,
    scroll: f64,
    ratio: f64,
    mirror: Option<f64>,
    turn_error: f64,
) -> f64 {
    let local = mirror.map_or(device, |width| width - device);
    let value = local * EMU_PER_LOGICAL_PX as f64 / ratio;
    if !value.is_finite() {
        return value;
    }
    let distance = |boundary| {
        let edge = project_axis(boundary, ratio, mirror);
        if mirror.is_some() {
            edge - device
        } else {
            device - edge
        }
    };
    let doc = if frozen == 0.0 {
        value + scroll
    } else {
        let side = distance(frozen);
        if side.abs() <= turn_error {
            return frozen + scroll;
        }
        if side < 0.0 {
            value.min(frozen.next_down())
        } else {
            value.max(frozen) + scroll
        }
    };
    // Preserve the device side of an integer EMU edge even if the inverse rounded across it.
    let boundary = doc.round();
    let side = distance(axis(boundary, frozen, scroll));
    if side.abs() <= turn_error {
        boundary
    } else if side < 0.0 {
        doc.min(boundary.next_down())
    } else {
        doc.max(boundary.next_up())
    }
}

impl Viewport {
    pub fn new(width: u32, height: u32, zoom: f64, system_scale: f64) -> Result<Self, RenderError> {
        let ratio = zoom * system_scale;
        let extent = (f64::from(width) + f64::from(height)) / ratio * EMU_PER_LOGICAL_PX as f64;
        if width == 0
            || height == 0
            || !(zoom > 0.0 && system_scale > 0.0)
            || !ratio.is_finite()
            || extent > MAX_EMU as f64
            || ratio * TILE_PX > f64::from(u32::MAX)
        {
            return Err(RenderError::InvalidGeometry);
        }
        Ok(Self {
            width,
            height,
            zoom,
            system_scale,
            scroll: Point::default(),
            frozen: Point::default(),
            rtl: false,
            angle: 0,
            rotation: Rotation::new(0),
        })
    }

    pub fn width(self) -> u32 {
        self.width
    }
    pub fn height(self) -> u32 {
        self.height
    }

    pub fn zoom(self) -> f64 {
        self.zoom
    }
    pub fn scroll(self) -> Point {
        self.scroll
    }
    pub fn frozen(self) -> Point {
        self.frozen
    }
    pub fn system_scale(self) -> f64 {
        self.system_scale
    }
    pub fn is_rtl(self) -> bool {
        self.rtl
    }
    /// The turn given to `with_rotation` in 60000ths of a degree, below one full turn.
    pub fn angle(self) -> i32 {
        self.angle
    }
    pub fn is_rotated(self) -> bool {
        self.rotation != Rotation::new(0)
    }

    /// Change the zoom and keep the scroll, frozen panes, direction and rotation.
    pub fn with_zoom(self, zoom: f64) -> Result<Self, RenderError> {
        Self {
            scroll: self.scroll,
            frozen: self.frozen,
            rtl: self.rtl,
            angle: self.angle,
            rotation: self.rotation,
            ..Self::new(self.width, self.height, zoom, self.system_scale)?
        }
        .checked()
    }

    pub(crate) fn ratio(self) -> f64 {
        self.zoom * self.system_scale
    }

    /// The pixels of a grid that covers a box of this size in EMU at the current zoom.
    pub fn texels(self, size: [f64; 2]) -> Result<[u32; 2], RenderError> {
        let scale = self.ratio() / EMU_PER_LOGICAL_PX as f64;
        let size = size.map(|n| (n * scale).ceil().max(1.));
        if size.iter().all(|n| *n <= f64::from(u32::MAX)) {
            Ok(size.map(|n| n as u32))
        } else {
            Err(RenderError::ResourceLimit)
        }
    }

    pub(crate) fn is_mirrored(self) -> bool {
        self.rtl
    }

    pub(crate) fn unmirrored(self) -> Self {
        Self { rtl: false, ..self }
    }

    /// Frozen extent and scroll distance of each axis in device pixels.
    pub(crate) fn panes(self) -> [[f64; 2]; 2] {
        [
            [self.frozen.x, self.scroll.x],
            [self.frozen.y, self.scroll.y],
        ]
        .map(|axis| axis.map(|value| project_axis(value, self.ratio(), None)))
    }

    /// An unfrozen square view whose top left corner lies at this content pixel.
    pub(crate) fn content(self, side: u32, origin: [f64; 2]) -> Result<Self, RenderError> {
        let [x, y] = origin.map(|n| n * self.emu_per_pixel());
        Self {
            width: side,
            height: side,
            scroll: Point { x, y },
            frozen: Point::default(),
            rtl: false,
            angle: 0,
            rotation: Rotation::new(0),
            ..self
        }
        .checked()
    }

    pub(crate) fn emu_per_pixel(self) -> f64 {
        EMU_PER_LOGICAL_PX as f64 / self.ratio()
    }

    pub(crate) fn bits(self) -> [u64; 11] {
        let (sin, cos) = self.rotation.apply(1., 0., 0., 0.);
        [
            f64::from(self.width),
            f64::from(self.height),
            self.zoom,
            self.system_scale,
            self.scroll.x,
            self.scroll.y,
            self.frozen.x,
            self.frozen.y,
            f64::from(u8::from(self.rtl)),
            sin,
            cos,
        ]
        .map(f64::to_bits)
    }

    fn checked(self) -> Result<Self, RenderError> {
        self.scroll.validate()?;
        self.frozen.validate()?;
        if self.scroll.x < 0.0
            || self.scroll.y < 0.0
            || self.frozen.x < 0.0
            || self.frozen.y < 0.0
            || self.scroll.x + self.frozen.x > MAX_EMU as f64
            || self.scroll.y + self.frozen.y > MAX_EMU as f64
        {
            return Err(RenderError::InvalidGeometry);
        }
        Ok(self)
    }

    pub fn with_scroll(self, scroll: Point) -> Result<Self, RenderError> {
        Self { scroll, ..self }.checked()
    }

    pub fn with_frozen(self, frozen: Point) -> Result<Self, RenderError> {
        Self { frozen, ..self }.checked()
    }

    pub fn with_rtl(self, rtl: bool) -> Self {
        Self { rtl, ..self }
    }

    pub fn with_rotation(self, angle: i32) -> Self {
        Self {
            angle: angle.rem_euclid(360 * 60_000),
            rotation: Rotation::new(angle),
            ..self
        }
    }

    pub fn tile_area(self, column: u32, row: u32) -> Option<DeviceRect> {
        let side = (TILE_PX * self.ratio()).max(1.);
        let interval = |index: u32, limit: u32| {
            let edge = |i: f64| (i * side).round().min(f64::from(limit)) as u32;
            let start = edge(f64::from(index));
            let end = edge(f64::from(index) + 1.);
            (start < end).then_some((start, end - start))
        };
        let (x, width) = interval(column, self.width)?;
        let (y, height) = interval(row, self.height)?;
        Some(DeviceRect {
            x,
            y,
            width,
            height,
        })
    }

    pub fn project(self, point: Point) -> Result<Option<DevicePoint>, RenderError> {
        point.validate()?;
        if hidden(point.x, self.frozen.x, self.scroll.x)
            || hidden(point.y, self.frozen.y, self.scroll.y)
        {
            return Ok(None);
        }
        Ok(Some(self.device(point)))
    }

    fn device(self, point: Point) -> DevicePoint {
        let width = f64::from(self.width);
        let x = project_axis(
            axis(point.x, self.frozen.x, self.scroll.x),
            self.ratio(),
            self.rtl.then_some(width),
        );
        let y = project_axis(
            axis(point.y, self.frozen.y, self.scroll.y),
            self.ratio(),
            None,
        );
        let (x, y) = self
            .rotation
            .apply(x, y, width * 0.5, f64::from(self.height) * 0.5);
        DevicePoint { x, y }
    }

    pub fn project_rect(self, rect: Rect) -> Result<Option<[DevicePoint; 4]>, RenderError> {
        rect.validate()?;
        Ok(self.visible_corners(rect))
    }

    fn visible_corners(self, rect: Rect) -> Option<[DevicePoint; 4]> {
        if axis(rect.left, self.frozen.x, self.scroll.x)
            >= axis(rect.right, self.frozen.x, self.scroll.x)
            || axis(rect.top, self.frozen.y, self.scroll.y)
                >= axis(rect.bottom, self.frozen.y, self.scroll.y)
        {
            return None;
        }
        Some(rect.corners().map(|p| self.device(p)))
    }

    pub fn unproject(self, point: DevicePoint) -> Result<Point, RenderError> {
        if !point.x.is_finite() || !point.y.is_finite() {
            return Err(RenderError::InvalidGeometry);
        }
        let result = self.sample(point.x, point.y);
        result.validate()?;
        Ok(result)
    }

    pub fn unproject_twips(self, point: DevicePoint) -> Result<(i32, i32), RenderError> {
        fn boundary(
            value: f64,
            rounded: i32,
            frozen: f64,
            scroll: f64,
        ) -> Result<i32, RenderError> {
            let emu = (i64::from(rounded) * EMU_PER_TWIP) as f64;
            if !hidden(emu, frozen, scroll) {
                return Ok(rounded);
            }
            if value < frozen {
                rounded.checked_sub(1)
            } else {
                rounded.checked_add(1)
            }
            .ok_or(RenderError::InvalidGeometry)
        }
        let doc = self.unproject(point)?;
        let (x, y) = doc.to_twips()?;
        Ok((
            boundary(doc.x, x, self.frozen.x, self.scroll.x)?,
            boundary(doc.y, y, self.frozen.y, self.scroll.y)?,
        ))
    }

    pub(crate) fn sample(self, x: f64, y: f64) -> Point {
        let width = f64::from(self.width);
        // The forward and inverse rotations each subtract a pivot, multiply and add two terms.
        let turn_error = if self.rotation == Rotation::new(0) {
            0.
        } else {
            8. * f64::EPSILON * width.max(f64::from(self.height)).max(x.abs()).max(y.abs())
        };
        let (x, y) = self
            .rotation
            .inverse()
            .apply(x, y, width * 0.5, f64::from(self.height) * 0.5);
        Point {
            x: unscroll(
                x,
                self.frozen.x,
                self.scroll.x,
                self.ratio(),
                self.rtl.then_some(width),
                turn_error,
            ),
            y: unscroll(
                y,
                self.frozen.y,
                self.scroll.y,
                self.ratio(),
                None,
                turn_error,
            ),
        }
    }

    pub fn device_bounds(self, rect: Rect) -> Option<DeviceRect> {
        let corners = self.visible_corners(rect)?;
        let interval = |v: [f64; 4], max: u32| {
            let lo = v.into_iter().fold(f64::INFINITY, f64::min).floor().max(0.);
            let hi = v
                .into_iter()
                .fold(f64::NEG_INFINITY, f64::max)
                .ceil()
                .min(f64::from(max));
            (lo < hi).then(|| (lo as u32, hi as u32 - lo as u32))
        };
        let (x, width) = interval(corners.map(|p| p.x), self.width)?;
        let (y, height) = interval(corners.map(|p| p.y), self.height)?;
        Some(DeviceRect {
            x,
            y,
            width,
            height,
        })
    }
}
