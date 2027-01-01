use std::io;
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};

use eoc_model::tasks::{
    self, Handle, Queue, Scheduler, Task, TaskContext, TaskError, TaskSpec, require_background,
};
use eoc_model::{DocumentId, ModelError};

use crate::render::Viewport;
use crate::{BoundSnapshot, OpenDocument, Session, View};

/// Wait for files on an I/O slot while other work uses the compute slot.
/// The interface thread is refused before anything is touched.
pub(crate) fn on_disk<T>(work: impl FnOnce() -> T) -> Result<T, ModelError> {
    Ok(tasks::blocking(work)?)
}

/// As `on_disk`, for calls whose only error is an `io::Error`.
pub(crate) fn disk<T>(work: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    on_disk(work).unwrap_or_else(|_| Err(io::ErrorKind::WouldBlock.into()))
}

/// Run heavy work within the limit of `scheduler`, or on the calling thread without one.
pub(crate) fn within<R>(
    scheduler: Option<&Scheduler>,
    document: Option<DocumentId>,
    work: impl FnOnce() -> R,
) -> Result<R, ModelError> {
    let Some(scheduler) = scheduler else {
        require_background()?;
        return Ok(work());
    };
    let spec = TaskSpec {
        document,
        ..TaskSpec::new(Queue::Standard)
    };
    Ok(scheduler.enter(spec, work)?)
}

static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestError {
    /// The document, resources, layout or viewport changed after the request.
    Stale,
    /// The session was created without a scheduler.
    NoScheduler,
    Model(ModelError),
    Task(tasks::Error),
}

impl From<ModelError> for RequestError {
    fn from(error: ModelError) -> Self {
        Self::Model(error)
    }
}

/// A task whose result belongs to one state of one view. Clones are separate consumers.
/// Dropping the task of a replaced viewport cancels it unless something else still uses it.
#[must_use = "dropping the last one cancels the task"]
pub struct ViewTask<T: Send + 'static, E: Send + 'static> {
    task: Task<T, E>,
    bound: BoundSnapshot,
    viewport: Option<Viewport>,
    number: u64,
}

impl<T: Clone + Send + 'static, E: Clone + Send + 'static> Clone for ViewTask<T, E> {
    fn clone(&self) -> Self {
        Self {
            task: self.task.clone(),
            bound: self.bound.clone(),
            viewport: self.viewport,
            number: self.number,
        }
    }
}

impl<T: Send + 'static, E: Send + 'static> Deref for ViewTask<T, E> {
    type Target = Task<T, E>;

    fn deref(&self) -> &Task<T, E> {
        &self.task
    }
}

impl<'a> Session<'a> {
    /// Use the host session's scheduler and its ledger for tasks and for the calls of this session.
    pub fn with_scheduler(scheduler: Scheduler) -> Self {
        Self {
            ledger: scheduler.ledger().clone(),
            scheduler: Some(scheduler),
            ..Self::default()
        }
    }

    pub fn scheduler(&self) -> Option<&Scheduler> {
        self.scheduler.as_ref()
    }

    /// Start work for the current state of a view. It replaces the view's earlier requests.
    pub fn request<T, E, F>(
        &self,
        view: &mut View,
        queue: Queue,
        after: &[&Handle],
        body: F,
    ) -> Result<ViewTask<T, E>, RequestError>
    where
        T: Send + 'static,
        E: Send + 'static,
        F: FnOnce(&TaskContext, &BoundSnapshot) -> Result<T, TaskError<E>> + Send + 'static,
    {
        let scheduler = self.scheduler.as_ref().ok_or(RequestError::NoScheduler)?;
        let bound = self.bind_view(view)?;
        let source = bound.clone();
        let spec = TaskSpec::new(queue).document(view.document());
        let task = scheduler
            .submit(spec, after, move |context| body(context, &source))
            .map_err(RequestError::Task)?;
        let number = NEXT_REQUEST.fetch_add(1, Ordering::Relaxed);
        view.request = number;
        Ok(ViewTask {
            task,
            bound,
            viewport: view.viewport(),
            number,
        })
    }

    /// The result for this view, `None` while it is unfinished. An outdated one is never returned.
    #[allow(clippy::type_complexity)]
    pub fn accept<T, E>(
        &self,
        view: &View,
        request: &ViewTask<T, E>,
    ) -> Result<Option<Result<T, TaskError<E>>>, RequestError>
    where
        T: Clone + Send + 'static,
        E: Clone + Send + 'static,
    {
        if view.request != request.number
            || view.viewport() != request.viewport
            || !self.is_current(view, &request.bound)?
        {
            return Err(RequestError::Stale);
        }
        Ok(request.task.result())
    }

    /// Run a heavy synchronous call within the session's limit.
    pub(crate) fn on_slot<R>(
        &self,
        document: Option<DocumentId>,
        work: impl FnOnce() -> R,
    ) -> Result<R, ModelError> {
        within(self.scheduler.as_ref(), document, work)
    }

    pub(crate) fn release(&self, id: DocumentId, closed: OpenDocument<'a>) {
        if let Some(scheduler) = &self.scheduler {
            scheduler.cancel_document(id);
        }
        self.releases.release(self.scheduler.as_ref(), closed);
    }
}
