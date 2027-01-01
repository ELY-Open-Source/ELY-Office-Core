use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use eoc_model::memory::{Category, Charge};

#[cfg(windows)]
use super::d3d11::{D3d11Link, Shared};
use super::engine::Drawn;
use super::{Gpu, GpuError, Payer, Resource};
use crate::{DeviceRect, FrameKey, PixelFormat, Redraw};

const FREE: u8 = 0;
const HELD: u8 = 1;
/// The reader has queued its last read, marked by a fence value.
#[cfg(windows)]
const READING: u8 = 2;
/// The reader never reported completion, so the surface is never written again.
const ABANDONED: u8 = 3;

#[derive(Debug, Default)]
pub(super) struct State {
    phase: AtomicU8,
    #[cfg(windows)]
    read: std::sync::atomic::AtomicU64,
}

impl State {
    fn set(&self, phase: u8) {
        self.phase.store(phase, Ordering::Release);
    }

    #[cfg(windows)]
    pub(super) fn reading(&self, value: u64) {
        self.read.store(value, Ordering::Release);
        self.set(READING);
    }

    #[cfg(windows)]
    pub(super) fn abandon(&self) {
        self.set(ABANDONED);
    }
}

pub(super) struct Surface {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    size: [u32; 2],
    state: Arc<State>,
    drawn: Arc<AtomicBool>,
    #[cfg(windows)]
    shared: Option<Arc<Shared>>,
    room: Arc<Charge>,
}

impl Surface {
    pub(super) fn view(&self) -> &wgpu::TextureView {
        &self.view
    }

    /// Returns an exported texture to the state that the other API expects.
    pub(super) fn finish(&self, encoder: &mut wgpu::CommandEncoder) {
        #[cfg(windows)]
        if self.shared.is_some() {
            super::d3d11::hand_over(encoder, &self.texture);
        }
        #[cfg(not(windows))]
        let _ = encoder;
    }

    /// Queues the completion signal for the next submission.
    pub(super) fn signal(&self, gpu: &Gpu) -> Result<(), GpuError> {
        #[cfg(windows)]
        if let Some(shared) = &self.shared {
            return shared.signal(gpu);
        }
        let _ = gpu;
        Ok(())
    }

    fn is_free(&self) -> bool {
        self.drawn.load(Ordering::Acquire)
            && match self.state.phase.load(Ordering::Acquire) {
                FREE => true,
                #[cfg(windows)]
                READING => self
                    .shared
                    .as_ref()
                    .is_some_and(|s| s.is_read(self.state.read.load(Ordering::Acquire))),
                _ => false,
            }
    }
}

/// How finished surfaces reach the host's compositor.
#[derive(Clone)]
pub(super) enum Link {
    SameDevice,
    #[cfg(windows)]
    D3d11(Arc<D3d11Link>),
}

pub(super) struct Ring {
    surfaces: Vec<Surface>,
    limit: usize,
    format: PixelFormat,
    link: Link,
}

