use std::sync::Arc;

use eoc_model::{ObjectId, SlideId, SlideRect};
use eoc_render::{
    Canvas, DisplayList, Image, ImageFrame, Placement, Point, RenderError, Scene, SceneLayer,
    Source, Target, Viewport,
};

use super::{Error, Layered, Result, Scene as Sampled, Transform, edge};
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

/// Builds the same picture as [`super::compose`] without painting it.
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
    for element in elements {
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
                (Source::List(list.clone()), transform.placement(viewport)?)
            }
            Element::Picture {
                image,
                bounds,
                target,
            } => {
                let placement = match target {
                    Some(target) => {
                        Transform::new(sampled, *target, *bounds)?.placement(viewport)?
                    }
                    None => Some(Placement::default()),
                };
                let [left, top] = [bounds.left_emu, bounds.top_emu].map(|v| v as f64);
                let right = left + bounds.width_emu as f64;
                let bottom = top + bounds.height_emu as f64;
                let corners = [[left, top], [right, top], [left, bottom]];
                let frame = ImageFrame {
                    corners: project(corners, viewport)?,
                    crop: [0., 0., 1., 1.],
                    smooth: true,
                };
                (Source::Image(image.clone(), frame), placement)
            }
            Element::Video { frame, image } => {
                if frame.version() != canvas.version
                    || frame.page() != slide
                    || frame.size() != image.size()
                {
                    return Err(Error::IncompatibleFrames);
                }
                let placement = video_transform(sampled, frame)?.placement(viewport)?;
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
