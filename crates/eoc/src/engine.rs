mod capability;
mod fonts;

pub use capability::{
    Feature, FormatSupport, InstructionSet, Instructions, Support, SupportReason,
};
pub use fonts::{FontSource, FontSourceReport};

use std::num::NonZeroUsize;
use std::sync::Arc;
#[cfg(feature = "gpu")]
use std::sync::PoisonError;

use crate::model::DocumentId;
use crate::model::memory::{self, Ledger};
use crate::model::tasks::{self, Scheduler, TaskSpec};
use crate::text::Fonts;
use crate::{Queue, Session, Task, TaskContext, TaskError, TypesetError};
use fonts::FontStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    Closed,
    InvalidLimit,
    ResourceLimit,
}

impl From<tasks::Error> for EngineError {
    fn from(error: tasks::Error) -> Self {
        match error {
            tasks::Error::QueueFull => Self::ResourceLimit,
            // Submission has no dependencies and never waits.
            _ => Self::Closed,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Threads that may run EOC work at the same time. Change it later with
    /// `Scheduler::set_limit`.
    pub parallelism: NonZeroUsize,
    pub queued_tasks: usize,
    /// Process quota of the engine's ledger, shared with every session that uses it.
    pub memory_bytes: u64,
    /// Pixel bytes of a single tile.
    pub tile_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            parallelism: tasks::available_compute().unwrap_or(NonZeroUsize::MIN),
            queued_tasks: 256,
            memory_bytes: 1 << 30,
            tile_bytes: crate::render::MAX_PIXEL_BYTES,
        }
    }
}

/// Input limits built into this version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputLimits {
    pub expanded_bytes: usize,
    pub xml_depth: usize,
    pub picture_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderBackend {
    Cpu,
    Metal,
    Direct3d12,
    Vulkan,
}

