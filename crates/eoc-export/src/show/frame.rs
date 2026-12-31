//! Paints the tiles of one presentation moment. `eoc_show` alone composes them.
use std::num::NonZeroU64;

use eoc_model::{Object, SlideTransition, TransitionEffect};
use eoc_render::{
    CpuTile, DeviceRect, DisplayList, EMU_PER_LOGICAL_PX, Layout, Viewport, simd::Kernels,
};
use eoc_show::morph::{self, Morph};
use eoc_show::preview::{self, Layer, compose_until};
use eoc_show::timeline::{Frame, Part};
use eoc_show::transition::{PreviewError, preview_until};

use super::bitmap::{Scenery, scenery};
use super::*;
use crate::image::ImageOptions;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Output(Error),
    Compose(preview::Error),
    Transition(PreviewError),
    Morph(morph::Error),
    /// The animation moves a paragraph, background, series or group member separately.
    UnsupportedPart(ObjectId),
}

impl<T: Into<Error>> From<T> for FrameError {
    fn from(value: T) -> Self {
        Self::Output(value.into())
    }
}

type FrameResult<T> = std::result::Result<T, FrameError>;

/// The page being left while a transition plays, in the state it had at that moment.
#[derive(Clone, Copy, Debug)]
pub struct Entrance<'a> {
    pub from: &'a Frame,
    pub transition: &'a SlideTransition,
    pub elapsed_ms: u32,
}

struct Canvas {
    list: DisplayList,
    area: DeviceRect,
    bounds: SlideRect,
    dpi: Resolution,
}

impl Canvas {
    fn new(output: &Output<'_>, dpi: Resolution) -> Result<Self> {
        let SlideSize {
            width_emu,
            height_emu,
        } = output.size;
        let width = bitmap::pixels(width_emu, dpi)?;
        let height = bitmap::pixels(height_emu, dpi)?;
        if width == 0 || height == 0 {
            return Err(Error::InvalidResolution);
        }
        if u64::from(width) * u64::from(height) > (LIMIT / 4) as u64 {
            return Err(Error::Limit);
        }
        let layout = Layout {
            content_width_emu: NonZeroU64::new(width_emu).ok_or(Error::InvalidLayout)?,
            content_height_emu: NonZeroU64::new(height_emu).ok_or(Error::InvalidLayout)?,
        };
        let scale = (f64::from(width) / width_emu as f64)
            .min(f64::from(height) / height_emu as f64)
            * EMU_PER_LOGICAL_PX as f64;
        let viewport = Viewport::new(width, height, scale, 1.)?;
        Ok(Self {
            list: DisplayList::new(output.snapshot, 0, layout, viewport, &[])?,
            area: DeviceRect {
                x: 0,
                y: 0,
                width,
                height,
            },
            bounds: SlideRect {
                left_emu: 0,
                top_emu: 0,
                width_emu,
                height_emu,
            },
            dpi,
        })
    }

    fn tile(&self, page: &ImagePage) -> Result<CpuTile> {
        Ok(self.list.tile(self.area, &page.rgba)?)
    }

    fn page(&self, color: [u8; 4]) -> Result<ImagePage> {
        let DeviceRect { width, height, .. } = self.area;
        let count = width as usize * height as usize;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).map_err(|_| Error::Limit)?;
        pixels.resize(count, bitmap::premultiply(color));
        Ok(ImagePage {
            width,
            height,
            rgba: pixels.into_flattened(),
        })
    }
}

