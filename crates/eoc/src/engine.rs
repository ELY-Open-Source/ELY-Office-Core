mod capability;
mod fonts;

pub use capability::{
    Feature, FormatSupport, InstructionSet, Instructions, Support, SupportReason,
};
pub use fonts::{FontSource, FontSourceReport};

use std::num::NonZeroUsize;
use std::sync::Arc;

use crate::model::DocumentId;
use crate::model::memory::{self, Ledger};
use crate::task::Pool;
use crate::text::Fonts;
use crate::{Queue, Session, Task, TaskContext, TaskError, TypesetError};
use fonts::FontStore;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineError {
    Closed,
    InvalidLimit,
    ResourceLimit,
    Thread(std::io::ErrorKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Threads that may run EOC work at the same time.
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
            parallelism: std::thread::available_parallelism().unwrap_or(NonZeroUsize::MIN),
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
}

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

/// Limits, font sources and the task queue shared by any number of sessions.
pub struct Engine {
    limits: Limits,
    pool: Arc<Pool>,
    fonts: Arc<FontStore>,
}

impl Engine {
    pub fn new(limits: Limits) -> Result<Self, EngineError> {
        if limits.queued_tasks == 0 || limits.memory_bytes == 0 || limits.tile_bytes == 0 {
            return Err(EngineError::InvalidLimit);
        }
        let ledger = Ledger::new(memory::Limits {
            process: limits.memory_bytes,
            high: limits.memory_bytes,
            low: (limits.memory_bytes / 4 * 3).max(1),
            ..memory::Limits::default()
        })
        .map_err(|_| EngineError::InvalidLimit)?;
        Ok(Self {
            limits,
            pool: Arc::new(Pool::new(limits.parallelism, limits.queued_tasks, ledger)),
            fonts: Arc::default(),
        })
    }

    pub fn info(&self) -> EngineInfo {
        EngineInfo {
            version: env!("CARGO_PKG_VERSION"),
            instructions: Instructions::detect(),
            backend: RenderBackend::Cpu,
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
        &self.pool.ledger
    }

    /// A session whose documents are charged to this engine's ledger.
    pub fn session<'a>(&self) -> Session<'a> {
        Session::with_ledger(self.ledger().clone())
    }

    pub fn support(&self, feature: Feature) -> Support {
        feature.support()
    }

    pub fn formats(&self) -> impl ExactSizeIterator<Item = FormatSupport> {
        capability::formats()
    }

    pub fn usage(&self) -> EngineUsage {
        let load = self.pool.load();
        let memory = self.ledger().usage();
        EngineUsage {
            threads: load.threads,
            running_tasks: load.running,
            queued_tasks: load.queued,
            memory_bytes: memory.bytes,
            peak_memory_bytes: memory.peak,
        }
    }

    /// Run caller-owned work on the engine threads. No engine lock is held while it runs.
    pub fn submit<T: Send + 'static, E: Send + 'static>(
        &self,
        queue: Queue,
        work: impl FnOnce(&TaskContext) -> Result<T, TaskError<E>> + Send + 'static,
    ) -> Result<Task<T, E>, EngineError> {
        self.pool.submit(queue, work)
    }

    pub fn load_fonts(
        &self,
        queue: Queue,
        source: FontSource,
    ) -> Result<Task<FontSourceReport, crate::text::LayoutError>, EngineError> {
        let store = Arc::clone(&self.fonts);
        self.submit(queue, move |context| store.load(source, context))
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
        self.pool.is_closed()
    }

    /// Reject new work and cancel the rest. This waits for running tasks to reach a safe point,
    /// except when a task itself closes the engine.
    pub fn close(&self) {
        self.pool.close();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.close();
    }
}
