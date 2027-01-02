//! Paints the tiles of one presentation moment. `eoc_show` alone composes them.
use std::num::NonZeroU64;

use eoc_model::{Object, SlideTransition, TransitionEffect};
use eoc_render::{
    CpuTile, DeviceRect, DisplayList, Draw, EMU_PER_LOGICAL_PX, Layout, Viewport, simd::Kernels,
};
use eoc_show::morph::{self, Morph};
use eoc_show::preview::{self, Layer, compose_onto};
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

    fn page(&self, color: [u8; 4], cancelled: &mut dyn FnMut() -> bool) -> Result<ImagePage> {
        let DeviceRect { width, height, .. } = self.area;
        let count = width as usize * height as usize;
        Ok(ImagePage {
            width,
            height,
            rgba: bitmap::plain(count, bitmap::premultiply(color), cancelled)?,
        })
    }

    /// One object of the scene on its own, no larger than what it draws.
    fn object(
        &self,
        output: &mut Output<'_>,
        slide: SlideId,
        root: usize,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<Option<CpuTile>> {
        let scene = &output.scenes[&slide];
        match &scene.roots[root] {
            scene::Root::Drawing(id) => {
                let key = self.list.key();
                let draw = Draw::Drawing {
                    id: *id,
                    angle: 0,
                    rgba: [0, 0, 0, 255],
                };
                let list = DisplayList::with_fonts(
                    output.snapshot,
                    0,
                    key.layout,
                    key.viewport,
                    &[draw],
                    output.fonts,
                )?;
                let area = bitmap::covered(&list);
                Ok(area.map(|area| list.paint(area, LIMIT)).transpose()?)
            }
            scene::Root::Structured(index) => {
                let item = &scene.items[*index];
                let (area, rgba) =
                    bitmap::structured(self.area, output.size, item, output.fonts, cancelled)?;
                Ok(Some(self.list.tile(area, &rgba)?))
            }
        }
    }
}

impl Output<'_> {
    fn still(
        &mut self,
        canvas: &Canvas,
        frame: &Frame,
        color: [u8; 4],
        cancelled: &mut dyn FnMut() -> bool,
    ) -> FrameResult<ImagePage> {
        let slide = frame.slide;
        let model = self.snapshot.model();
        let scene = self
            .scenes
            .get(&slide)
            .ok_or(Error::UnsupportedSlide(slide))?;
        let backdrop = Scenery {
            snapshot: self.snapshot,
            size: self.size,
            background: scene.background.as_ref(),
            fields: &scene.fields,
            roots: &[],
            items: &scene.items,
            medium: Medium::Window,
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
        let mut page = canvas.page(color, cancelled)?;
        let (bounds, dpi) = (canvas.bounds, canvas.dpi);
        scenery(&backdrop, self.fonts, &mut page, bounds, dpi, cancelled)?;
        let runs: Vec<_> = scene
            .roots
            .chunk_by(|a, b| !moves(a) && !moves(b))
            .map(|run| (run.len(), moves(&run[0]).then(|| id(&run[0]))))
            .collect();
        let mut first = 0;
        for (count, moving) in runs {
            let start = first;
            first += count;
            let Some(id) = moving else {
                let scene = &self.scenes[&slide];
                let still = Scenery {
                    snapshot: self.snapshot,
                    size: self.size,
                    background: None,
                    fields: &[],
                    roots: &scene.roots[start..first],
                    items: &scene.items,
                    medium: Medium::Window,
                };
                scenery(&still, self.fonts, &mut page, bounds, dpi, cancelled)?;
                continue;
            };
            let bounds = match model.object(id)? {
                Object::Drawing(_) => {
                    let shape = model.slide_geometry(id)?;
                    shape.visible_bounds.unwrap_or(shape.bounds)
                }
                _ => model.slide_frame(id)?.ok_or(Error::UnsupportedObject(id))?,
            };
            let Some(tile) = canvas.object(self, slide, start, cancelled)? else {
                continue;
            };
            let layer = Layer::Animated {
                tile: &tile,
                target: (id, Part::Object),
                bounds,
            };
            compose_onto(frame, &[layer], &mut page.rgba, cancelled)
                .map_err(FrameError::Compose)?;
        }
        Ok(page)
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
        let mut plan = Morph::new_until(self.snapshot, self.fonts, from, to, mode, cancelled)
            .map_err(FrameError::Morph)?;
        let mut images = BTreeMap::new();
        for id in plan.tables().to_vec() {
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
            plan.set_table_area(id, item.bounds)
                .map_err(FrameError::Morph)?;
        }
        let viewport = canvas.list.key().viewport;
        let pixels = plan
            .frame_until(self.fonts, viewport, progress, &images, cancelled)
            .map_err(FrameError::Morph)?;
        let mut page = canvas.page(color, cancelled)?;
        for (below, above) in page
            .rgba
            .chunks_mut(4 * 1_048_576)
            .zip(pixels.chunks(4 * 1_048_576))
        {
            checkpoint(cancelled)?;
            Kernels::active().blend(below, above);
        }
        Ok(page.rgba)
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
            None => self.still(&canvas, frame, color, cancelled)?.rgba,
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
                    let old = canvas.tile(&self.still(&canvas, from, color, cancelled)?)?;
                    let new = canvas.tile(&self.still(&canvas, frame, color, cancelled)?)?;
                    preview_until(transition, &old, &new, elapsed_ms, cancelled)
                        .map_err(FrameError::Transition)?
                }
            }
        };
        // Nothing drawn over an opaque page can make it transparent.
        if color[3] != 255 {
            Kernels::active().straighten(&mut rgba);
        }
        let image = ImagePage {
            width: canvas.area.width,
            height: canvas.area.height,
            rgba,
        };
        // Packing the channels can only be interrupted.
        PageImage::new(image, options, cancelled).map_err(|_| Error::Cancelled.into())
    }
}
