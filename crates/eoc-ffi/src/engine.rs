use std::cell::Cell;
use std::collections::VecDeque;
use std::mem;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use crate::abi::*;
use crate::failure::{Failure, contain, guard};
use crate::raw::{Output, Place, input};
use crate::registry::{self, Object};
use crate::task::Task;

const MAX_TASK_THREADS: u32 = 64;
const DEFAULT_PENDING_TASKS: u32 = 64;
const DEFAULT_BYTES: u64 = 256 * 1024 * 1024;
const EVENTS: u32 = EOC_EVENT_TASK_PROGRESS
    | EOC_EVENT_TASK_FINISHED
    | EOC_EVENT_DOCUMENT_CHANGED
    | EOC_EVENT_DOCUMENT_CLOSED
    | EOC_EVENT_WORKER_EXITED;

thread_local! {
    static CALLBACK: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn in_callback() -> bool {
    CALLBACK.get()
}

struct CallbackScope(bool);

impl CallbackScope {
    fn enter() -> Self {
        Self(CALLBACK.replace(true))
    }
}

impl Drop for CallbackScope {
    fn drop(&mut self) {
        CALLBACK.set(self.0);
    }
}

pub(crate) struct Subscription {
    engine: Arc<Engine>,
    events: u32,
    callback: eoc_event_fn,
    release: Option<eoc_release_fn>,
    context: *mut c_void,
    finished: AtomicBool,
}

// SAFETY: The library only passes `context` back to the caller. eoc.h says the callbacks run on another thread.
unsafe impl Send for Subscription {}
// SAFETY: As above, and `finish` and `call` never overlap for one subscription.
unsafe impl Sync for Subscription {}

impl Subscription {
    fn call(&self, event: &eoc_event) -> bool {
        let _scope = CallbackScope::enter();
        // SAFETY: eoc.h requires a callback that accepts these arguments until its release function has run.
        contain(|| unsafe { (self.callback)(self.context, event) }) == Some(EOC_OK)
    }

    /// Called once, by whoever detached the subscription, while no callback of it runs.
    fn finish(&self) {
        if let Some(release) = self.release {
            let _scope = CallbackScope::enter();
            // SAFETY: eoc.h requires a release function that accepts the context once.
            if contain(|| unsafe { release(self.context) }).is_none() {
                eprintln!("stage=ffi_release error=panic");
            }
        }
        self.finished.store(true, Ordering::Release);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) task_threads: u32,
    pub(crate) pending_tasks: u32,
    pub(crate) input_bytes: u64,
    pub(crate) tile_bytes: u64,
}

impl Limits {
    fn new(options: Option<eoc_engine_options>) -> Result<Self, Failure> {
        let mut limits = Self {
            task_threads: 1,
            pending_tasks: DEFAULT_PENDING_TASKS,
            input_bytes: DEFAULT_BYTES,
            tile_bytes: DEFAULT_BYTES,
        };
        let Some(options) = options else {
            return Ok(limits);
        };
        if options.task_threads > MAX_TASK_THREADS {
            return Err(Failure::argument("engine.task_threads"));
        }
        if options.task_threads != 0 {
            limits.task_threads = options.task_threads;
        }
        if options.max_pending_tasks != 0 {
            limits.pending_tasks = options.max_pending_tasks;
        }
        if options.max_input_bytes != 0 {
            limits.input_bytes = options.max_input_bytes;
        }
        if options.max_tile_bytes != 0 {
            limits.tile_bytes = options.max_tile_bytes;
        }
        Ok(limits)
    }

    pub(crate) fn check_input(&self, length: u64) -> Result<(), Failure> {
        if length > self.input_bytes {
            return Err(Failure::new(EOC_RESOURCE_LIMIT, "engine.input_bytes")
                .versions(self.input_bytes, length));
        }
        Ok(())
    }
}

#[derive(Default)]
struct State {
    closing: bool,
    ended: bool,
    sequence: u64,
    producers: usize,
    queue: VecDeque<Arc<Task>>,
    events: VecDeque<eoc_event>,
    subscribers: Vec<Arc<Subscription>>,
    delivering: Option<Arc<Subscription>>,
    failed_callbacks: u32,
}

impl State {
    fn subscribed(&self, subscription: &Arc<Subscription>) -> bool {
        self.subscribers
            .iter()
            .any(|s| Arc::ptr_eq(s, subscription))
    }

    fn detach(&mut self, subscription: &Arc<Subscription>) -> bool {
        let before = self.subscribers.len();
        self.subscribers.retain(|s| !Arc::ptr_eq(s, subscription));
        self.subscribers.len() != before
    }

    fn is_delivering(&self, subscription: &Arc<Subscription>) -> bool {
        self.delivering
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(s, subscription))
    }

    /// Keep the queue bounded: one progress event per task and one range of changes per document.
    fn queue_event(&mut self, mut event: eoc_event) {
        let merged = match event.kind {
            EOC_EVENT_TASK_PROGRESS => self
                .events
                .iter()
                .position(|e| e.kind == event.kind && e.subject == event.subject),
            EOC_EVENT_DOCUMENT_CHANGED => self.events.iter().rposition(|e| {
                e.kind == event.kind
                    && e.subject == event.subject
                    && same_revision(e.current, event.previous)
            }),
            _ => None,
        };
        if let Some(old) = merged.and_then(|index| self.events.remove(index))
            && event.kind == EOC_EVENT_DOCUMENT_CHANGED
        {
            event.previous = old.previous;
        }
        self.events.push_back(event);
    }
}

