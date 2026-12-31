use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use eoc::model::Version;
use eoc::{StreamPhase, StreamProgress};

use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::{DocumentCell, revision};
use crate::engine::{Engine, event, nanoseconds};
use crate::failure::{Failure, contain, guard, no_error};
use crate::raw::{Output, Place};
use crate::registry;

pub(crate) enum Outcome {
    Document(Arc<DocumentCell>),
    Bytes(Vec<u8>),
    Unchanged,
    Revision(Version, u64),
}

type Job = Box<dyn FnOnce(&Arc<Task>) -> Result<Outcome, Failure> + Send>;

struct Progress {
    created: Instant,
    started: Option<Instant>,
    finished: Option<Instant>,
    stream: StreamProgress,
    job: Option<Job>,
    failure: Option<Failure>,
    result: u32,
    revision: eoc_revision,
    failed_cells: u64,
    held: Option<Held>,
}

enum Held {
    Document(Arc<DocumentCell>),
    Bytes(Vec<u8>),
}

pub(crate) struct Task {
    engine: Arc<Engine>,
    handle: OnceLock<u64>,
    document: u64,
    kind: u32,
    cancelled: Arc<AtomicBool>,
    progress: Mutex<Progress>,
    done: Condvar,
}

fn phase(value: StreamPhase) -> u32 {
    match value {
        StreamPhase::Index => EOC_PHASE_INDEX,
        StreamPhase::Decode => EOC_PHASE_DECODE,
        StreamPhase::Model => EOC_PHASE_MODEL,
        StreamPhase::Encode => EOC_PHASE_ENCODE,
        StreamPhase::Verify => EOC_PHASE_VERIFY,
    }
}

impl Task {
    /// `document` is 0 for a task that opens one. The task counts against the queue limit until it starts.
    pub(crate) fn start(
        engine: &Arc<Engine>,
        document: u64,
        kind: u32,
        job: Job,
    ) -> Result<(u64, Arc<Self>), Failure> {
        let task = Arc::new(Self {
            engine: Arc::clone(engine),
            handle: OnceLock::new(),
            document,
            kind,
            cancelled: Arc::default(),
            progress: Mutex::new(Progress {
                created: Instant::now(),
                started: None,
                finished: None,
                stream: StreamProgress::default(),
                job: Some(job),
                failure: None,
                result: EOC_RESULT_NONE,
                revision: event(0, 0).current,
                failed_cells: 0,
                held: None,
            }),
            done: Condvar::new(),
        });
        let handle = registry::insert(engine.handle(), 0, Arc::clone(&task))?;
        task.handle.get_or_init(|| handle);
        if let Err(error) = engine.submit(Arc::clone(&task)) {
            // The engine may have retired the handle already.
            drop(registry::remove::<Self>(handle));
            return Err(error);
        }
        Ok((handle, task))
    }

    fn handle(&self) -> u64 {
        self.handle.get().copied().unwrap_or_default()
    }

    fn progress(&self) -> Result<MutexGuard<'_, Progress>, Failure> {
        self.progress.lock().map_err(Failure::poisoned)
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(crate) fn cancelled(&self) -> &Arc<AtomicBool> {
        &self.cancelled
    }

