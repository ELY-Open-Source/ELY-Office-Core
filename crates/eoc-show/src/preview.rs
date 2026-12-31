//! Composites independent premultiplied RGBA8 layers from one sampled slide timeline.
use std::collections::BTreeMap;

use eoc_model::{ObjectId, SlideId, SlideRect, Version};
use eoc_render::{CpuTile, DevicePoint, DeviceRect, Point, Rect, Viewport, simd::Kernels};

use crate::media::video::VideoFrame;
use crate::timeline::{Frame, Part, Pose};
use crate::transition::over;

mod job;
pub use job::{Job, JobError, View};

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
    Limit,
}

type Result<T> = std::result::Result<T, Error>;
type Poses = BTreeMap<(ObjectId, Part), Pose>;

struct Transform {
    bounds: SlideRect,
    outer: Pose,
    inner: Option<Pose>,
}

fn valid(pose: Pose) -> bool {
    pose.scale.is_finite()
        && pose.scale >= 0.
        && (0.0..=1.0).contains(&pose.opacity)
        && pose.offset_emu.into_iter().all(f64::is_finite)
        && pose.clip.into_iter().all(|n| (0.0..=1.0).contains(&n))
        && pose.clip[0] <= pose.clip[2]
        && pose.clip[1] <= pose.clip[3]
}

impl Transform {
    fn new(poses: &Poses, target: &(ObjectId, Part), bounds: SlideRect) -> Result<Self> {
        let pose = *poses.get(target).ok_or(Error::MissingPose)?;
        let whole = match &target.1 {
            Part::Object => None,
            _ => poses.get(&(target.0, Part::Object)).copied(),
        };
        if !valid(pose) || whole.is_some_and(|value| !valid(value)) {
            return Err(Error::InvalidGeometry);
        }
        Ok(Self {
            bounds,
            outer: whole.unwrap_or(pose),
            inner: whole.map(|_| pose),
        })
    }

    fn opacity(&self) -> f64 {
        self.outer.opacity * self.inner.map_or(1., |p| p.opacity)
    }

    fn extent(&self, viewport: Viewport) -> Result<Option<DeviceRect>> {
        let b = self.bounds;
        let rect = Rect::from_emu(b.left_emu, b.top_emu, b.width_emu, b.height_emu)
            .map_err(|_| Error::InvalidGeometry)?;
        let hidden = |pose: Pose| {
            !pose.visible
                || pose.scale == 0.
                || pose.opacity == 0.
                || pose.clip[0] == pose.clip[2]
                || pose.clip[1] == pose.clip[3]
        };
        if hidden(self.outer) || self.inner.is_some_and(hidden) {
            return Ok(None);
        }
        // The outer clip bounds all inner steps. The exact clip is tested at the pixel center.
        let [x, y] = self.outer.offset_emu;
        let dx = (self.outer.scale - 1.) * b.width_emu as f64 * 0.5;
        let dy = (self.outer.scale - 1.) * b.height_emu as f64 * 0.5;
        let projected = Rect {
            left: rect.left + x - dx,
            right: rect.right + x + dx,
            top: rect.top + y - dy,
            bottom: rect.bottom + y + dy,
        };
        projected.validate().map_err(|_| Error::InvalidGeometry)?;
        Ok(viewport.device_bounds(projected))
    }

    fn source(&self, viewport: Viewport, x: u32, y: u32) -> Result<Option<DevicePoint>> {
        let point = viewport
            .unproject(DevicePoint {
                x: f64::from(x) + 0.5,
                y: f64::from(y) + 0.5,
            })
            .map_err(|_| Error::InvalidGeometry)?;
        let Some(mut local) = self.outer.unproject(self.bounds, [point.x, point.y]) else {
            return Ok(None);
        };
        if let Some(pose) = self.inner {
            let Some(original) = pose.unproject(self.bounds, local) else {
                return Ok(None);
            };
            local = original;
        }
        viewport
            .project(Point {
                x: local[0],
                y: local[1],
            })
            .map_err(|_| Error::InvalidGeometry)
    }
}

fn source_index(area: DeviceRect, point: DevicePoint) -> Option<usize> {
    if !(f64::from(area.x)..f64::from(area.x + area.width)).contains(&point.x)
        || !(f64::from(area.y)..f64::from(area.y + area.height)).contains(&point.y)
    {
        return None;
    }
    let column = point.x as u32 - area.x;
    let row = point.y as u32 - area.y;
    Some(row as usize * area.width as usize + column as usize)
}

fn check(cancelled: &mut dyn FnMut() -> bool) -> Result<()> {
    if cancelled() {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn paint_video(
    poses: &Poses,
    video: &VideoFrame<'_>,
    viewport: Viewport,
    output: &mut [[u8; 4]],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let target = (video.object(), Part::Object);
    let transform = if video.full_screen() || !poses.contains_key(&target) {
        Transform {
            bounds: video.bounds(),
            outer: Pose::initial(false),
            inner: None,
        }
    } else {
        Transform::new(poses, &target, video.bounds())?
    };
    let Some(area) = transform.extent(viewport)? else {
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
            let Some(front) = transform
                .outer
                .unproject(transform.bounds, [point.x, point.y])
                .and_then(|at| video.sample(at))
            else {
                continue;
            };
            let front = front.map(|value| (f64::from(value) * opacity).round() as u8);
            let destination = &mut output[y as usize * viewport.width() as usize + x as usize];
            *destination = over(front, *destination);
        }
    }
    Ok(())
}

fn paint(
    poses: &Poses,
    viewport: Viewport,
    layer: &Layer<'_>,
    output: &mut [[u8; 4]],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<()> {
    let tile = match layer {
        Layer::Static(tile) | Layer::Animated { tile, .. } => tile,
        Layer::Video(video) => return paint_video(poses, video, viewport, output, cancelled),
    };
    let area = tile.area();
    let pixels = tile.pixels().as_chunks::<4>().0;
    let (extent, transform, opacity) = match layer {
        Layer::Static(_) | Layer::Video(_) => (area, None, 1.),
        Layer::Animated { target, bounds, .. } => {
            let projection = Transform::new(poses, target, *bounds)?;
            let Some(extent) = projection.extent(viewport)? else {
                return Ok(());
            };
            let opacity = projection.opacity();
            (extent, Some(projection), opacity)
        }
    };
    let kernels = Kernels::active();
    for (row_index, y) in (extent.y..extent.y + extent.height).enumerate() {
        let start = y as usize * viewport.width() as usize + extent.x as usize;
        let offset = row_index * extent.width as usize;
        let row = &mut output[start..start + extent.width as usize];
        let Some(transform) = &transform else {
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
            continue;
        };
        for (column, destination) in row.iter_mut().enumerate() {
            if (offset + column).is_multiple_of(CANCEL_BATCH) {
                check(cancelled)?;
            }
            let Some(point) = transform.source(viewport, extent.x + column as u32, y)? else {
                continue;
            };
            let Some(index) = source_index(area, point) else {
                continue;
            };
            let mut front = pixels[index];
            if front[3] == 0 {
                continue;
            }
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
    stack(frame.version, frame.slide, &frame.layers, layers, cancelled)
}

pub(crate) fn stack(
    version: Version,
    slide: SlideId,
    poses: &Poses,
    layers: &[Layer<'_>],
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<Vec<u8>> {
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
    let mut output = blank(first.viewport, cancelled)?;
    for layer in layers {
        check(cancelled)?;
        paint(
            poses,
            first.viewport,
            layer,
            output.as_chunks_mut::<4>().0,
            cancelled,
        )?;
    }
    check(cancelled)?;
    Ok(output)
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