fn same_revision(a: eoc_revision, b: eoc_revision) -> bool {
    (a.revision, a.calculation, a.external) == (b.revision, b.calculation, b.external)
}

pub(crate) struct Engine {
    handle: OnceLock<u64>,
    created: Instant,
    pub(crate) limits: Limits,
    state: Mutex<State>,
    work: Condvar,
    events: Condvar,
    settled: Condvar,
    threads: Mutex<Vec<JoinHandle<()>>>,
    closer: Mutex<()>,
}

/// Keeps the event thread alive while its holder can still publish.
pub(crate) struct Producer(Arc<Engine>);

impl Producer {
    fn new(engine: &Arc<Engine>) -> Result<Self, Failure> {
        let mut state = engine.state()?;
        if state.closing {
            return Err(closing());
        }
        state.producers += 1;
        Ok(Self(Arc::clone(engine)))
    }
}

impl Drop for Producer {
    fn drop(&mut self) {
        let mut state = self
            .0
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.producers -= 1;
        drop(state);
        self.0.events.notify_all();
    }
}

fn closing() -> Failure {
    Failure::new(EOC_CANCELLED, "engine.closing")
}

impl Engine {
    fn start(limits: Limits) -> Result<u64, Failure> {
        let engine = Arc::new(Self {
            handle: OnceLock::new(),
            created: Instant::now(),
            limits,
            state: Mutex::default(),
            work: Condvar::new(),
            events: Condvar::new(),
            settled: Condvar::new(),
            threads: Mutex::default(),
            closer: Mutex::default(),
        });
        let handle = registry::insert_engine(Arc::clone(&engine))?;
        engine.handle.get_or_init(|| handle);
        let events = Arc::clone(&engine);
        let thread = thread::Builder::new()
            .name("eoc-events".into())
            .spawn(move || events.deliver());
        let started = match thread {
            Ok(thread) => {
                engine
                    .threads
                    .lock()
                    .map_err(Failure::poisoned)?
                    .push(thread);
                (0..limits.task_threads).try_for_each(|_| engine.spawn("eoc-task", |e| e.work()))
            }
            Err(error) => {
                registry::retire(handle)?;
                registry::remove::<Self>(handle)?;
                return Err(error.into());
            }
        };
        if let Err(error) = started {
            engine.request_close()?;
            engine.join()?;
            registry::remove::<Self>(handle)?;
            return Err(error);
        }
        Ok(handle)
    }

