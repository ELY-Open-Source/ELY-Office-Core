use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ::eoc_worker::{Affected, Clocks, Custody, IdlePool, Instance, KeptEvent, SessionKey};
use eoc::desk::{Answer, Basis, Command, Operation, Query, Question, Request as Edit};
use eoc::recovery::Limits;
use eoc::{DocumentApp, SaveTarget, Session};

use crate::abi::*;
use crate::engine::{Engine, event, in_callback};
use crate::failure::{Failure, contain, guard};
use crate::raw::{Output, Place, input, text};
use crate::registry;

const POLL: Duration = Duration::from_millis(250);

/// Owned by one thread, which is the only one to talk to the process.
struct Host<'a> {
    engine: &'a Arc<Engine>,
    worker: u64,
    app: DocumentApp,
    instance: Instance<'a>,
    started: Instant,
    documents: BTreeMap<u64, SessionKey>,
    issued: u64,
    /// An edit has not been taken into the schedule of the recovery points yet.
    edited: bool,
}

type Request = Box<dyn for<'a> FnOnce(&mut Host<'a>) + Send>;

/// Dropping the sender ends the process and its thread.
pub(crate) struct WorkerCell {
    requests: Mutex<Option<Sender<Request>>>,
    stopped: Mutex<Receiver<Result<(), Failure>>>,
}

fn ended() -> Failure {
    Failure::handle()
}

impl WorkerCell {
    fn call<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Host<'_>) -> Result<R, Failure> + Send + 'static,
    ) -> Result<R, Failure> {
        let (reply, answer) = mpsc::channel();
        let request: Request = Box::new(move |host| {
            let result =
                contain(|| work(host)).unwrap_or_else(|| Err(Failure::unknown("worker.panic")));
            // The caller waits for the answer, so only its own panic can have dropped the receiver.
            if reply.send(result).is_err() {
                eprintln!("stage=ffi_worker error=no_caller");
            }
        });
        self.requests
            .lock()
            .map_err(Failure::poisoned)?
            .as_ref()
            .ok_or_else(ended)?
            .send(request)
            .map_err(|_| ended())?;
        answer.recv().map_err(|_| ended())?
    }
}

impl Host<'_> {
    fn key(&self, document: u64) -> Result<SessionKey, Failure> {
        self.documents
            .get(&document)
            .copied()
            .ok_or_else(Failure::handle)
    }

    fn number(&self, key: SessionKey) -> u64 {
        self.documents
            .iter()
            .find_map(|(&number, &found)| (found == key).then_some(number))
            .unwrap_or_default()
    }

    fn report(&mut self) -> Result<(), Failure> {
        for affected in self.instance.take_affected()? {
            let Affected {
                session,
                revision,
                unknown,
                ..
            } = affected;
            let mut exited = eoc_event {
                status: EOC_INTERNAL_ERROR,
                document: self.number(session),
                ..event(EOC_EVENT_WORKER_EXITED, self.worker)
            };
            exited.previous.revision = revision;
            exited.current.revision = revision;
            if unknown {
                exited.status = EOC_COMMIT_UNKNOWN;
                exited.commit = EOC_COMMIT_MAYBE;
            }
            self.engine.publish(exited);
        }
        Ok(())
    }

    /// Writes the recovery points that are due. A document that fails does not stop the others.
    fn keep(&mut self) -> Result<(), Failure> {
        let started = self.started;
        let due = self.instance.next_due_ms();
        let due = due.is_some_and(|due| due <= elapsed(started));
        if !std::mem::take(&mut self.edited) && !due {
            return Ok(());
        }
        for (key, event) in self.instance.poll(&clocks(started))? {
            if let KeptEvent::Point(Err(error)) = event {
                eprintln!("stage=ffi_point session={} error={error:?}", key.number());
            }
        }
        Ok(())
    }

    fn state(&mut self, document: u64) -> Result<eoc_worker_state, Failure> {
        let key = self.key(document)?;
        let revision = self.instance.revision(key)?;
        let question = Question {
            basis: Basis::revision(revision),
            query: Query::Info,
        };
        let Answer::Info(info) = self.instance.ask(key, &question).map_err(kept)? else {
            return Err(Failure::internal("worker.answer"));
        };
        Ok(describe(document, revision, info.objects as u64))
    }

    fn execute(&mut self, document: u64, expected: u64, command: Command) -> Result<(), Failure> {
        let key = self.key(document)?;
        let request = Edit {
            basis: Basis::revision(expected),
            view: None,
            command,
        };
        self.instance.apply(key, &request).map_err(kept)?;
        self.edited = true;
        Ok(())
    }

    /// Opens an empty document in the usual format of the worker's application.
    fn open(&mut self, app: DocumentApp) -> Result<u64, Failure> {
        let mut session = Session::default();
        let data = session.create(app.default_format()).and_then(|id| {
            let snapshot = session.document(id)?.snapshot()?;
            session.encode(&snapshot, SaveTarget::NewFile)
        })?;
        let now = elapsed(self.started);
        let key = self.instance.open_untitled(&data, now).map_err(kept)?;
        self.issued += 1;
        self.documents.insert(self.issued, key);
        Ok(self.issued)
    }
}

