use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ::eoc_worker::{
    Affected, Command, DocumentState, IdlePool, Instance, MAX_ATOM_BYTES, SessionKey,
};
use eoc::DocumentApp;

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
    instance: Instance<'a>,
    documents: BTreeMap<u64, SessionKey>,
    issued: u64,
    broken: bool,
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
            if unknown.is_some() {
                exited.status = EOC_COMMIT_UNKNOWN;
                exited.commit = EOC_COMMIT_MAYBE;
            }
            self.engine.publish(exited);
        }
        Ok(())
    }

    fn execute(
        &mut self,
        document: u64,
        expected: u64,
        command: Command,
    ) -> Result<DocumentState, Failure> {
        let key = self.key(document)?;
        let ticket = self.instance.enqueue(key, expected, command)?;
        // Every request is run before the next is accepted, so the queue holds this one only.
        match self.instance.run_next() {
            Ok(Some(done)) if done.ticket == ticket => Ok(done.result?),
            _ => {
                // The edit may still be queued. End the worker so it can never run late.
                self.broken = true;
                Err(Failure::unknown("worker.order"))
            }
        }
    }
}

fn describe(document: u64, state: &DocumentState) -> Result<eoc_worker_state, Failure> {
    let last = state.last.as_deref().unwrap_or_default().as_bytes();
    let mut text = [0; MAX_ATOM_BYTES];
    let room = text
        .get_mut(..last.len())
        .ok_or_else(|| Failure::internal("worker.text"))?;
    for (to, &from) in room.iter_mut().zip(last) {
        *to = from as c_char;
    }
    Ok(eoc_worker_state {
        size: 0,
        version: 0,
        document,
        revision: state.revision,
        atom_count: state.count as u32,
        text_length: last.len() as u32,
        text,
    })
}

/// What the thread of a worker needs from the thread that starts it.
struct Startup {
    program: PathBuf,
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
    let started = Instance::start(&pool, app).and_then(|mut instance| {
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
        instance,
        documents: BTreeMap::new(),
        issued: 0,
        broken: false,
    };
    while !host.broken {
        match startup.incoming.recv_timeout(POLL) {
            Ok(request) => request(&mut host),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Err(error) = host.report() {
            eprintln!("stage=ffi_worker_poll error={error:?}");
        }
    }
    // Take note of a process that already ended, which leaves nothing to shut down.
    host.report()?;
    Ok(host.instance.shutdown()?)
}

fn refuse(ready: &Sender<Result<(), Failure>>, error: ::eoc_worker::Error) -> Result<(), Failure> {
    ready.send(Err(error.into())).map_err(|_| ended())
}

fn start(engine: &Arc<Engine>, program: PathBuf, app: DocumentApp) -> Result<u64, Failure> {
    let (requests, incoming) = mpsc::channel::<Request>();
    let (ready, started) = mpsc::channel();
    let (name, named) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let startup = Startup {
        program,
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
        output.write(start(&engine, program.into(), app)?);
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
            let key = host.instance.open()?;
            host.issued += 1;
            host.documents.insert(host.issued, key);
            Ok(host.issued)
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
            EOC_WORKER_INSERT_ATOM => Command::InsertAtom(text.into()),
            EOC_WORKER_UNDO if text.is_empty() => Command::Undo,
            EOC_WORKER_REDO if text.is_empty() => Command::Redo,
            EOC_WORKER_INSPECT if text.is_empty() => Command::Inspect,
            _ => return Err(Failure::argument("worker.command")),
        };
        let state = registry::get::<WorkerCell>(worker)?
            .call(move |host| describe(document, &host.execute(document, expected, command)?))?;
        output.write(state);
        Ok(())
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
                return describe(
                    0,
                    &DocumentState {
                        revision: 0,
                        count: 0,
                        last: None,
                    },
                );
            };
            let state = host.instance.finish_recovery()?;
            describe(host.number(key), &state)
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
            host.instance.close(key)?;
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