    pub(crate) fn check(&self) -> Result<(), Failure> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(Failure::new(EOC_CANCELLED, "task.cancelled"));
        }
        Ok(())
    }

    fn event(&self, kind: u32, stream: StreamProgress) -> eoc_event {
        eoc_event {
            document: self.document,
            phase: phase(stream.phase),
            read_bytes: stream.read_bytes as u64,
            written_bytes: stream.written_bytes as u64,
            ..event(kind, self.handle())
        }
    }

    /// Record progress and tell the running operation whether to stop.
    pub(crate) fn observe(&self, stream: StreamProgress) -> bool {
        match self.progress() {
            Ok(mut progress) => progress.stream = stream,
            Err(_) => return true,
        }
        self.engine
            .publish(self.event(EOC_EVENT_TASK_PROGRESS, stream));
        self.cancelled.load(Ordering::Acquire)
    }

    pub(crate) fn run(self: &Arc<Self>) {
        let job = self.progress().ok().and_then(|mut progress| {
            progress.started = Some(Instant::now());
            progress.job.take()
        });
        let outcome = contain(|| {
            self.check()?;
            job.ok_or_else(|| Failure::internal("task.job"))?(self)
        })
        .unwrap_or_else(|| Err(Failure::internal("abi.panic")));
        if let Err(error) = self.finish(outcome) {
            eprintln!("stage=ffi_task task={} error={error:?}", self.handle());
        }
    }

    fn finish(&self, outcome: Result<Outcome, Failure>) -> Result<(), Failure> {
        let mut progress = self.progress()?;
        progress.finished = Some(Instant::now());
        let mut finished = self.event(EOC_EVENT_TASK_FINISHED, progress.stream);
        match outcome {
            Ok(Outcome::Document(document)) => {
                progress.result = EOC_RESULT_DOCUMENT;
                progress.held = Some(Held::Document(document));
            }
            Ok(Outcome::Bytes(bytes)) => {
                progress.result = EOC_RESULT_BUFFER;
                progress.held = Some(Held::Bytes(bytes));
            }
            Ok(Outcome::Unchanged) => progress.result = EOC_RESULT_UNCHANGED,
            Ok(Outcome::Revision(version, failed)) => {
                progress.result = EOC_RESULT_REVISION;
                progress.revision = revision(version);
                progress.failed_cells = failed;
                finished.current = progress.revision;
            }
            Err(failure) => {
                finished.status = failure.status;
                finished.commit = failure.commit;
                progress.failure = Some(failure);
            }
        }
        drop(progress);
        self.done.notify_all();
        self.engine.publish(finished);
        Ok(())
    }

    fn wait(&self, milliseconds: u32) -> Result<(), Failure> {
        let mut progress = self.progress()?;
        let deadline = (milliseconds != EOC_WAIT_FOREVER)
            .then(|| Instant::now() + Duration::from_millis(milliseconds.into()));
        while progress.finished.is_none() {
            progress = match deadline {
                None => self.done.wait(progress).map_err(Failure::poisoned)?,
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Err(Failure::pending());
                    }
                    self.done
                        .wait_timeout(progress, left)
                        .map_err(Failure::poisoned)?
                        .0
                }
            };
        }
        Ok(())
    }

    fn take(&self) -> Result<u64, Failure> {
        let mut progress = self.progress()?;
        if progress.finished.is_none() {
            return Err(Failure::pending());
        }
        match progress.held.take() {
            Some(Held::Document(document)) => document.register(),
            Some(Held::Bytes(bytes)) => registry::insert_buffer(Buffer::Bytes(bytes)),
            None => Err(progress
                .failure
                .clone()
                .unwrap_or_else(|| Failure::new(EOC_CONFLICT, "task.no_result"))),
        }
    }

    fn info(&self) -> Result<eoc_task_info, Failure> {
        let progress = self.progress()?;
        let now = Instant::now();
        let started = progress.started.or(progress.finished);
        Ok(eoc_task_info {
            size: 0,
            version: 0,
            kind: self.kind,
            state: match (progress.started, progress.finished) {
                (_, Some(_)) => EOC_TASK_FINISHED,
                (Some(_), None) => EOC_TASK_RUNNING,
                (None, None) => EOC_TASK_QUEUED,
            },
            status: progress.failure.as_ref().map_or(EOC_OK, |f| f.status),
            result: progress.result,
            waited_ns: nanoseconds(started.unwrap_or(now) - progress.created),
            running_ns: started.map_or(0, |started| {
                nanoseconds(progress.finished.unwrap_or(now) - started)
            }),
            phase: phase(progress.stream.phase),
            checkpoints: u32::try_from(progress.stream.checkpoints).unwrap_or(u32::MAX),
            read_bytes: progress.stream.read_bytes as u64,
            written_bytes: progress.stream.written_bytes as u64,
            revision: progress.revision,
            failed_cells: progress.failed_cells,
        })
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_task_info_get(task: eoc_task, info: *mut eoc_task_info) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        output.write(registry::get::<Task>(task)?.info()?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_task_error(task: eoc_task, error: *mut eoc_error) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(error)? };
        let task = registry::get::<Task>(task)?;
        let progress = task.progress()?;
        if progress.finished.is_none() {
            return Err(Failure::pending());
        }
        output.write(
            progress
                .failure
                .as_ref()
                .map_or_else(no_error, Failure::describe),
        );
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_task_cancel(task: eoc_task) -> eoc_status {
    guard(|| {
        registry::get::<Task>(task)?.cancel();
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_task_wait(task: eoc_task, milliseconds: u32) -> eoc_status {
    guard(|| registry::get::<Task>(task)?.wait(milliseconds))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_task_take(task: eoc_task, result: *mut eoc_handle) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable handle.
        let output = unsafe { Place::new(result)? };
        output.write(registry::get::<Task>(task)?.take()?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_task_release(task: eoc_task) -> eoc_status {
    guard(|| {
        let (task, _entry) = registry::remove::<Task>(task)?;
        task.cancel();
        Ok(())
    })
}