    fn state(&self) -> Result<MutexGuard<'_, State>, Failure> {
        self.state.lock().map_err(Failure::poisoned)
    }

    pub(crate) fn handle(&self) -> u64 {
        self.handle.get().copied().unwrap_or_default()
    }

    /// Run `body` on a thread the engine joins before it closes.
    pub(crate) fn spawn(
        self: &Arc<Self>,
        name: &str,
        body: impl FnOnce(&Arc<Self>) + Send + 'static,
    ) -> Result<(), Failure> {
        // The caller's own share keeps the engine from settling before the handle is stored.
        let _share = Producer::new(self)?;
        let producer = Producer::new(self)?;
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            let producer = producer;
            if contain(|| body(&producer.0)).is_none() {
                eprintln!("stage=ffi_thread error=panic");
            }
        })?;
        let mut threads = self.threads.lock().map_err(Failure::poisoned)?;
        threads.retain(|thread| !thread.is_finished());
        threads.push(thread);
        Ok(())
    }

    pub(crate) fn submit(&self, task: Arc<Task>) -> Result<(), Failure> {
        let mut state = self.state()?;
        if state.closing {
            return Err(closing());
        }
        if state.queue.len() >= self.limits.pending_tasks as usize {
            return Err(Failure::new(EOC_RESOURCE_LIMIT, "engine.pending_tasks"));
        }
        state.queue.try_reserve(1).map_err(Failure::memory)?;
        state.queue.push_back(task);
        self.work.notify_one();
        Ok(())
    }

    fn work(&self) {
        while let Ok(mut state) = self.state() {
            let task = loop {
                if let Some(task) = state.queue.pop_front() {
                    break task;
                }
                if state.closing {
                    return;
                }
                state = match self.work.wait(state) {
                    Ok(state) => state,
                    Err(_) => return,
                };
            };
            drop(state);
            task.run();
        }
    }

    pub(crate) fn publish(&self, mut event: eoc_event) {
        let Ok(mut state) = self.state() else {
            eprintln!("stage=ffi_event kind={} error=interrupted", event.kind);
            return;
        };
        if state.ended {
            return;
        }
        state.sequence += 1;
        if !state.subscribers.iter().any(|s| s.events & event.kind != 0) {
            return;
        }
        event.size = size_of::<eoc_event>() as u32;
        event.version = EOC_STRUCT_VERSION;
        event.sequence = state.sequence;
        event.engine = self.handle();
        event.elapsed_ns = nanoseconds(self.created.elapsed());
        state.queue_event(event);
        self.events.notify_all();
    }

    fn deliver(&self) {
        let ended = self.deliver_events();
        if let Err(error) = &ended {
            eprintln!("stage=ffi_events error={error:?}");
        }
        // Waiters must see the end even when a panic poisoned the lock.
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        let rest = mem::take(&mut state.subscribers);
        drop(state);
        for subscription in rest {
            subscription.finish();
        }
        let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
        // Another thread may still be inside the release function of a subscription it ended.
        while state.producers > 0 {
            state = self
                .events
                .wait(state)
                .unwrap_or_else(|error| error.into_inner());
        }
        state.ended = true;
        self.settled.notify_all();
    }

    fn deliver_events(&self) -> Result<(), Failure> {
        let mut state = self.state()?;
        loop {
            let Some(event) = state.events.pop_front() else {
                if state.closing && state.producers == 0 {
                    return Ok(());
                }
                state = self.events.wait(state).map_err(Failure::poisoned)?;
                continue;
            };
            let listeners: Vec<_> = state
                .subscribers
                .iter()
                .filter(|s| s.events & event.kind != 0)
                .cloned()
                .collect();
            for subscription in listeners {
                if !state.subscribed(&subscription) {
                    continue;
                }
                state.delivering = Some(Arc::clone(&subscription));
                drop(state);
                let kept = subscription.call(&event);
                state = self.state()?;
                if !kept {
                    state.failed_callbacks = state.failed_callbacks.saturating_add(1);
                    state.detach(&subscription);
                }
                if !state.subscribed(&subscription) {
                    drop(state);
                    subscription.finish();
                    state = self.state()?;
                }
                state.delivering = None;
                self.settled.notify_all();
            }
        }
    }

    fn subscribe(self: &Arc<Self>, options: eoc_subscription_options) -> Result<u64, Failure> {
        if options.reserved != 0 || options.events == 0 || options.events & !EVENTS != 0 {
            return Err(Failure::argument("engine.events"));
        }
        let subscription = Arc::new(Subscription {
            engine: Arc::clone(self),
            events: options.events,
            callback: options
                .callback
                .ok_or_else(|| Failure::argument("engine.callback"))?,
            release: options.release,
            context: options.context,
            finished: AtomicBool::new(false),
        });
        self.state()?
            .subscribers
            .try_reserve(1)
            .map_err(Failure::memory)?;
        let handle = registry::insert(self.handle(), 0, Arc::clone(&subscription))?;
        let mut state = self.state()?;
        if state.closing {
            drop(state);
            drop(registry::remove::<Subscription>(handle));
            return Err(closing());
        }
        state.subscribers.push(subscription);
        Ok(handle)
    }

    fn unsubscribe(self: &Arc<Self>, subscription: &Arc<Subscription>) -> Result<(), Failure> {
        let mut state = self.state()?;
        let attached = state.detach(subscription);
        if attached && !state.is_delivering(subscription) {
            state.producers += 1;
            drop(state);
            let _producer = Producer(Arc::clone(self));
            subscription.finish();
            return Ok(());
        }
        // The event thread finishes it after the running callback.
        while !in_callback() && !subscription.finished.load(Ordering::Acquire) {
            state = self.settled.wait(state).map_err(Failure::poisoned)?;
        }
        Ok(())
    }

    fn request_close(self: &Arc<Self>) -> Result<(), Failure> {
        let mut state = self.state()?;
        if state.closing {
            return Ok(());
        }
        state.closing = true;
        state.producers += 1;
        drop(state);
        // Documents and workers let go here, so their last events still find the event thread.
        let _producer = Producer(Arc::clone(self));
        let released = registry::retire(self.handle())?;
        for object in &released {
            if let Object::Task(task) = object {
                task.cancel();
            }
        }
        self.work.notify_all();
        Ok(())
    }

    fn join(&self) -> Result<(), Failure> {
        let mut state = self.state()?;
        while !state.ended {
            state = self.settled.wait(state).map_err(Failure::poisoned)?;
        }
        drop(state);
        let threads = mem::take(&mut *self.threads.lock().map_err(Failure::poisoned)?);
        for thread in threads {
            thread
                .join()
                .map_err(|_| Failure::internal("engine.thread"))?;
        }
        Ok(())
    }
}

