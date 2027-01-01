//! Audience pixels leave a session only through the surface that was current when they were drawn.
use super::*;
use crate::preview::{self, Element, Layer};
use eoc_model::TransitionEffect;
use eoc_render::{
    Canvas, FrameKey, Image, ImageFrame, Passage, Placement, Scene, SceneLayer, Source, Target,
    Viewport,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Audience,
    Presenter,
}

#[derive(Clone, Debug)]
pub struct Surface {
    binding: Arc<()>,
    version: Version,
    generation: u64,
    target: u64,
    role: Role,
}

impl Surface {
    pub fn target(&self) -> u64 {
        self.target
    }

    pub fn role(&self) -> Role {
        self.role
    }
}

/// Why a finished frame may no longer be shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stale {
    Exited,
    Revoked,
    WrongTarget,
    Generation,
    Version,
}

/// What an audience window may keep while no output is confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cover {
    Black,
    LastFrame,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PictureError {
    NotAudience,
    /// A caret, selection, comment or handle was drawn into the tile.
    Private(Target),
    WrongViewport,
    /// Two pages are visible. Blend them with `transition::preview`, or pass both to `scene`.
    InTransition,
    Layers(preview::Error),
}

impl From<preview::Error> for PictureError {
    fn from(value: preview::Error) -> Self {
        Self::Layers(value)
    }
}

/// Opaque RGBA8 audience pixels. `Show::take` releases them if they are still current.
#[derive(Debug)]
pub struct Picture {
    surface: Surface,
    viewport: Viewport,
    pixels: Vec<u8>,
}

impl Picture {
    pub fn viewport(&self) -> Viewport {
        self.viewport
    }
}

