//! Composites independent premultiplied RGBA8 layers from one sampled slide timeline.
use std::collections::BTreeMap;

use eoc_model::{ObjectId, SlideId, SlideRect, Version};
use eoc_render::{
    CpuTile, DevicePoint, DeviceRect, Placement, Point, Rect, Viewport, nearest, simd::Kernels,
};

use crate::media::video::VideoFrame;
use crate::timeline::{Frame, Part, Pose, Steps};
use crate::transition::over;

mod aligned;
mod picture;
mod stage;
pub use picture::{PictureError, View, start_picture};
pub(crate) use stage::page;
pub use stage::{Element, scene};

const MAX_BYTES: usize = 256 * 1024 * 1024;
const CANCEL_BATCH: usize = 4096;

#[derive(Clone, Debug)]
pub enum Layer<'a> {
    Static(&'a CpuTile),
    Animated {
        tile: &'a CpuTile,
        target: (ObjectId, Part),
        /// The object's resting `visible_bounds`, or its `bounds` when it has no ink.
        bounds: SlideRect,
    },
    /// A decoded picture at the stacking position of its media object.
    Video(&'a VideoFrame<'a>),
}

impl<'a> Layer<'a> {
    pub(crate) fn tile(&self) -> Option<&'a CpuTile> {
        match self {
            Self::Static(tile) | Self::Animated { tile, .. } => Some(tile),
            Self::Video(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Cancelled,
    IncompatibleFrames,
    MissingPose,
    InvalidGeometry,
    /// A turned, sheared, unevenly stretched or masked object, which only [`compose`] can paint.
    Uneven,
    Limit,
}

type Result<T> = std::result::Result<T, Error>;
pub(crate) type Poses = BTreeMap<(ObjectId, Part), Pose>;

/// The sampled effects of one slide.
#[derive(Clone, Copy)]
pub(crate) struct Scene<'a> {
    pub poses: &'a Poses,
    pub steps: &'a Steps,
}

impl<'a> From<&'a Frame> for Scene<'a> {
    fn from(frame: &'a Frame) -> Self {
        Self {
            poses: &frame.layers,
            steps: &frame.steps,
        }
    }
}

struct Layered {
    pose: Pose,
    bounds: SlideRect,
}

struct Transform {
    /// From the outermost group inwards. A part without effects has none.
    poses: Vec<Layered>,
}

fn valid(pose: Pose) -> bool {
    pose.scale.is_finite()
        && pose.scale >= 0.
        && pose.stretch.into_iter().all(f64::is_finite)
        && pose.turn.is_finite()
        && pose.shear.is_finite()
        && (0.0..=1.0).contains(&pose.opacity)
        && pose.offset_emu.into_iter().all(f64::is_finite)
        && pose.mask.is_none_or(|mask| mask.valid())
}

impl Transform {
    fn new(scene: Scene<'_>, target: (ObjectId, Part), bounds: SlideRect) -> Result<Self> {
        let poses = scene
            .steps
            .chain(scene.poses, target, bounds)
            .ok_or(Error::MissingPose)?
            .into_iter()
            .map(|(pose, bounds)| {
                valid(pose)
                    .then_some(Layered { pose, bounds })
                    .ok_or(Error::InvalidGeometry)
            })
            .collect::<Result<_>>()?;
        Ok(Self { poses })
    }

    fn opacity(&self) -> f64 {
        self.poses.iter().map(|layer| layer.pose.opacity).product()
    }

    /// Where content of the given resting area can appear.
    /// Only a mask ends at the bounds, as text and members may overhang them.
    fn extent(&self, mut area: Rect, viewport: Viewport) -> Result<Option<DeviceRect>> {
        for Layered { pose, bounds: b } in self.poses.iter().rev() {
            let rect = Rect::from_emu(b.left_emu, b.top_emu, b.width_emu, b.height_emu)
                .map_err(|_| Error::InvalidGeometry)?;
            if pose.hidden() {
                return Ok(None);
            }
            if pose.mask.is_some() {
                area = Rect {
                    left: area.left.max(rect.left),
                    top: area.top.max(rect.top),
                    right: area.right.min(rect.right),
                    bottom: area.bottom.min(rect.bottom),
                };
                if area.left >= area.right || area.top >= area.bottom {
                    return Ok(None);
                }
            }
            let corners = [
                [area.left, area.top],
                [area.right, area.top],
                [area.right, area.bottom],
                [area.left, area.bottom],
            ]
            .map(|corner| pose.place(*b, corner));
            let edge = |axis: usize, pick: fn(f64, f64) -> f64| {
                corners[1..]
                    .iter()
                    .fold(corners[0][axis], |edge, corner| pick(edge, corner[axis]))
            };
            area = Rect {
                left: edge(0, f64::min),
                top: edge(1, f64::min),
                right: edge(0, f64::max),
                bottom: edge(1, f64::max),
            };
        }
        area.validate().map_err(|_| Error::InvalidGeometry)?;
        Ok(viewport.device_bounds(area))
    }

