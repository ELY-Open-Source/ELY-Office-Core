use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use eoc::model::ModelError;
use eoc::model::memory::{Category, Priority};
use eoc::model::tasks::{self, Queue, Reservation, TaskContext, TaskSpec};
use eoc::{StreamPhase, StreamProgress};

use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::DocumentCell;
use crate::engine::{Engine, Producer, event, nanoseconds};
use crate::failure::{Failure, contain, guard, no_error};
use crate::find::Matches;
use crate::raw::{Output, Place};
use crate::registry;
use crate::worker::Opened;

pub(crate) enum Outcome {
    Document(Arc<DocumentCell>),
    /// A document that lives in a worker.
    Opened(Opened),
    Bytes(Vec<u8>),
    Matches(Arc<Matches>),
    Unchanged,
    Revision(eoc_revision, u64),
    /// The revision after a replacement and how many matches it changed.
    Replaced(eoc_revision, u64),
}

type Job = Box<dyn FnOnce(&Arc<Task>) -> Result<Outcome, Failure> + Send>;

/// Where a task is between its handle and the scheduler.
enum Entry {
    Offered,
    /// The scheduler dropped the job before the task was accepted.
    Refused,
    Accepted(tasks::Task<(), ()>),
}

/// A job in the scheduler's queue. Dropping it there still finishes the task.
struct Queued {
    job: Option<Job>,
    task: Arc<Task>,
    _producer: Producer,
}

impl Queued {
    fn run(mut self, context: &TaskContext) {
        if let Some(job) = self.job.take() {
            self.task.run(job, context);
        }
    }
}

impl Drop for Queued {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            drop(job);
            self.task.abandon();
        }
    }
}

struct Progress {
    created: Instant,
    started: Option<Instant>,
    finished: Option<Instant>,
    stream: StreamProgress,
    entry: Entry,
    failure: Option<Failure>,
    result: u32,
    revision: eoc_revision,
    failed_cells: u64,
    replaced: u64,
    /// Nobody can take the result any more.
    released: bool,
    held: Option<Held>,
}

enum Held {
    Document(Arc<DocumentCell>),
    Opened(Opened),
    Bytes(Vec<u8>, Option<Reservation>),
    Matches(Arc<Matches>),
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

fn no_thread() -> Failure {
    Failure::new(EOC_RESOURCE_LIMIT, "engine.task_threads")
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
    /// `document` is `None` for a task that opens one. The task counts against the queue limit until it starts.
    pub(crate) fn start(
        engine: &Arc<Engine>,
        document: Option<&DocumentCell>,
        kind: u32,
        job: Job,
    ) -> Result<(u64, Arc<Self>), Failure> {
        let task = Arc::new(Self {
            engine: Arc::clone(engine),
            handle: OnceLock::new(),
            document: document.map_or(0, DocumentCell::handle),
            kind,
            cancelled: Arc::default(),
            progress: Mutex::new(Progress {
                created: Instant::now(),
                started: None,
                finished: None,
                stream: StreamProgress::default(),
                entry: Entry::Offered,
                failure: None,
                result: EOC_RESULT_NONE,
                revision: event(0, 0).current,
                failed_cells: 0,
                replaced: 0,
                released: false,
                held: None,
            }),
            done: Condvar::new(),
        });
        let handle = registry::insert(engine.handle(), 0, Arc::clone(&task))?;
        task.handle.get_or_init(|| handle);
        // Queued work gives way to the calls a host waits for.
        let spec = TaskSpec {
            document: document.map(|cell| cell.id),
            ..TaskSpec::new(Queue::Background).detached()
        };
        if let Err(error) = task.submit(spec, job) {
            // The engine may have retired the handle already.
            drop(registry::remove::<Self>(handle));
            return Err(error);
        }
        Ok((handle, task))
    }

    fn submit(self: &Arc<Self>, spec: TaskSpec, job: Job) -> Result<(), Failure> {
        let queued = Queued {
            job: Some(job),
            task: Arc::clone(self),
            _producer: Producer::new(&self.engine)?,
        };
        let accepted: tasks::Task<(), ()> = self
            .engine
            .scheduler
            .submit(spec, &[], move |context| {
                queued.run(context);
                Ok(())
            })
            .map_err(|error| match error {
                tasks::Error::QueueFull => Failure::new(EOC_RESOURCE_LIMIT, "engine.pending_tasks"),
                error => ModelError::from(error).into(),
            })?;
        let canceller = accepted.canceller();
        let mut progress = self.progress()?;
        if matches!(progress.entry, Entry::Refused) {
            return Err(no_thread());
        }
        progress.entry = Entry::Accepted(accepted);
        // A cancellation that came before the entry was set has not reached the scheduler.
        let late = self.cancelled.load(Ordering::Acquire);
        drop(progress);
        if late {
            canceller.cancel();
        }
        Ok(())
    }

    fn handle(&self) -> u64 {
        self.handle.get().copied().unwrap_or_default()
    }

    fn progress(&self) -> Result<MutexGuard<'_, Progress>, Failure> {
        self.progress.lock().map_err(Failure::poisoned)
    }