impl Ring {
    pub(super) fn new(limit: usize, format: PixelFormat, link: Link) -> Self {
        Self {
            surfaces: Vec::new(),
            limit,
            format,
            link,
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        let pixels = |s: &Surface| u64::from(s.size[0]) * u64::from(s.size[1]);
        self.surfaces.iter().map(|s| pixels(s) * 4).sum()
    }

    /// Drops surfaces that nobody reads.
    pub(super) fn trim(&mut self) {
        self.surfaces.retain(|s| !s.is_free());
    }

    /// A surface with no pending work or reader, or `None` while all are busy.
    pub(super) fn acquire(
        &mut self,
        gpu: &Gpu,
        payer: &Payer,
        size: [u32; 2],
    ) -> Result<Option<usize>, GpuError> {
        self.surfaces.retain(|s| {
            s.state.phase.load(Ordering::Acquire) != ABANDONED && (s.size == size || !s.is_free())
        });
        let free = |s: &Surface| s.size == size && s.is_free();
        if let Some(found) = self.surfaces.iter().position(free) {
            return Ok(Some(found));
        }
        if self.surfaces.len() >= self.limit {
            return Ok(None);
        }
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if size[0] > limit || size[1] > limit {
            return Err(GpuError::Limit(Resource::Surface));
        }
        let bytes = u64::from(size[0]) * u64::from(size[1]) * 4;
        let room = payer.demand(Category::Gpu, bytes)?;
        let surface = gpu.guarded(|| self.create(gpu, size, room))?;
        self.surfaces.push(surface);
        Ok(Some(self.surfaces.len() - 1))
    }

    fn create(&self, gpu: &Gpu, size: [u32; 2], room: Charge) -> Result<Surface, GpuError> {
        #[cfg(windows)]
        let mut shared = None;
        let texture = match &self.link {
            Link::SameDevice => gpu.device.create_texture(&description(size, self.format)),
            #[cfg(windows)]
            Link::D3d11(link) => {
                let (texture, handle) = link.surface(gpu, size, self.format)?;
                shared = Some(Arc::new(handle));
                texture
            }
        };
        Ok(Surface {
            view: texture.create_view(&wgpu::TextureViewDescriptor::default()),
            texture,
            size,
            state: Arc::default(),
            drawn: Arc::new(AtomicBool::new(true)),
            #[cfg(windows)]
            shared,
            room: Arc::new(room),
        })
    }

    pub(super) fn surface(&self, index: usize) -> &Surface {
        &self.surfaces[index]
    }

    pub(super) fn publish(
        &mut self,
        index: usize,
        gpu: &Gpu,
        key: FrameKey,
        drawn: &Drawn,
    ) -> Frame {
        let surface = &mut self.surfaces[index];
        surface.drawn = drawn.done.clone();
        surface.state.set(HELD);
        Frame {
            key,
            damage: drawn.damage.clone(),
            redraws: drawn.redraws.clone(),
            reused_tiles: drawn.reused,
            uploaded_bytes: drawn.uploaded,
            quads: drawn.quads,
            format: self.format,
            texture: surface.texture.clone(),
            gpu: gpu.clone(),
            state: surface.state.clone(),
            drawn: surface.drawn.clone(),
            #[cfg(windows)]
            shared: surface.shared.clone(),
            #[cfg(windows)]
            opened: false,
            _room: surface.room.clone(),
        }
    }
}

pub(super) fn description(
    [width, height]: [u32; 2],
    format: PixelFormat,
) -> wgpu::TextureDescriptor<'static> {
    wgpu::TextureDescriptor {
        label: Some("eoc surface"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: format.into(),
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

/// A finished screen in premultiplied sRGB. EOC does not write it again while this value lives.
///
/// Submit the commands that read the texture before dropping the frame.
#[derive(Debug)]
pub struct Frame {
    pub key: FrameKey,
    /// Screen areas that differ from the previous delivery.
    pub damage: Vec<DeviceRect>,
    pub redraws: Vec<Redraw>,
    pub reused_tiles: usize,
    pub uploaded_bytes: u64,
    /// Rectangles drawn for this frame, on the screen and off it.
    pub quads: u32,
    pub format: PixelFormat,
    texture: wgpu::Texture,
    gpu: Gpu,
    state: Arc<State>,
    drawn: Arc<AtomicBool>,
    #[cfg(windows)]
    shared: Option<Arc<Shared>>,
    #[cfg(windows)]
    opened: bool,
    /// The host may keep the texture after the window has closed.
    _room: Arc<Charge>,
}

impl Frame {
    /// The texture on the device that drew it. Reads on its queue follow the drawing.
    pub fn texture(&self) -> &wgpu::Texture {
        &self.texture
    }

    pub fn device_generation(&self) -> u64 {
        self.gpu.generation
    }

    /// Whether the GPU has finished drawing. Updated while the presenter advances.
    pub fn is_drawn(&self) -> bool {
        self.drawn.load(Ordering::Acquire)
    }

    #[cfg(windows)]
    pub(super) fn open(&mut self) -> Option<(Arc<Shared>, Arc<State>)> {
        let shared = self.shared.clone()?;
        self.opened = true;
        Some((shared, self.state.clone()))
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        #[cfg(windows)]
        if self.opened {
            return;
        }
        if self.gpu.loss.is_reported() {
            return;
        }
        let state = self.state.clone();
        self.gpu
            .queue
            .on_submitted_work_done(move || state.set(FREE));
    }
}
