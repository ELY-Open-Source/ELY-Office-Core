use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use eoc_model::{ObjectId, SlideId, SlideRect};
use eoc_render::{
    Alpha, Canvas, CpuTiles, DeviceRect, DisplayList, Image, ImageFrame, PixelFormat, Placement,
    Point, RenderError, Scene, SceneLayer, Source, Target, TileFormat, Viewport,
};

use super::{
    Error, Layered, MAX_BYTES, Result, Scene as Sampled, Transform, blank, edge, paint_video,
    resting, warp,
};
use crate::media::video::VideoFrame;
use crate::timeline::{Frame, Part, Pose};

/// A layer that a presenter keeps on the GPU. Each kind draws like the same [`super::Layer`].
#[derive(Clone, Debug)]
pub enum Element<'a> {
    Static(Arc<DisplayList>),
    Animated {
        list: Arc<DisplayList>,
        target: (ObjectId, Part),
        /// The object's resting `visible_bounds`, or its `bounds` when it has no ink.
        bounds: SlideRect,
    },
    /// A finished background, chart, table or field, animated when it has a target.
    Picture {
        image: Arc<Image>,
        bounds: SlideRect,
        target: Option<(ObjectId, Part)>,
    },
    /// The image holds the pixels of the frame.
    Video {
        frame: &'a VideoFrame<'a>,
        image: Arc<Image>,
    },
}

impl Element<'_> {
    pub(crate) fn list(&self) -> Option<&DisplayList> {
        match self {
            Self::Static(list) | Self::Animated { list, .. } => Some(list),
            Self::Picture { .. } | Self::Video { .. } => None,
        }
    }
}

impl From<RenderError> for Error {
    fn from(error: RenderError) -> Self {
        match error {
            RenderError::StaleFrame => Self::IncompatibleFrames,
            RenderError::InvalidGeometry | RenderError::InvalidTile => Self::InvalidGeometry,
            _ => Self::Limit,
        }
    }
}

