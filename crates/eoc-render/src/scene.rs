use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eoc_model::Version;
use eoc_model::memory::{self, Scope};

use crate::geometry::TIE;
use crate::graphic::multiply;
use crate::image::MAX_PIXEL_BYTES;
use crate::plate::Plate;
use crate::{DeviceRect, DisplayList, FrameKey, Layout, Passage, RenderError, Viewport, nearest};

const MAX_LAYERS: usize = 4096;
static NEXT_SCENE: AtomicU64 = AtomicU64::new(1);
static NEXT_IMAGE: AtomicU64 = AtomicU64::new(1 << 63);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    Rgba8,
    Bgra8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Alpha {
    Straight,
    Premultiplied,
}

/// An sRGB picture. A new picture under the same id needs a new revision.
#[derive(Debug)]
pub struct Image {
    pub(crate) id: u64,
    pub(crate) revision: u64,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) stride: u32,
    pub(crate) format: PixelFormat,
    pub(crate) alpha: Alpha,
    pub(crate) bytes: Arc<[u8]>,
}

impl Image {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: u64,
        revision: u64,
        [width, height]: [u32; 2],
        stride: u32,
        format: PixelFormat,
        alpha: Alpha,
        bytes: Arc<[u8]>,
    ) -> Result<Self, RenderError> {
        let row = width.checked_mul(4).ok_or(RenderError::ResourceLimit)?;
        if width == 0 || height == 0 || stride < row {
            return Err(RenderError::InvalidTile);
        }
        let size = u64::from(stride) * u64::from(height - 1) + u64::from(row);
        if size > MAX_PIXEL_BYTES as u64 {
            return Err(RenderError::ResourceLimit);
        }
        if (bytes.len() as u64) < size {
            return Err(RenderError::InvalidTile);
        }
        Ok(Self {
            id,
            revision,
            width,
            height,
            stride,
            format,
            alpha,
            bytes,
        })
    }

    fn texel(&self, x: i64, y: i64) -> [f64; 4] {
        let x = x.clamp(0, i64::from(self.width) - 1) as usize;
        let y = y.clamp(0, i64::from(self.height) - 1) as usize;
        let at = y * self.stride as usize + x * 4;
        let [a, b, c, alpha] = self.bytes[at..].as_chunks::<4>().0[0];
        let [r, g, b] = match self.format {
            PixelFormat::Rgba8 => [a, b, c],
            PixelFormat::Bgra8 => [c, b, a],
        };
        let color = match self.alpha {
            Alpha::Premultiplied => [r, g, b, alpha],
            Alpha::Straight => {
                let [r, g, b] = [r, g, b].map(|v| multiply(v, alpha));
                [r, g, b, alpha]
            }
        };
        color.map(f64::from)
    }

    /// Tightly packed RGBA pixels under an id from `1 << 63` up, which hosts leave to EOC.
    pub fn owned(size: [u32; 2], alpha: Alpha, rgba: Vec<u8>) -> Result<Self, RenderError> {
        let id = NEXT_IMAGE.fetch_add(1, Ordering::Relaxed);
        let stride = size[0].checked_mul(4).ok_or(RenderError::ResourceLimit)?;
        Self::new(id, 0, size, stride, PixelFormat::Rgba8, alpha, rgba.into())
    }

    pub fn size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The color at a layer position, or transparent outside a turned frame.
    pub(crate) fn sample(
        &self,
        frame: &ImageFrame,
        window: Option<[f64; 4]>,
        x: f64,
        y: f64,
    ) -> [u8; 4] {
        let [u, v] = frame.locate(x, y);
        if !frame.is_aligned() && !((0.0..1.0).contains(&u) && (0.0..1.0).contains(&v)) {
            return [0; 4];
        }
        let [left, top, width, height] = frame.crop;
        let mut x = (left + u * width) * f64::from(self.width);
        let mut y = (top + v * height) * f64::from(self.height);
        if let Some([left, top, right, bottom]) = window {
            x = (x - 0.5).clamp(left, right) + 0.5;
            y = (y - 0.5).clamp(top, bottom) + 0.5;
        }
        if frame.smooth {
            self.smooth(x, y)
        } else {
            self.nearest(x, y)
        }
    }

    fn nearest(&self, x: f64, y: f64) -> [u8; 4] {
        self.texel(nearest(x) as i64, nearest(y) as i64)
            .map(|n| n as u8)
    }

    /// Bilinear sampling with clamped edges.
    fn smooth(&self, x: f64, y: f64) -> [u8; 4] {
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor(), y.floor());
        let (u, v) = (x - left, y - top);
        let (left, top) = (left as i64, top as i64);
        let taps = [[0, 0], [1, 0], [0, 1], [1, 1]].map(|[i, j]| self.texel(left + i, top + j));
        std::array::from_fn(|n| {
            let upper = taps[0][n] * (1. - u) + taps[1][n] * u;
            let lower = taps[2][n] * (1. - u) + taps[3][n] * u;
            (upper * (1. - v) + lower * v).round() as u8
        })
    }
}

