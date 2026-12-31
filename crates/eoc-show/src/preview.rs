//! Composites independent premultiplied RGBA8 layers from one sampled slide timeline.
use std::collections::BTreeMap;

use eoc_model::{ObjectId, SlideId, SlideRect, Version};
use eoc_render::{CpuTile, DevicePoint, DeviceRect, Point, Rect, Viewport, simd::Kernels};

use crate::media::video::VideoFrame;
use crate::timeline::{Frame, Part, Pose, Steps};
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
pub(crate) type Poses = BTreeMap<(ObjectId, Part), Pose>;

/// The sampled effects of one slide.
#[derive(Clone, Copy)]
pub(crate) struct Scene<'a> {
    pub poses: &'a Poses,
    pub steps: &'a Steps,
}

struct Layered {
    pose: Pose,
    bounds: SlideRect,
}

struct Transform {
    /// From the whole object inwards. A part without effects has none.
    poses: Vec<Layered>,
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
    fn new(scene: Scene<'_>, target: (ObjectId, Part), bounds: SlideRect) -> Result<Self> {
        let poses = scene
            .steps
            .around(scene.poses, target)
            .ok_or(Error::MissingPose)?
            .into_iter()
            .map(|(_, pose, own)| {
                valid(pose)
                    .then_some(Layered {
                        pose,
                        bounds: own.unwrap_or(bounds),
                    })
                    .ok_or(Error::InvalidGeometry)
            })
            .collect::<Result<_>>()?;
        Ok(Self { poses })
    }

    fn opacity(&self) -> f64 {
        self.poses.iter().map(|layer| layer.pose.opacity).product()
    }

    /// Where content of the given resting area can appear.
    /// Only a partial clip ends at the bounds, as text and members may overhang them.
    fn extent(&self, mut area: Rect, viewport: Viewport) -> Result<Option<DeviceRect>> {
        for Layered { pose, bounds: b } in self.poses.iter().rev() {
            let rect = Rect::from_emu(b.left_emu, b.top_emu, b.width_emu, b.height_emu)
                .map_err(|_| Error::InvalidGeometry)?;
            let [left, top, right, bottom] = pose.clip;
            if !pose.visible
                || pose.scale == 0.
                || pose.opacity == 0.
                || left == right
                || top == bottom
            {
                return Ok(None);
            }
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            if pose.clip != [0., 0., 1., 1.] {
                area = Rect {
                    left: area.left.max(rect.left + left * width),
                    top: area.top.max(rect.top + top * height),
                    right: area.right.min(rect.left + right * width),
                    bottom: area.bottom.min(rect.top + bottom * height),
                };
                if area.left >= area.right || area.top >= area.bottom {
                    return Ok(None);
                }
            }
            let [dx, dy] = pose.offset_emu;
            let place = |v: f64, center: f64, by: f64| (v - center) * pose.scale + center + by;
            let x = |v| place(v, rect.left.midpoint(rect.right), dx);
            let y = |v| place(v, rect.top.midpoint(rect.bottom), dy);
            area = Rect {
                left: x(area.left),
                top: y(area.top),
                right: x(area.right),
                bottom: y(area.bottom),
            };
        }
        area.validate().map_err(|_| Error::InvalidGeometry)?;
        Ok(viewport.device_bounds(area))
    }

    fn local(&self, mut point: [f64; 2]) -> Option<[f64; 2]> {
        for Layered { pose, bounds } in &self.poses {
            point = pose.reach(*bounds, point)?;
        }
        Some(point)
    }

    fn source(&self, viewport: Viewport, x: u32, y: u32) -> Result<Option<DevicePoint>> {
        let point = viewport
            .unproject(DevicePoint {
                x: f64::from(x) + 0.5,
                y: f64::from(y) + 0.5,
            })
            .map_err(|_| Error::InvalidGeometry)?;
        let Some(local) = self.local([point.x, point.y]) else {
            return Ok(None);
        };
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
    // A media object is painted in one piece, whichever part its effects name.
    let part = scene.steps.parts(video.object()).next();
    let transform = match part.filter(|_| !video.full_screen()) {
        Some(part) => Transform::new(scene, (video.object(), part), video.bounds())?,
        None => Transform {
            poses: vec![Layered {
                pose: Pose::initial(false),
                bounds: video.bounds(),
            }],
        },
    };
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
            let Some(front) = transform
                .local([point.x, point.y])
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
    let scene = Scene {
        poses: &frame.layers,
        steps: &frame.steps,
    };
    stack(frame.version, frame.slide, scene, layers, cancelled)
}

pub(crate) fn stack(
    version: Version,
    slide: SlideId,
    scene: Scene<'_>,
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
            scene,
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
