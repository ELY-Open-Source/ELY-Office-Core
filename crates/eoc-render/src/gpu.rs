//! Draws scenes with wgpu inside the host process. Worker processes never enable this feature.
#[cfg(windows)]
#[allow(unsafe_code)]
mod d3d11;
mod engine;
mod patch;
mod presenter;
mod ring;
mod shader;
mod store;

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll, Waker};

pub use wgpu;

use crate::{PixelFormat, RenderError};
#[cfg(windows)]
pub use d3d11::{D3d11Frame, D3d11Link};
use eoc_model::memory::{Category, Charge, MemoryError, Scope};
pub use presenter::{
    Closing, Composition, Delivery, Drawing, Host, Limits, Presenter, Status, Usage,
};
pub use ring::Frame;

static NEXT_DEVICE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Tiles,
    Upload,
    Surface,
}

/// A step of the exchange between two graphics APIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exchange {
    Interface,
    CreateTexture,
    OpenTexture,
    CreateFence,
    OpenFence,
    PixelFormat,
    /// The host did not read what EOC wrote.
    HostRead,
    /// EOC did not read what the host wrote.
    HostWrite,
    DrawSignal,
    ReadSignal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuError {
    NoAdapter,
    /// Only a software rasterizer is present, which is slower than CPU tiles.
    SoftwareAdapter,
    UnsupportedBackend(wgpu::Backend),
    MissingLimit(&'static str),
    DeviceRefused(String),
    /// The graphics cards of both sides differ, given as EOC and host identifiers.
    AdapterMismatch(u64, u64),
    /// A native call failed with this code, or a verification failed with zero.
    Exchange(Exchange, i32),
    DeviceLost,
    /// Submitted work did not finish within the configured time.
    Stalled,
    OutOfMemory,
    Limit(Resource),
    Invalid(String),
    RestartLimit,
    Render(RenderError),
    /// Neither path can present. Document state is untouched.
    NoPresentation {
        gpu: Option<Box<GpuError>>,
        cpu: RenderError,
    },
}

impl std::fmt::Display for GpuError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for GpuError {}

impl From<RenderError> for GpuError {
    fn from(error: RenderError) -> Self {
        Self::Render(error)
    }
}

impl From<MemoryError> for GpuError {
    fn from(error: MemoryError) -> Self {
        Self::Render(error.into())
    }
}

/// Charges GPU memory and uploads to one document, or to nobody without a ledger.
#[derive(Clone, Debug)]
struct Payer {
    scope: Option<Scope>,
    /// Prefetch takes only what nobody else needs.
    optional: bool,
}

impl Payer {
    /// Room that disturbs no other cache, so the caller can first evict its own.
    fn spare(&self, category: Category, bytes: u64) -> Option<Charge> {
        match &self.scope {
            Some(scope) => scope.optional(category, bytes),
            None => Some(Charge::default()),
        }
    }

    fn demand(&self, category: Category, bytes: u64) -> Result<Charge, GpuError> {
        match &self.scope {
            Some(scope) if self.optional => scope.optional(category, bytes).ok_or(GpuError::Limit(
                if category == Category::Upload {
                    Resource::Upload
                } else {
                    Resource::Tiles
                },
            )),
            Some(scope) => Ok(scope.reserve(category, bytes)?),
            None => Ok(Charge::default()),
        }
    }

    fn allows_prefetch(&self) -> bool {
        self.scope
            .as_ref()
            .is_none_or(|scope| scope.ledger().allows_prefetch())
    }
}

/// Native wgpu futures are complete when returned.
fn ready<T>(future: impl Future<Output = T>) -> Result<T, GpuError> {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => Ok(value),
        Poll::Pending => Err(GpuError::Stalled),
    }
}

/// The host forwards the loss of its own device here, because wgpu keeps one callback per device.
#[derive(Clone, Debug, Default)]
pub struct Loss(Arc<AtomicBool>);

impl Loss {
    pub fn report(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_reported(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub backends: wgpu::Backends,
    pub power: wgpu::PowerPreference,
    /// Accept software rasterizers such as WARP and lavapipe.
    pub software: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            backends: wgpu::Backends::METAL | wgpu::Backends::DX12 | wgpu::Backends::VULKAN,
            power: wgpu::PowerPreference::LowPower,
            software: false,
        }
    }
}

/// One device generation. Resources of a lost generation are never used again.
#[derive(Clone, Debug)]
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
    loss: Loss,
    generation: u64,
}

fn required() -> wgpu::Limits {
    wgpu::Limits::downlevel_defaults()
}

fn check(limits: &wgpu::Limits) -> Result<(), GpuError> {
    let need = required();
    for (name, have, want) in [
        (
            "max_texture_dimension_2d",
            u64::from(limits.max_texture_dimension_2d),
            u64::from(store::PAGE),
        ),
        (
            "max_storage_buffers_per_shader_stage",
            u64::from(limits.max_storage_buffers_per_shader_stage),
            1,
        ),
        (
            "max_storage_buffer_binding_size",
            limits.max_storage_buffer_binding_size,
            store::CHUNK,
        ),
        ("max_buffer_size", limits.max_buffer_size, store::CHUNK),
        (
            "max_vertex_attributes",
            u64::from(limits.max_vertex_attributes),
            u64::from(need.max_vertex_attributes),
        ),
    ] {
        if have < want {
            return Err(GpuError::MissingLimit(name));
        }
    }
    Ok(())
}

fn supported(backend: wgpu::Backend) -> Result<(), GpuError> {
    match backend {
        wgpu::Backend::Metal | wgpu::Backend::Dx12 | wgpu::Backend::Vulkan => Ok(()),
        other => Err(GpuError::UnsupportedBackend(other)),
    }
}