    /// The resting place of a point, and the share of it that the masks leave.
    fn local(&self, mut point: [f64; 2]) -> Option<([f64; 2], f64)> {
        let mut shown = 1.;
        for Layered { pose, bounds } in &self.poses {
            let (at, share) = pose.reach(*bounds, point)?;
            point = at;
            shown *= share;
        }
        Some((point, shown))
    }

    fn source(&self, viewport: Viewport, x: u32, y: u32) -> Result<Option<(DevicePoint, f64)>> {
        let point = viewport
            .unproject(DevicePoint {
                x: f64::from(x) + 0.5,
                y: f64::from(y) + 0.5,
            })
            .map_err(|_| Error::InvalidGeometry)?;
        let Some(([x, y], shown)) = self.local([point.x, point.y]) else {
            return Ok(None);
        };
        let at = viewport
            .project(Point { x, y })
            .map_err(|_| Error::InvalidGeometry)?;
        Ok(at.map(|at| (at, shown)))
    }

    /// Whether the columns and rows of the tile stay whole.
    fn even(&self) -> bool {
        let even = |pose: &Pose| pose.upright() && pose.mask.is_none();
        self.poses.iter().all(|layer| even(&layer.pose))
    }

    /// Folds the chain into one step. `None` means that nothing is visible.
    fn placement(&self, viewport: Viewport) -> Result<Option<Placement>> {
        if self.poses.is_empty() {
            return Ok(Some(Placement::default()));
        }
        let mut scale = 1.;
        let mut offset = [0.; 2];
        for Layered { pose, bounds } in self.poses.iter().rev() {
            if pose.hidden() {
                return Ok(None);
            }
            let factor = pose.scale * pose.stretch[0];
            let uneven = !pose.upright() || pose.stretch[0] != pose.stretch[1];
            if uneven || pose.mask.is_some() || factor < 0. {
                return Err(Error::Uneven);
            }
            let low = [bounds.left_emu as f64, bounds.top_emu as f64];
            let size = [bounds.width_emu as f64, bounds.height_emu as f64];
            for axis in 0..2 {
                let center = low[axis] + 0.5 * size[axis];
                offset[axis] = (offset[axis] - center) * factor + center + pose.offset_emu[axis];
            }
            scale *= factor;
        }
        let point = |[x, y]: [f64; 2]| edge(Point { x, y }, viewport);
        let origin = point([0.; 2])?;
        let unit = point([1_000_000.; 2])?;
        if unit.x <= origin.x || unit.y <= origin.y {
            return Err(Error::InvalidGeometry);
        }
        let moved = point(offset)?;
        Ok(Some(Placement {
            scale,
            offset: [moved.x - scale * origin.x, moved.y - scale * origin.y],
            opacity: self.opacity(),
            ..Placement::default()
        }))
    }
}

fn edge(point: Point, viewport: Viewport) -> Result<DevicePoint> {
    viewport
        .project(point)
        .ok()
        .flatten()
        .ok_or(Error::InvalidGeometry)
}

/// Gives the same position and opacity as [`compose`] for a layer that stays in a cache.
/// `None` means that the object is hidden. The view must not be rotated or mirrored.
/// `Error::Uneven` asks for `compose`, as an object is turned, sheared, masked or stretched along
/// one side only. [`scene`] paints such an object itself.
pub fn placement(
    frame: &Frame,
    target: &(ObjectId, Part),
    bounds: SlideRect,
    viewport: Viewport,
) -> Result<Option<Placement>> {
    Transform::new(Scene::from(frame), *target, bounds)?.placement(viewport)
}

fn source_index(area: DeviceRect, point: DevicePoint) -> Option<usize> {
    if !(f64::from(area.x)..f64::from(area.x + area.width)).contains(&point.x)
        || !(f64::from(area.y)..f64::from(area.y + area.height)).contains(&point.y)
    {
        return None;
    }
    let column = (nearest(point.x) as u32 - area.x).min(area.width - 1);
    let row = (nearest(point.y) as u32 - area.y).min(area.height - 1);
    Some(row as usize * area.width as usize + column as usize)
}