fn kept(error: ::eoc_worker::KeepError) -> Failure {
    ::eoc_worker::Error::from(error).into()
}

fn elapsed(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}

fn wall_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| u64::try_from(now.as_millis()).unwrap_or(u64::MAX))
}

fn clocks(started: Instant) -> Clocks {
    Clocks {
        monotonic_ms: Arc::new(move || elapsed(started)),
        wall_ms: Arc::new(wall_ms),
    }
}

fn describe(document: u64, revision: u64, object_count: u64) -> eoc_worker_state {
    eoc_worker_state {
        size: 0,
        version: 0,
        document,
        revision,
        object_count,
    }
}

/// What the thread of a worker needs from the thread that starts it.
struct Startup {
    program: PathBuf,
    directory: PathBuf,
    app: DocumentApp,
    ready: Sender<Result<(), Failure>>,
    named: Receiver<u64>,
    incoming: Receiver<Request>,
}

fn serve(engine: &Arc<Engine>, startup: Startup) -> Result<(), Failure> {
    let (program, app) = (startup.program, startup.app);
    let pool = match IdlePool::new(&program, 0, &[app], None) {
        Ok(pool) => pool,
        Err(error) => return refuse(&startup.ready, error),
    };
    let points = startup.directory.join("points");
    let custody = Custody::open(
        &startup.directory.join("records"),
        &points,
        Limits::default(),
    );
    let started = custody.map_err(::eoc_worker::Error::from);
    let started = started
        .and_then(|custody| Instance::start(&pool, app, custody))
        .and_then(|mut instance| {
            instance.set_compute_limit(engine.slots())?;
            Ok(instance)
        });
    let instance = match started {
        Ok(instance) => instance,
        Err(error) => return refuse(&startup.ready, error),
    };
    startup.ready.send(Ok(())).map_err(|_| ended())?;
    let mut host = Host {
        engine,
        worker: startup.named.recv().map_err(|_| ended())?,
        app,
        instance,
        started: Instant::now(),
        documents: BTreeMap::new(),
        issued: 0,
        edited: false,
    };
    loop {
        match startup.incoming.recv_timeout(POLL) {
            Ok(request) => request(&mut host),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Err(error) = host.report() {
            eprintln!("stage=ffi_worker_poll error={error:?}");
        }
        if let Err(error) = host.keep() {
            eprintln!("stage=ffi_worker_keep error={error:?}");
        }
    }
    // Take note of a process that already ended, which leaves nothing to shut down.
    host.report()?;
    Ok(host.instance.shutdown()?)
}

fn refuse(ready: &Sender<Result<(), Failure>>, error: ::eoc_worker::Error) -> Result<(), Failure> {
    ready.send(Err(error.into())).map_err(|_| ended())
}

fn start(
    engine: &Arc<Engine>,
    (program, directory): (PathBuf, PathBuf),
    app: DocumentApp,
) -> Result<u64, Failure> {
    let (requests, incoming) = mpsc::channel::<Request>();
    let (ready, started) = mpsc::channel();
    let (name, named) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let startup = Startup {
        program,
        directory,
        app,
        ready,
        named,
        incoming,
    };
    engine.spawn("eoc-worker", move |engine| {
        // Nobody listens after a close inside a callback or an engine close.
        if let Err(mpsc::SendError(Err(error))) = stop.send(serve(engine, startup)) {
            eprintln!("stage=ffi_worker_stop error={error:?}");
        }
    })?;
    started
        .recv()
        .map_err(|_| Failure::internal("worker.start"))??;
    let cell = Arc::new(WorkerCell {
        requests: Mutex::new(Some(requests)),
        stopped: Mutex::new(stopped),
    });
    let handle = registry::insert(engine.handle(), 0, cell)?;
    name.send(handle).map_err(|_| ended())?;
    Ok(handle)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_start(
    engine: eoc_engine,
    options: *const eoc_worker_options,
    worker: *mut eoc_worker,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable handle.
        let (options, output) = unsafe { (input(options)?, Place::new(worker)?) };
        // SAFETY: eoc.h requires the path to stay readable until this call returns.
        let program = unsafe { text(options.program, options.program_length)? };
        // SAFETY: eoc.h requires the path to stay readable until this call returns.
        let directory = unsafe { text(options.directory, options.directory_length)? };
        if directory.is_empty() {
            return Err(Failure::argument("worker.directory"));
        }
        if options.reserved != 0 {
            return Err(Failure::argument("abi.reserved"));
        }
        let app = match options.app {
            EOC_APP_DOC => DocumentApp::Doc,
            EOC_APP_TABLE => DocumentApp::Table,
            EOC_APP_SHOW => DocumentApp::Show,
            _ => return Err(Failure::argument("worker.app")),
        };
        let engine = registry::get::<Engine>(engine)?;
        let paths = (program.into(), directory.into());
        output.write(start(&engine, paths, app)?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_info_get(
    worker: eoc_worker,
    info: *mut eoc_worker_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let process = registry::get::<WorkerCell>(worker)?.call(|host| {
            host.report()?;
            Ok(host.instance.pid())
        })?;
        output.write(eoc_worker_info {
            size: 0,
            version: 0,
            process_id: process.unwrap_or_default(),
            running: process.is_some().into(),
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_open(worker: eoc_worker, document: *mut u64) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable number.
        let output = unsafe { Place::new(document)? };
        output.write(registry::get::<WorkerCell>(worker)?.call(|host| {
            let app = host.app;
            host.open(app)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_execute(
    worker: eoc_worker,
    document: u64,
    expected: u64,
    command: u32,
    text: *const c_char,
    length: u64,
    state: *mut eoc_worker_state,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable text and a writable sized struct.
        let (text, output) = unsafe { (self::text(text, length)?, Output::new(state)?) };
        let command = match command {
            EOC_WORKER_INSERT_PARAGRAPH => {
                Some(Command::Transaction(vec![Operation::InsertParagraph {
                    before: None,
                    text: text.into(),
                }]))
            }
            EOC_WORKER_UNDO if text.is_empty() => Some(Command::Undo),
            EOC_WORKER_REDO if text.is_empty() => Some(Command::Redo),
            EOC_WORKER_INSPECT if text.is_empty() => None,
            _ => return Err(Failure::argument("worker.command")),
        };
        let state = registry::get::<WorkerCell>(worker)?.call(move |host| {
            if let Some(command) = command {
                host.execute(document, expected, command)?;
            } else if host.instance.revision(host.key(document)?)? != expected {
                return Err(::eoc_worker::Error::StaleRevision.into());
            }
            host.state(document)
        })?;
        output.write(state);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_write_point(worker: eoc_worker, document: u64) -> eoc_status {
    guard(|| {
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            let clocks = clocks(host.started);
            host.instance.write_point(key, &clocks).map_err(kept)
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_recover(
    worker: eoc_worker,
    state: *mut eoc_worker_state,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(state)? };
        let state = registry::get::<WorkerCell>(worker)?.call(|host| {
            let Some(key) = host.instance.begin_recovery()? else {
                return Ok(describe(0, 0, 0));
            };
            host.instance.finish_recovery()?;
            host.state(host.number(key))
        })?;
        output.write(state);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_close_document(worker: eoc_worker, document: u64) -> eoc_status {
    guard(|| {
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            host.instance.discard(key).map_err(kept)?;
            host.documents.remove(&document);
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_close(worker: eoc_worker) -> eoc_status {
    guard(|| {
        let (cell, _entry) = registry::remove::<WorkerCell>(worker)?;
        drop(cell.requests.lock().map_err(Failure::poisoned)?.take());
        if in_callback() {
            return Ok(());
        }
        let stopped = cell.stopped.lock().map_err(Failure::poisoned)?;
        stopped.recv().map_err(|_| ended())?
    })
}