/// Maps a layer to the screen as `screen = layer * scale + offset`, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub scale: f64,
    pub offset: [f64; 2],
    /// Screen pixels whose centers lie in this left, top, right, bottom range are drawn.
    pub clip: [f64; 4],
    pub opacity: f64,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            scale: 1.,
            offset: [0.; 2],
            clip: [
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::INFINITY,
            ],
            opacity: 1.,
        }
    }
}

/// Pixels whose centers lie in `low..high`, limited to `0..limit`.
pub(crate) fn covered(low: f64, high: f64, limit: u32) -> std::ops::Range<u32> {
    let edge = |v: f64| (v - 0.5).ceil().clamp(0., f64::from(limit)) as u32;
    edge(low)..edge(high)
}

impl Placement {
    fn validate(&self) -> Result<(), RenderError> {
        let [left, top, right, bottom] = self.clip;
        if self.scale.is_finite()
            && self.scale > 0.
            && self.offset.iter().all(|v| v.is_finite())
            && (0.0..=1.0).contains(&self.opacity)
            && left <= right
            && top <= bottom
        {
            Ok(())
        } else {
            Err(RenderError::InvalidGeometry)
        }
    }

    pub(crate) fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    pub(crate) fn source(&self, axis: usize, pixel: u32) -> f64 {
        (f64::from(pixel) + 0.5 - self.offset[axis]) / self.scale
    }

    /// Screen pixels that show the layer range `low..high` on one axis.
    pub(crate) fn target(
        &self,
        axis: usize,
        low: f64,
        high: f64,
        limit: u32,
    ) -> std::ops::Range<u32> {
        // Neighboring parts of a layer follow the tie rule of the samples along their border.
        let [low, high] = [low, high].map(|v| {
            let inner = v > 0. && v < f64::from(limit);
            let border = if inner { v - TIE } else { v };
            border * self.scale + self.offset[axis]
        });
        covered(
            low.max(self.clip[axis]),
            high.min(self.clip[axis + 2]),
            limit,
        )
    }
}

/// Where a picture lies, in device pixels before placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageFrame {
    /// The picture's top left, top right and bottom left corners.
    pub corners: [[f64; 2]; 3],
    /// The shown part as left, top, width and height fractions of the picture.
    pub crop: [f64; 4],
    /// Interpolates between pixels instead of taking the nearest one.
    pub smooth: bool,
}

impl From<[f64; 4]> for ImageFrame {
    /// Shows a whole picture smoothly between left, top, right and bottom.
    fn from([left, top, right, bottom]: [f64; 4]) -> Self {
        Self {
            corners: [[left, top], [right, top], [left, bottom]],
            crop: [0., 0., 1., 1.],
            smooth: true,
        }
    }
}

impl ImageFrame {
    pub(crate) fn validate(&self) -> Result<(), RenderError> {
        let [left, top, width, height] = self.crop;
        let part = |low: f64, size: f64| low >= 0. && size > 0. && low + size <= 1. + 1e-9;
        let area = self.area();
        if self.corners.as_flattened().iter().all(|v| v.is_finite())
            && area.is_finite()
            && area != 0.
            && part(left, width)
            && part(top, height)
        {
            Ok(())
        } else {
            Err(RenderError::InvalidGeometry)
        }
    }

    fn sides(&self) -> [[f64; 2]; 2] {
        let [origin, right, below] = self.corners;
        [right, below].map(|end| [end[0] - origin[0], end[1] - origin[1]])
    }

    fn area(&self) -> f64 {
        let [across, down] = self.sides();
        across[0] * down[1] - across[1] * down[0]
    }

    pub(crate) fn bounds(&self) -> [f64; 4] {
        let [a, b, c] = self.corners;
        let last = [b[0] + c[0] - a[0], b[1] + c[1] - a[1]];
        let axis = |i: usize| {
            let values = [a[i], b[i], c[i], last[i]];
            (
                values.into_iter().fold(f64::INFINITY, f64::min),
                values.into_iter().fold(f64::NEG_INFINITY, f64::max),
            )
        };
        let ((left, right), (top, bottom)) = (axis(0), axis(1));
        [left, top, right, bottom]
    }

    /// Edges parallel to the screen need no test per pixel.
    pub(crate) fn is_aligned(&self) -> bool {
        let [across, down] = self.sides();
        across[1] == 0. && down[0] == 0. || across[0] == 0. && down[1] == 0.
    }

    /// Change of the horizontal and vertical fraction along the layer's x and y.
    pub(crate) fn slopes(&self) -> [[f64; 2]; 2] {
        let ([across, down], area) = (self.sides(), self.area());
        [
            [down[1] / area, -down[0] / area],
            [-across[1] / area, across[0] / area],
        ]
    }

    /// The position as fractions of the shown part.
    pub(crate) fn locate(&self, x: f64, y: f64) -> [f64; 2] {
        let [left, top] = self.corners[0];
        self.slopes().map(|[a, b]| a * (x - left) + b * (y - top))
    }
}

#[derive(Clone, Debug)]
pub enum Source {
    List(Arc<DisplayList>),
    Image(Arc<Image>, ImageFrame),
    /// The frame is not smooth, because a plate already has the resolution of the screen.
    Plate(Arc<Plate>, ImageFrame),
}