impl Gpu {
    /// Shares the device and queue of the host. Report its loss through [`Gpu::loss`].
    pub fn from_host(device: wgpu::Device) -> Result<Self, GpuError> {
        let info = device.adapter_info();
        supported(info.backend)?;
        check(&device.limits())?;
        Ok(Self {
            queue: device.queue(),
            device,
            info,
            loss: Loss::default(),
            generation: NEXT_DEVICE.fetch_add(1, Ordering::Relaxed),
        })
    }

    /// Creates a device for a host whose own device cannot be shared.
    pub fn open(options: &Options) -> Result<Self, GpuError> {
        Self::open_where(options, |_| true)
    }

    fn open_where(
        options: &Options,
        wanted: impl Fn(&wgpu::Adapter) -> bool,
    ) -> Result<Self, GpuError> {
        let mut description = wgpu::InstanceDescriptor::new_without_display_handle();
        description.backends = options.backends;
        let instance = wgpu::Instance::new(description);
        let mut adapters = ready(instance.enumerate_adapters(options.backends))?;
        adapters.retain(|a| supported(a.get_info().backend).is_ok() && wanted(a));
        if adapters.is_empty() {
            return Err(GpuError::NoAdapter);
        }
        let is_software = |a: &wgpu::Adapter| a.get_info().device_type == wgpu::DeviceType::Cpu;
        if !options.software {
            adapters.retain(|a| !is_software(a));
            if adapters.is_empty() {
                return Err(GpuError::SoftwareAdapter);
            }
        }
        adapters.sort_by_key(|a| {
            let first = match options.power {
                wgpu::PowerPreference::HighPerformance => wgpu::DeviceType::DiscreteGpu,
                _ => wgpu::DeviceType::IntegratedGpu,
            };
            (is_software(a), a.get_info().device_type != first)
        });
        let mut refused = GpuError::NoAdapter;
        for adapter in &adapters {
            match Self::from_adapter(adapter) {
                Ok(gpu) => return Ok(gpu),
                Err(error) => refused = error,
            }
        }
        Err(refused)
    }

    fn from_adapter(adapter: &wgpu::Adapter) -> Result<Self, GpuError> {
        let limits = adapter.limits();
        check(&limits)?;
        let (device, queue) = ready(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("eoc"),
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: limits.max_texture_dimension_2d,
                ..required()
            },
            ..Default::default()
        }))?
        .map_err(|e| GpuError::DeviceRefused(e.to_string()))?;
        let loss = Loss::default();
        let report = loss.clone();
        device.set_device_lost_callback(move |_, _| report.report());
        Ok(Self {
            device,
            queue,
            info: adapter.get_info(),
            loss,
            generation: NEXT_DEVICE.fetch_add(1, Ordering::Relaxed),
        })
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    pub fn info(&self) -> &wgpu::AdapterInfo {
        &self.info
    }

    pub fn loss(&self) -> Loss {
        self.loss.clone()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    fn alive(&self) -> Result<(), GpuError> {
        if self.loss.is_reported() {
            Err(GpuError::DeviceLost)
        } else {
            Ok(())
        }
    }

    /// Keeps resources and their charges until the work submitted so far has finished.
    fn retire<T: Send + 'static>(&self, old: T) {
        if self.alive().is_ok() {
            self.queue.on_submitted_work_done(move || drop(old));
        }
    }

    /// wgpu calls back about a lost device only once its queue is empty. Until then it refuses
    /// work without an error, and a frame that was never drawn would reach the screen.
    fn submit(&self, commands: wgpu::CommandBuffer) -> Result<(), GpuError> {
        if self.queue.submit([commands]).is_none() {
            self.loss.report();
        }
        self.alive()
    }

    /// Runs completion callbacks without waiting.
    fn pump(&self) -> Result<(), GpuError> {
        self.alive()?;
        self.device
            .poll(wgpu::PollType::Poll)
            .map_err(|e| GpuError::Invalid(e.to_string()))?;
        self.alive()
    }

    /// Runs `work` and turns every device error it raises into a typed error.
    fn guarded<T>(&self, work: impl FnOnce() -> Result<T, GpuError>) -> Result<T, GpuError> {
        self.alive()?;
        let memory = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let result = work();
        let validation = ready(validation.pop())?;
        let internal = ready(internal.pop())?;
        let memory = ready(memory.pop())?;
        if memory.is_some() {
            return Err(GpuError::OutOfMemory);
        }
        self.alive()?;
        if let Some(error) = validation.or(internal) {
            return Err(GpuError::Invalid(error.to_string()));
        }
        result
    }
}

/// What the host does with its own swap chain after trying to acquire a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceAction {
    Present,
    PresentThenConfigure,
    /// Skip this window for now. Other windows and the document are unaffected.
    Pause,
    Configure,
    Recreate,
    Fail,
}

impl From<&wgpu::CurrentSurfaceTexture> for SurfaceAction {
    fn from(state: &wgpu::CurrentSurfaceTexture) -> Self {
        use wgpu::CurrentSurfaceTexture::*;
        match state {
            Success(_) => Self::Present,
            Suboptimal(_) => Self::PresentThenConfigure,
            Timeout | Occluded => Self::Pause,
            Outdated => Self::Configure,
            Lost => Self::Recreate,
            Validation => Self::Fail,
        }
    }
}

impl From<PixelFormat> for wgpu::TextureFormat {
    fn from(format: PixelFormat) -> Self {
        match format {
            PixelFormat::Rgba8 => Self::Rgba8Unorm,
            PixelFormat::Bgra8 => Self::Bgra8Unorm,
        }
    }
}
