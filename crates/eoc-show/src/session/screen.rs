//! Audience pixels leave a session only through the surface that was current when they were drawn.
use super::*;
use crate::preview::{self, Layer};
use eoc_render::{FrameKey, Target, Viewport};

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
    /// Two pages are visible. Blend them with `transition::preview`.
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
                let scene = preview::Scene {
                    poses: &page.layers,
                    steps: &page.steps,
                };
                preview::stack(self.version, page.slide, scene, layers, cancelled)?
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