impl Surface {
    /// Paints the audience page back to front. It needs no session and can run on another thread.
    pub fn picture(
        &self,
        audience: &Audience,
        viewport: Viewport,
        layers: &[Layer<'_>],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> std::result::Result<Picture, PictureError> {
        if self.role != Role::Audience {
            return Err(PictureError::NotAudience);
        }
        let mut pixels = match audience {
            Audience::Black | Audience::End => preview::blank(viewport, cancelled)?,
            Audience::Slide(page) => {
                if page.transition.is_some() {
                    return Err(PictureError::InTransition);
                }
                for tile in layers.iter().filter_map(Layer::tile) {
                    if let Some(mark) = tile.overlay() {
                        return Err(PictureError::Private(mark));
                    }
                    if tile.key().viewport != viewport {
                        return Err(PictureError::WrongViewport);
                    }
                }
                preview::stack(self.version, page.slide, page.into(), layers, cancelled)?
            }
        };
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(Picture {
            surface: self.clone(),
            viewport,
            pixels,
        })
    }
}

/// What an audience scene is built from.
#[derive(Clone, Copy, Debug)]
pub enum Pages<'a> {
    One(&'a [Element<'a>]),
    /// Both pages of `Show::transition_frames`, each with its own elements.
    Two([(&'a Frame, &'a [Element<'a>]); 2]),
    /// A premultiplied page from `morph::Morph::frame`.
    Morph(&'a Arc<Image>),
}

/// An opaque audience scene. `Show::release` hands it out if it is still current.
#[derive(Debug)]
pub struct AudienceScene {
    surface: Surface,
    scene: Scene,
}

impl AudienceScene {
    /// Check it with `Show::admit` again when the presenter delivers the frame.
    pub fn surface(&self) -> &Surface {
        &self.surface
    }
}

impl<'a> From<&'a AudiencePage> for preview::Scene<'a> {
    fn from(page: &'a AudiencePage) -> Self {
        Self {
            poses: &page.layers,
            steps: &page.steps,
        }
    }
}

fn refuse_marks(elements: &[Element<'_>]) -> std::result::Result<(), PictureError> {
    let marks = elements
        .iter()
        .filter_map(Element::list)
        .flat_map(|list| list.commands())
        .map(|command| command.target);
    match marks.into_iter().find(|t| matches!(t, Target::Overlay(..))) {
        Some(mark) => Err(PictureError::Private(mark)),
        None => Ok(()),
    }
}

impl Surface {
    /// Describes the audience page for a presenter instead of painting it like `picture`.
    pub fn scene(
        &self,
        audience: &Audience,
        canvas: Canvas,
        pages: Pages<'_>,
    ) -> std::result::Result<AudienceScene, PictureError> {
        if self.role != Role::Audience {
            return Err(PictureError::NotAudience);
        }
        let stale = PictureError::Layers(preview::Error::IncompatibleFrames);
        if canvas.version != self.version {
            return Err(stale);
        }
        let build = |slide, sampled: preview::Scene<'_>, elements: &[Element<'_>]| {
            refuse_marks(elements)?;
            let lists = elements.iter().filter_map(Element::list);
            if lists
                .into_iter()
                .any(|l| l.key().viewport != canvas.viewport)
            {
                return Err(PictureError::WrongViewport);
            }
            Ok(preview::page(slide, sampled, canvas, elements)?)
        };
        let scene = match audience {
            Audience::Black | Audience::End => {
                Scene::page(canvas, Vec::new()).map_err(preview::Error::from)?
            }
            Audience::Slide(page) => match (page.transition, pages) {
                (None, Pages::One(elements)) => build(page.slide, page.into(), elements)?,
                (None, _) => return Err(stale),
                (Some(transition), Pages::Two([(from, old), (to, new)])) => {
                    if [from.slide, to.slide] != [transition.from, page.slide]
                        || [from.version, to.version] != [self.version; 2]
                    {
                        return Err(stale);
                    }
                    let (at, total) = (transition.progress_ms, transition.duration_ms);
                    let passage = Passage::new(transition.effect, at, total)
                        .ok_or(PictureError::InTransition)?;
                    let old = build(from.slide, from.into(), old)?;
                    let new = build(to.slide, to.into(), new)?;
                    Scene::between(old, new, passage).map_err(preview::Error::from)?
                }
                (Some(transition), Pages::Morph(image))
                    if matches!(transition.effect, TransitionEffect::Morph(_)) =>
                {
                    let viewport = canvas.viewport;
                    if image.size() != [viewport.width(), viewport.height()] {
                        return Err(PictureError::WrongViewport);
                    }
                    let [right, bottom] = image.size().map(f64::from);
                    let frame = ImageFrame {
                        smooth: false,
                        ..[0., 0., right, bottom].into()
                    };
                    let layer = SceneLayer {
                        source: Source::Image(image.clone(), frame),
                        placement: Placement::default(),
                    };
                    Scene::page(canvas, vec![layer]).map_err(preview::Error::from)?
                }
                (Some(_), _) => return Err(PictureError::InTransition),
            },
        };
        Ok(AudienceScene {
            surface: self.clone(),
            scene: scene.opaque(),
        })
    }
}

impl Playback {
    pub(super) fn surface(&self, target: u64, role: Role) -> Surface {
        Surface {
            binding: Arc::clone(&self.binding),
            version: self.snapshot.version(),
            generation: self.generation,
            target,
            role,
        }
    }

    pub(super) fn revoke(&mut self) {
        let old = std::mem::take(&mut self.binding);
        if self.outputs.take().is_some() {
            self.lost = Some(old);
        }
    }
}

impl Show {
    /// Checks a surface and the source frames drawn for it just before they are presented.
    pub fn admit(
        &self,
        surface: &Surface,
        target: u64,
        frames: &[FrameKey],
    ) -> std::result::Result<(), Stale> {
        let state = self.live.as_ref().ok_or(Stale::Exited)?;
        if state.outputs.is_none() || !Arc::ptr_eq(&state.binding, &surface.binding) {
            return Err(Stale::Revoked);
        }
        if target != surface.target {
            return Err(Stale::WrongTarget);
        }
        if state.generation != surface.generation {
            return Err(Stale::Generation);
        }
        if frames
            .iter()
            .any(|key| key.version != state.snapshot.version())
        {
            return Err(Stale::Version);
        }
        Ok(())
    }

    pub fn accepts(&self, surface: &Surface, target: u64) -> bool {
        self.admit(surface, target, &[]).is_ok()
    }

    /// The scene for `Presenter::request`, if its surface is still current.
    pub fn release(&self, scene: AudienceScene, target: u64) -> std::result::Result<Scene, Stale> {
        self.admit(&scene.surface, target, &[scene.scene.key()])?;
        Ok(scene.scene)
    }

    pub fn take(&self, picture: Picture, target: u64) -> std::result::Result<Vec<u8>, Stale> {
        self.admit(&picture.surface, target, &[])?;
        Ok(picture.pixels)
    }

    /// Only an audience frame from the current or just lost outputs may stay on screen.
    pub fn cover(&self, shown: Option<&Surface>) -> Cover {
        let safe = self
            .live
            .as_ref()
            .zip(shown)
            .is_some_and(|(state, surface)| {
                let ours = Arc::ptr_eq(&state.binding, &surface.binding)
                    || state
                        .lost
                        .as_ref()
                        .is_some_and(|lost| Arc::ptr_eq(lost, &surface.binding));
                ours && surface.role == Role::Audience
                    && !state.black
                    && surface.generation >= state.withdrawn
            });
        if safe { Cover::LastFrame } else { Cover::Black }
    }

    /// True when the show was playing until its outputs were lost. Resume it once they are bound.
    pub fn interrupted(&self) -> Result<bool> {
        Ok(self.state()?.interrupted)
    }
}