impl Output<'_> {
    fn still(
        &mut self,
        canvas: &Canvas,
        frame: &Frame,
        color: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> FrameResult<CpuTile> {
        let slide = frame.slide;
        let model = self.snapshot.model();
        let scene = self
            .scenes
            .get(&slide)
            .ok_or(Error::UnsupportedSlide(slide))?;
        let part = |roots| Scenery {
            snapshot: self.snapshot,
            size: self.size,
            background: None,
            fields: &[],
            roots,
            items: &scene.items,
        };
        let backdrop = Scenery {
            background: scene.background.as_ref(),
            fields: &scene.fields,
            ..part(&[])
        };
        let id = |root: &scene::Root| match root {
            scene::Root::Drawing(id) => *id,
            scene::Root::Structured(index) => scene.items[*index].id,
        };
        let roots: BTreeSet<_> = scene.roots.iter().map(id).collect();
        if let Some((id, _)) = frame
            .layers
            .keys()
            .find(|(id, part)| *part != Part::Object || !roots.contains(id))
        {
            return Err(FrameError::UnsupportedPart(*id));
        }
        let moves = |root: &scene::Root| frame.layers.contains_key(&(id(root), Part::Object));
        let mut page = canvas.page(color)?;
        let (bounds, dpi) = (canvas.bounds, canvas.dpi);
        scenery(&backdrop, self.fonts, &mut page, bounds, dpi, cancelled)?;
        for run in scene.roots.chunk_by(|a, b| !moves(a) && !moves(b)) {
            if !moves(&run[0]) {
                scenery(&part(run), self.fonts, &mut page, bounds, dpi, cancelled)?;
                continue;
            }
            let id = id(&run[0]);
            let mut layer = canvas.page([0; 4])?;
            scenery(&part(run), self.fonts, &mut layer, bounds, dpi, cancelled)?;
            let below = canvas.tile(&page)?;
            let moving = canvas.tile(&layer)?;
            let bounds = match model.object(id)? {
                Object::Drawing(_) => {
                    let shape = model.slide_geometry(id)?;
                    shape.visible_bounds.unwrap_or(shape.bounds)
                }
                _ => model.slide_frame(id)?.ok_or(Error::UnsupportedObject(id))?,
            };
            // One moving object at a time keeps two page tiles in memory, however many move.
            let layers = [
                Layer::Static(&below),
                Layer::Animated {
                    tile: &moving,
                    target: (id, Part::Object),
                    bounds,
                },
            ];
            page.rgba = compose_until(frame, &layers, cancelled).map_err(FrameError::Compose)?;
        }
        Ok(canvas.tile(&page)?)
    }

    fn morph(
        &mut self,
        canvas: &Canvas,
        [from, to]: [&Frame; 2],
        mode: eoc_model::MorphMode,
        progress: f64,
        color: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> FrameResult<Vec<u8>> {
        let plan = Morph::new_until(self.snapshot, self.fonts, from, to, mode, cancelled)
            .map_err(FrameError::Morph)?;
        let mut images = BTreeMap::new();
        for &id in plan.tables() {
            let mut items = self.scenes.values().flat_map(|scene| &scene.items);
            let item = items
                .find(|item| item.id == id)
                .ok_or(Error::UnsupportedObject(id))?;
            let scene::Ink::Structured(data) = &item.ink else {
                return Err(Error::UnsupportedObject(id).into());
            };
            let area = bitmap::subrect(canvas.area, self.size, item.bounds)?;
            let image = data.image(self.fonts, area.width, area.height, cancelled)?;
            images.insert(id, image);
        }
        let viewport = canvas.list.key().viewport;
        let pixels = plan
            .frame_until(self.fonts, viewport, progress, &images, cancelled)
            .map_err(FrameError::Morph)?;
        let below = canvas.tile(&canvas.page(color)?)?;
        let above = canvas.list.tile(canvas.area, &pixels)?;
        let layers = [Layer::Static(&below), Layer::Static(&above)];
        compose_until(to, &layers, cancelled).map_err(FrameError::Compose)
    }

    /// Draw one moment of a presentation. The output must cover every slide it shows.
    pub fn frame_image(
        &mut self,
        frame: &Frame,
        entrance: Option<Entrance<'_>>,
        options: &ImageOptions,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> FrameResult<PageImage> {
        checkpoint(cancelled)?;
        let resolution = Resolution::dpi(options.dpi).ok_or(Error::InvalidResolution)?;
        let canvas = Canvas::new(self, resolution)?;
        let color = options.background;
        let mut rgba = match entrance {
            None => {
                let page = self.still(&canvas, frame, color, cancelled)?;
                page.pixels().to_vec()
            }
            Some(Entrance {
                from,
                transition,
                elapsed_ms,
            }) => {
                if let TransitionEffect::Morph(mode) = transition.effect {
                    let total = transition.effective_duration_ms().unwrap_or(0).max(1);
                    let progress = f64::from(elapsed_ms.min(total)) / f64::from(total);
                    let pages = [from, frame];
                    self.morph(&canvas, pages, mode, progress, color, cancelled)?
                } else {
                    let old = self.still(&canvas, from, color, cancelled)?;
                    let new = self.still(&canvas, frame, color, cancelled)?;
                    preview_until(transition, &old, &new, elapsed_ms, cancelled)
                        .map_err(FrameError::Transition)?
                }
            }
        };
        Kernels::active().straighten(&mut rgba);
        let image = ImagePage {
            width: canvas.area.width,
            height: canvas.area.height,
            rgba,
        };
        // Packing the channels can only be interrupted.
        PageImage::new(image, options, cancelled).map_err(|_| Error::Cancelled.into())
    }
}