pub(crate) fn nanoseconds(duration: std::time::Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

pub(crate) fn event(kind: u32, subject: u64) -> eoc_event {
    let none = eoc_revision {
        revision: 0,
        calculation: 0,
        external: 0,
    };
    eoc_event {
        size: 0,
        version: 0,
        kind,
        status: EOC_OK,
        sequence: 0,
        engine: 0,
        subject,
        document: 0,
        previous: none,
        current: none,
        phase: 0,
        commit: EOC_COMMIT_NONE,
        read_bytes: 0,
        written_bytes: 0,
        elapsed_ns: 0,
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_create(
    abi_version: u32,
    options: *const eoc_engine_options,
    engine: *mut eoc_engine,
) -> eoc_status {
    guard(|| {
        let [major, minor] = [abi_version >> 16, abi_version & 0xffff];
        if major != EOC_ABI_VERSION >> 16 || minor > EOC_ABI_VERSION & 0xffff {
            return Err(Failure::new(EOC_VERSION_MISMATCH, "abi.version")
                .versions(u64::from(EOC_ABI_VERSION), u64::from(abi_version)));
        }
        // SAFETY: eoc.h requires null or a readable sized struct, and a writable handle.
        let (options, output) = unsafe {
            let options = (!options.is_null()).then(|| input(options)).transpose()?;
            (options, Place::new(engine)?)
        };
        output.write(Engine::start(Limits::new(options)?)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_info_get(
    engine: eoc_engine,
    info: *mut eoc_engine_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let handle = engine;
        let engine = registry::get::<Engine>(handle)?;
        let documents = registry::count(handle, |o| matches!(o, Object::Document(_)))?;
        let state = engine.state()?;
        output.write(eoc_engine_info {
            size: 0,
            version: 0,
            task_threads: engine.limits.task_threads,
            max_pending_tasks: engine.limits.pending_tasks,
            max_input_bytes: engine.limits.input_bytes,
            backend: EOC_BACKEND_CPU,
            closing: state.closing.into(),
            documents,
            subscriptions: state.subscribers.len() as u32,
            max_tile_bytes: engine.limits.tile_bytes,
            pending_tasks: state.queue.len() as u32,
            failed_callbacks: state.failed_callbacks,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_engine_request_close(engine: eoc_engine) -> eoc_status {
    guard(|| registry::get::<Engine>(engine)?.request_close())
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_engine_close(engine: eoc_engine) -> eoc_status {
    guard(|| {
        let handle = engine;
        let engine = registry::get::<Engine>(handle)?;
        engine.request_close()?;
        if in_callback() {
            return Err(Failure::pending());
        }
        let _closer = engine.closer.lock().map_err(Failure::poisoned)?;
        engine.join()?;
        registry::remove::<Engine>(handle).map(drop)
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_engine_subscribe(
    engine: eoc_engine,
    options: *const eoc_subscription_options,
    subscription: *mut eoc_subscription,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable sized struct and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(subscription)?) };
        output.write(registry::get::<Engine>(engine)?.subscribe(options)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_unsubscribe(subscription: eoc_subscription) -> eoc_status {
    guard(|| {
        let (subscription, _entry) = registry::remove::<Subscription>(subscription)?;
        subscription.engine.unsubscribe(&subscription)
    })
}