/// Builds the same picture as [`super::compose`] without painting it, except for objects that one
/// placement cannot describe. Those are painted here and passed on as pictures.
///
/// `MissingPose` also reports a layer that would hide an effect: a moving object given as
/// `Static`, or a whole group whose members move on their own. Give those members one by one.
pub fn scene(frame: &Frame, canvas: Canvas, elements: &[Element<'_>]) -> Result<Scene> {
    if canvas.version != frame.version {
        return Err(Error::IncompatibleFrames);
    }
    page(frame.slide, frame.into(), canvas, elements)
}

pub(crate) fn page(
    slide: SlideId,
    sampled: Sampled<'_>,
    canvas: Canvas,
    elements: &[Element<'_>],
) -> Result<Scene> {
    let viewport = canvas.viewport;
    let mut layers = Vec::with_capacity(elements.len());
    for (index, element) in elements.iter().enumerate() {
        let name = |object: ObjectId| number((slide, object, index));
        let (source, placement) = match element {
            Element::Static(list) => {
                let moves =
                    |id| sampled.steps.carried(id) || sampled.steps.parts(id).next().is_some();
                if list.commands().iter().any(|c| matches!(c.target, Target::Drawing(id) if moves(id) || sampled.steps.splits(id))) {
                    return Err(Error::MissingPose);
                }
                (Source::List(list.clone()), Some(Placement::default()))
            }
            Element::Animated {
                list,
                target,
                bounds,
            } => {
                if sampled.steps.splits(target.0) {
                    return Err(Error::MissingPose);
                }
                let transform = Transform::new(sampled, *target, *bounds)?;
                let source = Source::List(list.clone());
                match transform.placement(viewport) {
                    Err(Error::Uneven) => {
                        layers.extend(flat(canvas, &transform, source, name(target.0))?);
                        continue;
                    }
                    placement => (source, placement?),
                }
            }
            Element::Picture {
                image,
                bounds,
                target,
            } => {
                let [left, top] = [bounds.left_emu, bounds.top_emu].map(|v| v as f64);
                let right = left + bounds.width_emu as f64;
                let bottom = top + bounds.height_emu as f64;
                let corners = [[left, top], [right, top], [left, bottom]];
                let frame = ImageFrame {
                    corners: project(corners, viewport)?,
                    crop: [0., 0., 1., 1.],
                    smooth: true,
                };
                let source = Source::Image(image.clone(), frame);
                let Some(target) = target else {
                    layers.push(SceneLayer {
                        source,
                        placement: Placement::default(),
                    });
                    continue;
                };
                let transform = Transform::new(sampled, *target, *bounds)?;
                match transform.placement(viewport) {
                    Err(Error::Uneven) => {
                        layers.extend(flat(canvas, &transform, source, name(target.0))?);
                        continue;
                    }
                    placement => (source, placement?),
                }
            }
            Element::Video { frame, image } => {
                if frame.version() != canvas.version
                    || frame.page() != slide
                    || frame.size() != image.size()
                {
                    return Err(Error::IncompatibleFrames);
                }
                let placement = match video_transform(sampled, frame)?.placement(viewport) {
                    Err(Error::Uneven) => {
                        let mut output = blank(viewport, &mut || false)?;
                        let pixels = output.as_chunks_mut::<4>().0;
                        paint_video(sampled, frame, viewport, pixels, &mut || false)?;
                        let name = name(frame.object());
                        layers.push(picture(&output, screen(viewport), viewport, name)?);
                        continue;
                    }
                    placement => placement?,
                };
                let placement = placement.map(|placement| Placement {
                    opacity: placement.opacity * frame.opacity(),
                    ..placement
                });
                let [origin, right, _, below] = frame.corners();
                let frame = ImageFrame {
                    corners: project([origin, right, below], viewport)?,
                    crop: frame.visible(),
                    smooth: false,
                };
                (Source::Image(image.clone(), frame), placement)
            }
        };
        if let Some(placement) = placement {
            layers.push(SceneLayer { source, placement });
        }
    }
    Ok(Scene::page(canvas, layers)?)
}

fn number(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

fn screen(viewport: Viewport) -> DeviceRect {
    DeviceRect {
        x: 0,
        y: 0,
        width: viewport.width(),
        height: viewport.height(),
    }
}

/// Paints a layer where its poses take it. `None` means that nothing of it is visible.
fn flat(
    canvas: Canvas,
    transform: &Transform,
    source: Source,
    name: u64,
) -> Result<Option<SceneLayer>> {
    let viewport = canvas.viewport;
    let area = screen(viewport);
    let Some(extent) = transform.extent(resting(area, viewport)?, viewport)? else {
        return Ok(None);
    };
    let whole;
    let tiles;
    let pixels = match &source {
        Source::List(list) => {
            whole = list.paint(area, MAX_BYTES)?;
            whole.pixels()
        }
        Source::Image(..) => {
            let placement = Placement::default();
            let scene = Scene::page(canvas, vec![SceneLayer { source, placement }])?;
            let format = TileFormat {
                pixels: PixelFormat::Rgba8,
                row_alignment: 1,
            };
            let mut painter = CpuTiles::new(format, MAX_BYTES)?;
            let frame = painter.update(&scene)?;
            tiles = frame.compose(|id| frame.changed.iter().find(|tile| tile.id == id))?;
            &tiles
        }
    };
    let mut output = blank(viewport, &mut || false)?;
    warp(
        transform,
        viewport,
        (area, pixels.as_chunks::<4>().0),
        extent,
        output.as_chunks_mut::<4>().0,
        &mut || false,
    )?;
    picture(&output, extent, viewport, name).map(Some)
}

/// A part of a finished page as a layer. It keeps its name while its pixels change.
fn picture(page: &[u8], area: DeviceRect, viewport: Viewport, name: u64) -> Result<SceneLayer> {
    let (row, first) = (viewport.width() as usize * 4, area.x as usize * 4);
    let rows = page.chunks_exact(row).skip(area.y as usize);
    let cut = rows
        .take(area.height as usize)
        .flat_map(|line| &line[first..first + area.width as usize * 4]);
    let bytes: Arc<[u8]> = cut.copied().collect();
    let image = Image::new(
        name,
        number(&bytes),
        [area.width, area.height],
        area.width * 4,
        PixelFormat::Rgba8,
        Alpha::Premultiplied,
        bytes,
    )?;
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let frame = ImageFrame {
        smooth: false,
        ..[area.x, area.y, right, bottom].map(f64::from).into()
    };
    Ok(SceneLayer {
        source: Source::Image(Arc::new(image), frame),
        placement: Placement::default(),
    })
}

fn project(corners: [[f64; 2]; 3], viewport: Viewport) -> Result<[[f64; 2]; 3]> {
    let mut result = [[0.; 2]; 3];
    for (out, [x, y]) in result.iter_mut().zip(corners) {
        let at = edge(Point { x, y }, viewport)?;
        *out = [at.x, at.y];
    }
    Ok(result)
}

pub(super) fn video_transform(sampled: Sampled<'_>, video: &VideoFrame<'_>) -> Result<Transform> {
    // A media object is painted in one piece, whichever part its effects name.
    let id = video.object();
    let carried = sampled.steps.carried(id).then_some(Part::Object);
    let part = sampled.steps.parts(id).next().or(carried);
    match part.filter(|_| !video.full_screen()) {
        Some(part) => Transform::new(sampled, (id, part), video.bounds()),
        None => Ok(Transform {
            poses: vec![Layered {
                pose: Pose::initial(false),
                bounds: video.bounds(),
            }],
        }),
    }
}