#[derive(Clone, Debug)]
pub struct SceneLayer {
    pub source: Source,
    pub placement: Placement,
}

impl From<Arc<DisplayList>> for SceneLayer {
    fn from(list: Arc<DisplayList>) -> Self {
        Self {
            source: Source::List(list),
            placement: Placement::default(),
        }
    }
}

/// What every display list of one screen must share.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Canvas {
    pub version: Version,
    pub resources: u64,
    pub layout: Layout,
    pub viewport: Viewport,
}

impl From<FrameKey> for Canvas {
    fn from(key: FrameKey) -> Self {
        Self {
            version: key.version,
            resources: key.resources,
            layout: key.layout,
            viewport: key.viewport,
        }
    }
}

/// Validated layers of one screen, ordered from back to front.
#[derive(Clone, Debug)]
pub struct Scene {
    layers: Vec<SceneLayer>,
    key: FrameKey,
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    order: u64,
    opaque: bool,
    from: Option<Arc<(Scene, Passage)>>,
    scope: Option<Scope>,
}

impl Scene {
    /// All display lists must share one version, resource set, layout and viewport.
    pub fn new(layers: Vec<SceneLayer>) -> Result<Self, RenderError> {
        let canvas = layers
            .iter()
            .find_map(|layer| match &layer.source {
                Source::List(list) => Some(list.key().into()),
                Source::Image(..) | Source::Plate(..) => None,
            })
            .ok_or(RenderError::InvalidGeometry)?;
        Self::page(canvas, layers)
    }

    /// A page that may hold only pictures, or nothing.
    pub fn page(canvas: Canvas, layers: Vec<SceneLayer>) -> Result<Self, RenderError> {
        if layers.len() > MAX_LAYERS {
            return Err(RenderError::ResourceLimit);
        }
        let Canvas {
            version,
            resources,
            layout,
            viewport,
        } = canvas;
        let mut key = FrameKey::next(version, resources, layout, viewport)?;
        let mut newest: Option<FrameKey> = None;
        let mut scope = None;
        for layer in &layers {
            layer.placement.validate()?;
            match &layer.source {
                Source::List(list) => {
                    let own = list.key();
                    if !own.fits(&key) {
                        return Err(RenderError::StaleFrame);
                    }
                    scope = scope.or_else(|| list.scope.clone());
                    newest = newest
                        .filter(|other| other.generation() >= own.generation())
                        .or(Some(own));
                }
                Source::Image(_, frame) | Source::Plate(_, frame) => frame.validate()?,
            }
        }
        key = newest.unwrap_or(key);
        Ok(Self {
            layers,
            key,
            order: NEXT_SCENE.fetch_add(1, Ordering::Relaxed),
            opaque: false,
            from: None,
            scope: scope.or_else(|| memory::current().map(|scope| scope.for_document())),
        })
    }

    /// Shows two pages at one moment of a transition.
    pub fn between(from: Self, to: Self, passage: Passage) -> Result<Self, RenderError> {
        if !from.key.fits(&to.key) {
            return Err(RenderError::StaleFrame);
        }
        if from.from.is_some() || to.from.is_some() {
            return Err(RenderError::InvalidGeometry);
        }
        Ok(Self {
            order: NEXT_SCENE.fetch_add(1, Ordering::Relaxed),
            opaque: from.opaque || to.opaque,
            from: Some(Arc::new((
                Self {
                    opaque: false,
                    ..from
                },
                passage,
            ))),
            ..to
        })
    }

    /// Fills what the layers leave open with black, for a window that shows nothing behind them.
    pub fn opaque(self) -> Self {
        Self {
            opaque: true,
            ..self
        }
    }

    pub fn key(&self) -> FrameKey {
        self.key
    }

    pub fn layers(&self) -> &[SceneLayer] {
        &self.layers
    }

    pub fn is_opaque(&self) -> bool {
        self.opaque
    }

    /// The page being left, and the moment of the transition to this one.
    pub fn transition(&self) -> Option<(&Self, Passage)> {
        self.from.as_ref().map(|from| (&from.0, from.1))
    }

    /// Later scenes replace earlier ones, also when they reuse older display lists.
    #[cfg(feature = "gpu")]
    pub(crate) fn order(&self) -> u64 {
        self.order
    }

    /// The document that pays for what is drawn from this scene.
    pub(crate) fn scope(&self) -> Option<&Scope> {
        self.scope.as_ref()
    }

    pub(crate) fn viewport(&self) -> Viewport {
        self.key.viewport
    }

    /// The only layer when it needs no transform, so its tiles can follow the document.
    pub(crate) fn plain(&self) -> Option<&Arc<DisplayList>> {
        match self.layers.as_slice() {
            [
                SceneLayer {
                    source: Source::List(list),
                    placement,
                },
            ] if placement.is_identity()
                && !self.viewport().is_rotated()
                && !self.opaque
                && self.from.is_none() =>
            {
                Some(list)
            }
            _ => None,
        }
    }
}

pub(crate) fn intersects(a: DeviceRect, b: DeviceRect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}