    pub(crate) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let canceller = self.progress().ok().and_then(|p| match &p.entry {
            Entry::Accepted(accepted) => Some(accepted.canceller()),
            _ => None,
        });
        if let Some(canceller) = canceller {
            canceller.cancel();
        }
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

    fn run(self: &Arc<Self>, job: Job, context: &TaskContext) {
        if let Ok(mut progress) = self.progress() {
            progress.started = Some(Instant::now());
        }
        let outcome = contain(|| {
            self.check()?;
            job(self)
        })
        .unwrap_or_else(|| Err(Failure::internal("abi.panic")));
        let memory = match &outcome {
            Ok(Outcome::Bytes(bytes)) => {
                // The bytes exist, and a full quota must not strand unsaved work, so they are only counted.
                let scope = context.scope_on(None, Priority::Essential);
                Some(context.hold(scope.record(Category::Scratch, bytes.len() as u64)))
            }
            _ => None,
        };
        self.conclude(outcome, memory);
    }

    /// The scheduler gave up a job that never ran.
    fn abandon(&self) {
        if let Ok(mut progress) = self.progress()
            && !matches!(progress.entry, Entry::Accepted(_))
        {
            progress.entry = Entry::Refused;
            return;
        }
        self.conclude(self.check().and_then(|()| Err(no_thread())), None);
    }

    fn conclude(&self, outcome: Result<Outcome, Failure>, memory: Option<Reservation>) {
        if let Err(error) = self.finish(outcome, memory) {
            eprintln!("stage=ffi_task task={} error={error:?}", self.handle());
        }
    }