/// The device that the host draws with, and the flag that reports its loss.
#[cfg(feature = "gpu")]
type Device = (RenderBackend, crate::render::gpu::Loss);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineInfo {
    pub version: &'static str,
    pub instructions: Instructions,
    pub backend: RenderBackend,
    pub limits: Limits,
    pub input_limits: InputLimits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EngineUsage {
    pub threads: usize,
    pub running_tasks: usize,
    pub queued_tasks: usize,
    pub memory_bytes: u64,
    pub peak_memory_bytes: u64,
}

/// Limits, font sources and the scheduler shared by any number of sessions.
/// Tasks go on when their handle is dropped or their document is closed. Layout and painting are
/// the exception: without a consumer they stop.
pub struct Engine {
    limits: Limits,
    scheduler: Scheduler,
    fonts: Arc<FontStore>,
    #[cfg(feature = "gpu")]
    device: std::sync::Mutex<Option<Device>>,
}

impl Engine {
    pub fn new(limits: Limits) -> Result<Self, EngineError> {
        if limits.memory_bytes == 0 || limits.tile_bytes == 0 {
            return Err(EngineError::InvalidLimit);
        }
        let queued = NonZeroUsize::new(limits.queued_tasks).ok_or(EngineError::InvalidLimit)?;
        let ledger = Ledger::new(memory::Limits {
            process: limits.memory_bytes,
            high: limits.memory_bytes,
            low: (limits.memory_bytes / 4 * 3).max(1),
            ..memory::Limits::default()
        })
        .map_err(|_| EngineError::InvalidLimit)?;
        let scheduler = Scheduler::with_ledger(limits.parallelism, ledger);
        scheduler.set_queue_limit(queued);
        Ok(Self {
            limits,
            scheduler,
            fonts: Arc::default(),
            #[cfg(feature = "gpu")]
            device: std::sync::Mutex::default(),
        })
    }

    /// Names the device that the host's presenters draw with, or none. The engine reports it and
    /// never draws with it. A lost device counts as none until the host names another.
    #[cfg(feature = "gpu")]
    pub fn use_gpu(&self, gpu: Option<&crate::render::gpu::Gpu>) {
        use crate::render::gpu::wgpu::Backend;
        let device = gpu.map(|gpu| {
            let backend = match gpu.info().backend {
                Backend::Metal => RenderBackend::Metal,
                Backend::Dx12 => RenderBackend::Direct3d12,
                Backend::Vulkan => RenderBackend::Vulkan,
                _ => RenderBackend::Cpu,
            };
            (backend, gpu.loss())
        });
        *self.device.lock().unwrap_or_else(PoisonError::into_inner) = device;
    }

    #[cfg(feature = "gpu")]
    fn backend(&self) -> RenderBackend {
        let device = self.device.lock().unwrap_or_else(PoisonError::into_inner);
        device
            .as_ref()
            .filter(|(_, loss)| !loss.is_reported())
            .map_or(RenderBackend::Cpu, |(backend, _)| *backend)
    }

    #[cfg(not(feature = "gpu"))]
    fn backend(&self) -> RenderBackend {
        RenderBackend::Cpu
    }

    pub fn info(&self) -> EngineInfo {
        EngineInfo {
            version: env!("CARGO_PKG_VERSION"),
            instructions: Instructions::detect(),
            backend: self.backend(),
            limits: self.limits(),
            input_limits: InputLimits {
                expanded_bytes: eoc_io::MAX_EXPANDED_BYTES,
                xml_depth: eoc_io::MAX_XML_DEPTH,
                picture_bytes: crate::render::MAX_PIXEL_BYTES,
            },
        }
    }

    pub fn limits(&self) -> Limits {
        Limits {
            memory_bytes: self.ledger().limits().process,
            ..self.limits
        }
    }

    /// The one account of this engine. Set quotas, watermarks and the reserve here.
    pub fn ledger(&self) -> &Ledger {
        self.scheduler.ledger()
    }

    pub fn support(&self, feature: Feature) -> Support {
        feature.support(self.backend())
    }

    pub fn formats(&self) -> impl ExactSizeIterator<Item = FormatSupport> {
        capability::formats()
    }

    pub fn usage(&self) -> EngineUsage {
        let stats = self.scheduler.stats();
        let memory = self.ledger().usage();
        EngineUsage {
            threads: stats.threads,
            running_tasks: stats.started_tasks,
            queued_tasks: stats.waiting_tasks,
            memory_bytes: memory.bytes,
            peak_memory_bytes: memory.peak,
        }
    }

    /// The one scheduler behind this engine. Pass it to `Session::with_scheduler`.
    pub fn scheduler(&self) -> &Scheduler {
        &self.scheduler
    }

    /// A session that shares this engine's limit and ledger.
    pub fn session<'a>(&self) -> Session<'a> {
        Session::with_scheduler(self.scheduler.clone())
    }

    /// Run caller-owned work on the engine threads. No engine lock is held while it runs.
    pub fn submit<T: Send + 'static, E: Send + 'static>(
        &self,
        queue: Queue,
        work: impl FnOnce(&TaskContext) -> Result<T, TaskError<E>> + Send + 'static,
    ) -> Result<Task<T, E>, EngineError> {
        self.start(TaskSpec::new(queue).detached(), work)
    }

    pub(crate) fn start<T: Send + 'static, E: Send + 'static>(
        &self,
        spec: TaskSpec,
        work: impl FnOnce(&TaskContext) -> Result<T, TaskError<E>> + Send + 'static,
    ) -> Result<Task<T, E>, EngineError> {
        Ok(self.scheduler.submit(spec, &[], work)?)
    }

    pub fn load_fonts(
        &self,
        queue: Queue,
        source: FontSource,
    ) -> Result<Task<FontSourceReport, crate::text::LayoutError>, EngineError> {
        let store = Arc::clone(&self.fonts);
        self.start(TaskSpec::new(queue).io().detached(), move |context| {
            store.load(source, context)
        })
    }

    pub fn font_sources(&self) -> Vec<FontSourceReport> {
        self.fonts.sources()
    }

    /// The engine's faces plus the fonts embedded in this document.
    pub fn document_fonts(
        &self,
        session: &Session<'_>,
        id: DocumentId,
    ) -> Result<Fonts, TypesetError> {
        let mut fonts = self.fonts.fork();
        session.add_embedded_fonts(id, &mut fonts)?;
        Ok(fonts)
    }

    pub fn is_closed(&self) -> bool {
        self.scheduler.is_closed()
    }

    /// Reject new work and cancel the rest. This waits for running tasks to reach a safe point,
    /// except when a task itself closes the engine or on the interface thread.
    pub fn close(&self) {
        if let Err(error) = self.scheduler.close() {
            eprintln!("stage=engine_close waited=false reason={error:?}");
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.close();
    }
}
