use std::fs::File;
use std::sync::Arc;

use eoc_io::{Package, Result};

use crate::doc::PrintOptions;
use crate::documents::file_error;
use crate::export::image::PageError;
use crate::export::{
    DocumentPdf, EmbeddingReport, OutputError, PageSelection, PaginationMetrics, PdfError,
    PdfOptions,
};
use crate::files::{check_formulas, check_target};
use crate::model::memory::{Category, Charge, Priority, Scope};
use crate::model::tasks::TaskSpec;
use crate::model::{Document, Snapshot, Version};
use crate::storage::Bound;
use crate::text::Fonts;
use crate::{
    ConversionDifference, Engine, EngineError, FileError, FileFormat, Fingerprint, Queue,
    Reservation, SavePlan, SaveTarget, Session, Task, TaskContext, TaskError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputTarget {
    /// The bound source file. Unchanged content produces no bytes.
    Original,
    NewFile,
    Convert {
        format: FileFormat,
        /// The user has accepted the differences listed in the plan.
        confirmed: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputPlan {
    pub version: Version,
    pub target: OutputTarget,
    pub needs_write: bool,
    /// Every rewrite, flattening and loss the target format causes.
    pub differences: Vec<ConversionDifference>,
    pub needs_confirmation: bool,
}

/// One immutable output, independent of later edits and of the session borrow.
#[derive(Clone)]
pub struct OutputJob {
    document: Arc<Document>,
    package: Arc<Package>,
    bound: Option<Bound>,
    source: Option<Arc<File>>,
    snapshot: Snapshot,
    target: OutputTarget,
}

pub struct EncodedOutput {
    pub plan: OutputPlan,
    pub content: SavePlan,
    /// Absent when nothing needs to be written.
    pub fingerprint: Option<Fingerprint>,
    pub(crate) snapshot: Snapshot,
    pub(crate) memory: Option<Reservation>,
}

impl EncodedOutput {
    /// Bytes charged to the engine's ledger while this output is held.
    pub fn held_bytes(&self) -> u64 {
        self.memory.as_ref().map_or(0, Reservation::bytes)
    }
}

impl OutputJob {
    pub fn version(&self) -> Version {
        self.snapshot.version()
    }

    fn file_target(&self) -> SaveTarget {
        match self.target {
            OutputTarget::Original => SaveTarget::Original,
            OutputTarget::NewFile | OutputTarget::Convert { .. } => SaveTarget::NewFile,
        }
    }

    fn check(&self) -> Result<()> {
        check_target(
            &self.document,
            &self.package,
            self.bound.as_ref(),
            self.source.as_deref(),
            &self.snapshot,
            self.file_target(),
        )
    }

    /// Check permission, source identity and conversion differences. This can read the source file.
    pub fn preflight(&self) -> Result<OutputPlan> {
        self.check()?;
        let mut plan = OutputPlan {
            version: self.version(),
            target: self.target,
            needs_write: true,
            differences: Vec::new(),
            needs_confirmation: false,
        };
        if let OutputTarget::Convert { format, .. } = self.target {
            let conversion = self.package.plan_conversion(&self.snapshot, format)?;
            plan.differences = conversion.differences().to_vec();
            plan.needs_confirmation = conversion.requires_confirmation();
            return Ok(plan);
        }
        self.package.check_output(&self.snapshot)?;
        if self.target == OutputTarget::Original {
            plan.needs_write = self.document.needs_write(&self.snapshot)?;
        }
        Ok(plan)
    }

    pub fn encode(&self) -> Result<(OutputPlan, SavePlan)> {
        let plan = self.preflight()?;
        if !plan.needs_write {
            return Ok((plan, SavePlan::Unchanged));
        }
        let bytes = match self.target {
            OutputTarget::Convert { format, confirmed } => {
                let conversion = self.package.plan_conversion(&self.snapshot, format)?;
                if confirmed {
                    conversion.encode_confirmed()?
                } else {
                    conversion.encode()?
                }
            }
            OutputTarget::NewFile => self.package.encode(&self.snapshot)?,
            OutputTarget::Original => {
                check_formulas(&self.package, &self.snapshot)?;
                let bytes = self.package.encode(&self.snapshot)?;
                self.check()?;
                bytes
            }
        };
        Ok((plan, SavePlan::Write(bytes)))
    }
}

#[derive(Debug)]
pub enum ExportError {
    Output(OutputError),
    Pdf(PdfError),
    /// For example fonts that forbid embedding while no other font has their characters.
    Page(PageError),
}

pub struct PdfOutput {
    pub version: Version,
    pub bytes: Vec<u8>,
    pub fingerprint: Fingerprint,
    /// Physical page numbers in output order.
    pub pages: Vec<u32>,
    pub metrics: PaginationMetrics,
    /// Left out after the selection allowed it.
    pub unread: Vec<crate::model::UnreadContent>,
    /// Printed without some settings of the file.
    pub unfinished: Vec<crate::model::Diagnostic>,
    /// Fonts replaced because they forbid embedding, and the pages this changed.
    pub embedding: EmbeddingReport,
    memory: Reservation,
}

impl PdfOutput {
    pub fn held_bytes(&self) -> u64 {
        self.memory.bytes()
    }
}

fn result_room<E>(scope: &Scope, bytes: &[u8]) -> std::result::Result<Charge, TaskError<E>> {
    scope
        .reserve(Category::Scratch, bytes.len() as u64)
        .map_err(TaskError::Memory)
}

impl Engine {
    pub fn preflight_output(
        &self,
        queue: Queue,
        job: OutputJob,
    ) -> std::result::Result<Task<OutputPlan, FileError>, EngineError> {
        self.start(
            TaskSpec::new(queue)
                .document(job.version().document)
                .detached(),
            move |context| {
                context.check()?;
                job.preflight().map_err(file_error)
            },
        )
    }

    /// Encode in memory. `Session::plan_output` hands the result to `Storage` without encoding again.
    pub fn encode_output(
        &self,
        queue: Queue,
        job: OutputJob,
    ) -> std::result::Result<Task<EncodedOutput, FileError>, EngineError> {
        let spec = TaskSpec::new(queue)
            .document(job.version().document)
            .detached();
        self.start(spec, move |context| {
            context.check()?;
            // A save may use the reserve, so a full ledger cannot strand unsaved edits.
            let scope = context.scope_on(job.snapshot.scope().as_ref(), Priority::Essential);
            let (plan, content) = scope.enter(|| job.encode()).map_err(file_error)?;
            context.check()?;
            let (fingerprint, memory) = match &content {
                SavePlan::Unchanged => (None, None),
                SavePlan::Write(bytes) => (
                    Some(Fingerprint::of(bytes)),
                    Some(context.hold(result_room(&scope, bytes)?)),
                ),
            };
            Ok(EncodedOutput {
                plan,
                content,
                fingerprint,
                snapshot: job.snapshot,
                memory,
            })
        })
    }

    /// Export a text document from one snapshot with the given fonts and page selection.
    pub fn export_document_pdf(
        &self,
        queue: Queue,
        snapshot: Snapshot,
        mut fonts: Fonts,
        options: PrintOptions,
        selection: PageSelection,
        pdf: PdfOptions,
    ) -> std::result::Result<Task<PdfOutput, ExportError>, EngineError> {
        let spec = TaskSpec::new(queue)
            .document(snapshot.version().document)
            .detached();
        self.start(spec, move |context: &TaskContext| {
            context.check()?;
            let scope = context.scope_on(snapshot.scope().as_ref(), Priority::Ordinary);
            let DocumentPdf {
                file,
                pages,
                metrics,
                unread,
                unfinished,
                embedding,
            } = DocumentPdf::new(
                &snapshot,
                &mut fonts,
                &options,
                &selection,
                &pdf,
                &mut |pages| context.progress(0, Some(pages as u64)),
                &mut || context.cancelled(),
            )
            .map_err(|error| match error {
                PageError::Cancelled => TaskError::Cancelled,
                PageError::Output(error) => TaskError::Failed(ExportError::Output(error)),
                PageError::Pdf(error) => TaskError::Failed(ExportError::Pdf(error)),
                PageError::Limit => TaskError::Failed(ExportError::Pdf(PdfError::ResourceLimit)),
                error => TaskError::Failed(ExportError::Page(error)),
            })?;
            let bytes = file.bytes;
            context.progress(pages.len() as u64, Some(pages.len() as u64));
            Ok(PdfOutput {
                version: snapshot.version(),
                fingerprint: Fingerprint::of(&bytes),
                memory: context.hold(result_room(&scope, &bytes)?),
                metrics,
                unread,
                unfinished,
                embedding,
                pages,
                bytes,
            })
        })
    }
}

impl Session<'_> {
    /// Bind one output to this snapshot. This does no encoding and reads no file content.
    pub fn output_job(&self, snapshot: &Snapshot, target: OutputTarget) -> Result<OutputJob> {
        let opened = self.lookup(snapshot.version().document)?;
        let package = opened.package.as_ref().ok_or(FileError::Unsupported)?;
        let body = package.load_progress().body;
        if body.loaded < body.total {
            return Err(FileError::Incomplete);
        }
        let bound = match target {
            OutputTarget::Original => opened.bound.clone(),
            _ => None,
        };
        let source = match (target, &opened.source) {
            _ if bound.is_some() => None,
            (OutputTarget::Original, None) => return Err(FileError::NeedsNewFile),
            (OutputTarget::Original, Some(source)) => {
                let file = source
                    .file
                    .try_clone()
                    .map_err(|error| FileError::Io(error.kind()))?;
                Some(Arc::new(file))
            }
            _ => None,
        };
        Ok(OutputJob {
            document: Arc::clone(&opened.document),
            package: Arc::clone(package),
            bound,
            source,
            snapshot: snapshot.clone(),
            target,
        })
    }
}