fn check(cancelled: &mut dyn FnMut() -> bool) -> Result<()> {
    if cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

/// The slide area under a tile.
fn resting(area: DeviceRect, viewport: Viewport) -> Result<Rect> {
    let corner = |x: u32, y: u32| {
        let at = DevicePoint {
            x: f64::from(x),
            y: f64::from(y),
        };
        viewport.unproject(at).map_err(|_| Error::InvalidGeometry)
    };
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let first = corner(area.x, area.y)?;
    let mut rect = Rect {
        left: first.x,
        top: first.y,
        right: first.x,
        bottom: first.y,
    };
    for at in [
        corner(right, area.y)?,
        corner(right, bottom)?,
        corner(area.x, bottom)?,
    ] {
        rect.left = rect.left.min(at.x);
        rect.top = rect.top.min(at.y);
        rect.right = rect.right.max(at.x);
        rect.bottom = rect.bottom.max(at.y);
    }
    Ok(rect)
}

fn paint_video(
    scene: Scene<'_>,
    video: &VideoFrame<'_>,
    viewport: Viewport,
    output: &mut [[u8; 4]],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let transform = stage::video_transform(scene, video)?;
    let b = video.bounds();
    let bounds = Rect::from_emu(b.left_emu, b.top_emu, b.width_emu, b.height_emu)
        .map_err(|_| Error::InvalidGeometry)?;
    let Some(area) = transform.extent(bounds, viewport)? else {
        return Ok(());
    };
    let opacity = transform.opacity() * video.opacity();
    for (index, y) in (area.y..area.y + area.height).enumerate() {
        for (column, x) in (area.x..area.x + area.width).enumerate() {
            if (index * area.width as usize + column).is_multiple_of(CANCEL_BATCH) {
                check(cancelled)?;
            }
            let point = viewport
                .unproject(DevicePoint {
                    x: f64::from(x) + 0.5,
                    y: f64::from(y) + 0.5,
                })
                .map_err(|_| Error::InvalidGeometry)?;
            let shown = transform.local([point.x, point.y]);
            let Some((front, shown)) =
                shown.and_then(|(at, shown)| Some((video.sample(at)?, shown)))
            else {
                continue;
            };
            let front = front.map(|value| (f64::from(value) * opacity * shown).round() as u8);
            let destination = &mut output[y as usize * viewport.width() as usize + x as usize];
            *destination = over(front, *destination);
        }
    }
    Ok(())
}

fn paint(
    scene: Scene<'_>,
    viewport: Viewport,
    layer: &Layer<'_>,
    output: &mut [[u8; 4]],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let tile = match layer {
        Layer::Static(tile) | Layer::Animated { tile, .. } => tile,
        Layer::Video(video) => return paint_video(scene, video, viewport, output, cancelled),
    };
    let area = tile.area();
    let pixels = tile.pixels().as_chunks::<4>().0;
    let (extent, transform, opacity) = match layer {
        Layer::Static(_) | Layer::Video(_) => (area, None, 1.),
        Layer::Animated { target, bounds, .. } => {
            let projection = Transform::new(scene, *target, *bounds)?;
            // A part without effects stays exactly where its tile is.
            let extent = if projection.poses.is_empty() {
                Some(area)
            } else {
                projection.extent(resting(area, viewport)?, viewport)?
            };
            let Some(extent) = extent else {
                return Ok(());
            };
            let opacity = projection.opacity();
            (extent, Some(projection), opacity)
        }
    };
    let width = viewport.width() as usize;
    if let Some(transform) = &transform
        && !viewport.is_rotated()
        && transform.even()
        && aligned::paint(
            tile,
            extent,
            width,
            opacity,
            output,
            |x, y| Ok(transform.source(viewport, x, y)?.map(|(at, _)| at)),
            cancelled,
        )?
    {
        return Ok(());
    }
    if let Some(transform) = &transform {
        return warp(
            transform,
            viewport,
            (area, pixels),
            extent,
            output,
            cancelled,
        );
    }
    let kernels = Kernels::active();
    for (row_index, y) in (extent.y..extent.y + extent.height).enumerate() {
        let start = y as usize * width + extent.x as usize;
        let offset = row_index * extent.width as usize;
        let row = &mut output[start..start + extent.width as usize];
        let mut column = 0;
        while column < row.len() {
            let at = offset + column;
            if at.is_multiple_of(CANCEL_BATCH) {
                check(cancelled)?;
            }
            let end = row.len().min(column + CANCEL_BATCH - at % CANCEL_BATCH);
            let front = pixels[at..offset + end].as_flattened();
            kernels.blend(row[column..end].as_flattened_mut(), front);
            column = end;
        }
    }
    Ok(())
}

/// Paints finished pixels of an area where the poses take them, one output pixel after the other.
fn warp(
    transform: &Transform,
    viewport: Viewport,
    (area, pixels): (DeviceRect, &[[u8; 4]]),
    extent: DeviceRect,
    output: &mut [[u8; 4]],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let width = viewport.width() as usize;
    let whole = transform.opacity();
    for (row_index, y) in (extent.y..extent.y + extent.height).enumerate() {
        let start = y as usize * width + extent.x as usize;
        let offset = row_index * extent.width as usize;
        let row = &mut output[start..start + extent.width as usize];
        for (column, destination) in row.iter_mut().enumerate() {
            if (offset + column).is_multiple_of(CANCEL_BATCH) {
                check(cancelled)?;
            }
            let Some((point, shown)) = transform.source(viewport, extent.x + column as u32, y)?
            else {
                continue;
            };
            let Some(index) = source_index(area, point) else {
                continue;
            };
            let mut front = pixels[index];
            if front[3] == 0 {
                continue;
            }
            let opacity = whole * shown;
            if opacity < 1. {
                front = front.map(|value| (f64::from(value) * opacity).round() as u8);
            }
            *destination = if front[3] == 255 {
                front
            } else {
                over(front, *destination)
            };
        }
    }
    Ok(())
}

/// Paints back to front onto a transparent viewport, using only pixels covered by each source tile.
pub fn compose(frame: &Frame, layers: &[Layer<'_>]) -> Result<Vec<u8>> {
    compose_until(frame, layers, &mut || false)
}

/// A true callback discards the partial frame. No timeline or input tile is mutated.
pub fn compose_until(
    frame: &Frame,
    layers: &[Layer<'_>],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    stack(frame.version, frame.slide, frame.into(), layers, cancelled)
}

/// Paints further layers onto a picture that already holds everything below them.
/// After an error the picture is unusable.
pub fn compose_onto(
    frame: &Frame,
    layers: &[Layer<'_>],
    output: &mut [u8],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let viewport = matching(frame.version, frame.slide, layers, cancelled)?;
    if output.len() as u64 != u64::from(viewport.width()) * u64::from(viewport.height()) * 4 {
        return Err(Error::IncompatibleFrames);
    }
    let scene = Scene {
        poses: &frame.layers,
        steps: &frame.steps,
    };
    pile(scene, viewport, layers, output, cancelled)
}

pub(crate) fn stack(
    version: Version,
    slide: SlideId,
    scene: Scene<'_>,
    layers: &[Layer<'_>],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
    let viewport = matching(version, slide, layers, cancelled)?;
    let mut output = blank(viewport, cancelled)?;
    pile(scene, viewport, layers, &mut output, cancelled)?;
    Ok(output)
}

/// The viewport that every layer was drawn for.
fn matching(
    version: Version,
    slide: SlideId,
    layers: &[Layer<'_>],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Viewport> {
    check(cancelled)?;
    let first = layers
        .iter()
        .find_map(Layer::tile)
        .ok_or(Error::IncompatibleFrames)?
        .key();
    for (i, layer) in layers.iter().enumerate() {
        if i.is_multiple_of(256) {
            check(cancelled)?;
        }
        let Some(tile) = layer.tile() else {
            if let Layer::Video(video) = layer
                && (video.version() != version || video.page() != slide)
            {
                return Err(Error::IncompatibleFrames);
            }
            continue;
        };
        let key = tile.key();
        if key.version != version
            || key.resources != first.resources
            || key.layout != first.layout
            || key.viewport != first.viewport
        {
            return Err(Error::IncompatibleFrames);
        }
    }
    Ok(first.viewport)
}

fn pile(
    scene: Scene<'_>,
    viewport: Viewport,
    layers: &[Layer<'_>],
    output: &mut [u8],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let output = output.as_chunks_mut::<4>().0;
    for layer in layers {
        check(cancelled)?;
        paint(scene, viewport, layer, output, cancelled)?;
    }
    check(cancelled)
}

pub(crate) fn blank(viewport: Viewport, cancelled: &mut dyn FnMut() -> bool) -> Result<Vec<u8>> {
    let bytes = (viewport.width() as usize)
        .checked_mul(viewport.height() as usize)
        .and_then(|n| n.checked_mul(4))
        .filter(|&n| n <= MAX_BYTES)
        .ok_or(Error::Limit)?;
    let mut output = Vec::new();
    output.try_reserve_exact(bytes).map_err(|_| Error::Limit)?;
    while output.len() < bytes {
        check(cancelled)?;
        output.resize((output.len() + 1024 * 1024).min(bytes), 0);
    }
    Ok(output)
}