    fn finish(
        &self,
        outcome: Result<Outcome, Failure>,
        memory: Option<Reservation>,
    ) -> Result<(), Failure> {
        let mut progress = self.progress()?;
        progress.finished = Some(Instant::now());
        let mut finished = self.event(EOC_EVENT_TASK_FINISHED, progress.stream);
        match outcome {
            Ok(Outcome::Document(document)) => {
                progress.result = EOC_RESULT_DOCUMENT;
                progress.held = Some(Held::Document(document));
            }
            Ok(Outcome::Opened(opened)) => {
                progress.result = EOC_RESULT_WORKER_DOCUMENT;
                progress.held = Some(Held::Opened(opened));
            }
            Ok(Outcome::Bytes(bytes)) => {
                progress.result = EOC_RESULT_BUFFER;
                progress.held = Some(Held::Bytes(bytes, memory));
            }
            Ok(Outcome::Matches(matches)) => {
                progress.result = EOC_RESULT_MATCHES;
                progress.held = Some(Held::Matches(matches));
            }
            Ok(Outcome::Replaced(version, count)) => {
                progress.result = EOC_RESULT_REVISION;
                progress.revision = version;
                progress.replaced = count;
                finished.current = version;
            }
            Ok(Outcome::Unchanged) => progress.result = EOC_RESULT_UNCHANGED,
            Ok(Outcome::Revision(version, failed)) => {
                progress.result = EOC_RESULT_REVISION;
                progress.revision = version;
                progress.failed_cells = failed;
                finished.current = progress.revision;
            }
            Err(failure) => {
                finished.status = failure.status;
                finished.commit = failure.commit;
                progress.failure = Some(failure);
            }
        }
        let unwanted = if progress.released {
            progress.held.take()
        } else {
            None
        };
        drop(progress);
        drop(unwanted);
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

    /// Gives up the result at once, also while the thread that made it still holds the task.
    fn release(&self) -> Result<(), Failure> {
        let held = {
            let mut progress = self.progress()?;
            progress.released = true;
            progress.held.take()
        };
        drop(held);
        Ok(())
    }

    fn take(&self) -> Result<u64, Failure> {
        let mut progress = self.progress()?;
        if progress.finished.is_none() {
            return Err(Failure::pending());
        }
        match progress.held.take() {
            Some(Held::Document(document)) => document.register(),
            Some(Held::Opened(opened)) => opened.take(),
            Some(Held::Matches(matches)) => registry::insert(self.engine.handle(), 0, matches),
            Some(Held::Bytes(bytes, memory)) => registry::insert_buffer(match memory {
                Some(memory) => Buffer::Charged(bytes, memory),
                None => Buffer::Bytes(bytes),
            }),
            None => Err(progress
                .failure
                .clone()
                .unwrap_or_else(|| Failure::new(EOC_CONFLICT, "task.no_result"))),
        }
    }

    fn usage(&self) -> Result<eoc_task_usage, Failure> {
        let usage = match &self.progress()?.entry {
            Entry::Accepted(accepted) => accepted.status().usage,
            _ => tasks::TaskUsage::default(),
        };
        Ok(eoc_task_usage {
            size: 0,
            version: 0,
            held_bytes: usage.held_bytes,
            peak_bytes: usage.peak_bytes,
            cancel_requested: self.cancelled.load(Ordering::Acquire).into(),
            reserved: 0,
        })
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
            replaced: progress.replaced,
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
pub unsafe extern "C" fn eoc_task_usage_get(
    task: eoc_task,
    usage: *mut eoc_task_usage,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(usage)? };
        output.write(registry::get::<Task>(task)?.usage()?);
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
        task.release()
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::atomic::AtomicU32;
    use std::sync::mpsc;

    use super::*;
    use crate::engine::{eoc_engine_close, eoc_engine_create, eoc_engine_subscribe};

    static FINISHED: AtomicU32 = AtomicU32::new(0);

    unsafe extern "C-unwind" fn count(_: *mut c_void, _: *const eoc_event) -> eoc_status {
        FINISHED.fetch_add(1, Ordering::SeqCst);
        EOC_OK
    }

    #[test]
    fn an_accepted_task_finishes_once_and_a_refused_one_never_shows() {
        let options = eoc_engine_options {
            size: size_of::<eoc_engine_options>() as u32,
            version: EOC_STRUCT_VERSION,
            task_threads: 1,
            max_pending_tasks: 1,
            max_input_bytes: 0,
            max_tile_bytes: 0,
        };
        let listen = eoc_subscription_options {
            size: size_of::<eoc_subscription_options>() as u32,
            version: EOC_STRUCT_VERSION,
            events: EOC_EVENT_TASK_FINISHED,
            reserved: 0,
            callback: Some(count),
            release: None,
            context: std::ptr::null_mut(),
        };
        let (mut handle, mut subscription) = (0, 0);
        // SAFETY: Both options and both outputs are live locals.
        unsafe {
            let created = eoc_engine_create(EOC_ABI_VERSION, &options, &mut handle);
            assert_eq!(created, EOC_OK);
            let subscribed = eoc_engine_subscribe(handle, &listen, &mut subscription);
            assert_eq!(subscribed, EOC_OK);
        }
        let engine = registry::get::<Engine>(handle).unwrap();
        let start = |job: Job| Task::start(&engine, None, EOC_TASK_OPEN, job);
        let unused = || -> Job { Box::new(|_| panic!("this job must not run")) };
        let (entered, running) = mpsc::channel();
        let (open, gate) = mpsc::channel();
        let (_, first) = start(Box::new(move |_| {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            Ok(Outcome::Unchanged)
        }))
        .unwrap();
        running.recv().unwrap();
        let (_, second) = start(unused()).unwrap();
        assert_eq!(engine.scheduler.stats().waiting_tasks, 1);
        assert_eq!(start(unused()).err().unwrap().status, EOC_RESOURCE_LIMIT);
        second.cancel();
        second.wait(0).unwrap();
        assert_eq!(second.info().unwrap().status, EOC_CANCELLED);
        assert_eq!(first.info().unwrap().state, EOC_TASK_RUNNING);
        open.send(()).unwrap();
        first.wait(EOC_WAIT_FOREVER).unwrap();
        assert_eq!(first.info().unwrap().result, EOC_RESULT_UNCHANGED);
        assert_eq!(engine.scheduler.stats().peak, 1);
        assert_eq!(eoc_engine_close(handle), EOC_OK);
        assert_eq!(engine.scheduler.stats().threads, 0);
        assert_eq!(FINISHED.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_released_task_gives_up_its_result_before_and_after_it_finishes() {
        let mut handle = 0;
        // SAFETY: Null selects the default options and the output is a live local.
        let created = unsafe { eoc_engine_create(EOC_ABI_VERSION, std::ptr::null(), &mut handle) };
        assert_eq!(created, EOC_OK);
        let engine = registry::get::<Engine>(handle).unwrap();
        for early in [false, true] {
            let (open, gate) = mpsc::channel();
            let (begun, running) = mpsc::channel();
            let job: Job = Box::new(move |_| {
                begun.send(()).unwrap();
                gate.recv().unwrap();
                Ok(Outcome::Bytes(vec![1; 100]))
            });
            let (number, task) = Task::start(&engine, None, EOC_TASK_SAVE, job).unwrap();
            // A release before the start cancels the task, and then there is no result.
            running.recv().unwrap();
            if early {
                assert_eq!(eoc_task_release(number), EOC_OK);
            }
            open.send(()).unwrap();
            task.wait(EOC_WAIT_FOREVER).unwrap();
            if !early {
                assert!(task.progress().unwrap().held.is_some());
                assert_eq!(eoc_task_release(number), EOC_OK);
            }
            // This share of the task stands for the thread that is still finishing it.
            assert!(task.progress().unwrap().held.is_none());
            assert_eq!(eoc_task_release(number), EOC_INVALID_HANDLE);
        }
        assert_eq!(eoc_engine_close(handle), EOC_OK);
    }
}
