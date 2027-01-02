mod background;
mod clip;
mod content;
mod input;
mod operation;
mod view;

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ::eoc_worker::{
    Affected, Clocks, Custody, IdlePool, Instance, KeepError, KeptEvent, LostBranch, Restored,
    SessionKey, Settlement, Surface,
};
use eoc::desk::{
    Answer, Basis, Command, Info, Operation, Query, Question, Request as Edit, Revision, Update,
    Words,
};
use eoc::recovery::{self, BranchId, Limits, Store};
use eoc::storage::{Target, TargetError};
use eoc::{Access, Credential, DocumentApp, FileFormat, SaveTarget, Session};

use crate::abi::*;
use crate::buffer::Buffer;
use crate::document::describe_input;
use crate::engine::{Engine, event, in_callback};
use crate::failure::{Failure, contain, guard};
use crate::raw::{Output, Place, bytes, input, text, value};
use crate::registry;
use crate::task::Task;

pub(crate) use background::Opened;
pub use background::*;
pub use clip::*;
pub use content::*;
pub use input::*;
pub use operation::*;
pub use view::*;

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
    store: Store,
    /// What an earlier process left behind and nobody has asked for yet.
    lost: Option<VecDeque<LostEntry>>,
    /// Views given out so far.
    views: u64,
    /// The last picture of each view that is open, by document and view.
    surfaces: BTreeMap<(u64, u64), Surface>,
    /// What charts say where their file leaves the wording open.
    words: BTreeMap<u64, Words>,
    /// Documents that only results of tasks name so far, and how many of them do.
    offered: BTreeMap<u64, usize>,
}

type LostEntry = (LostBranch, Option<PathBuf>);

type Request = Box<dyn for<'a> FnOnce(&mut Host<'a>) + Send>;

/// Dropping the sender ends the process and its thread.
pub(crate) struct WorkerCell {
    engine: Arc<Engine>,
    app: DocumentApp,
    tasks: Mutex<Vec<Weak<Task>>>,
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

    fn track(&self, task: &Arc<Task>) -> Result<(), Failure> {
        let mut tasks = self.tasks.lock().map_err(Failure::poisoned)?;
        tasks.retain(|task| task.strong_count() > 0);
        tasks.push(Arc::downgrade(task));
        Ok(())
    }

    /// Takes no more requests and stops the one of a task, so that the end does not wait for it.
    fn stop(&self) -> Result<(), Failure> {
        drop(self.requests.lock().map_err(Failure::poisoned)?.take());
        let tasks = std::mem::take(&mut *self.tasks.lock().map_err(Failure::poisoned)?);
        for task in tasks.iter().filter_map(Weak::upgrade) {
            task.cancel();
        }
        Ok(())
    }
}

fn numbers(version: Revision) -> eoc_revision {
    eoc_revision {
        revision: version.revision,
        calculation: version.calculation,
        external: version.external,
    }
}

fn basis(expected: eoc_revision) -> Basis {
    Revision {
        revision: expected.revision,
        calculation: expected.calculation,
        external: expected.external,
    }
    .into()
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
            let document = self.number(session);
            self.forget_window(document);
            let mut exited = eoc_event {
                status: EOC_INTERNAL_ERROR,
                document,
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

    /// Views and words end with the process or the document that held them.
    fn forget_window(&mut self, document: u64) {
        self.surfaces.retain(|&(owner, _), _| owner != document);
        self.words.remove(&document);
    }

    fn current(&self, document: u64) -> Result<Basis, Failure> {
        Ok(self.instance.version(self.key(document)?)?.into())
    }

    fn ask(&mut self, document: u64, basis: Basis, query: Query) -> Result<Answer, Failure> {
        let key = self.key(document)?;
        Ok(self.instance.ask(key, &Question { basis, query })?)
    }

    /// Runs a command on a document or one of its views and tells when it changed the document.
    fn run(
        &mut self,
        document: u64,
        at: (Basis, Option<u64>),
        command: Command,
    ) -> Result<Update, Failure> {
        self.perform(document, at, command, None)
    }

    fn run_until(
        &mut self,
        document: u64,
        at: (Basis, Option<u64>),
        command: Command,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Update, Failure> {
        self.perform(document, at, command, Some(cancelled))
    }

    fn perform(
        &mut self,
        document: u64,
        (basis, view): (Basis, Option<u64>),
        command: Command,
        cancelled: Option<&dyn Fn() -> bool>,
    ) -> Result<Update, Failure> {
        let key = self.key(document)?;
        let before = self.instance.version(key)?;
        let request = Edit {
            basis,
            view,
            command,
        };
        let update = match cancelled {
            Some(cancelled) => self.instance.apply_until(key, &request, cancelled)?,
            None => self.instance.apply(key, &request)?,
        };
        if update.version != before {
            self.edited = true;
            self.engine.publish(eoc_event {
                document,
                previous: numbers(before),
                current: numbers(update.version),
                ..event(EOC_EVENT_DOCUMENT_CHANGED, self.worker)
            });
        }
        Ok(update)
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
            self.tell(key, event);
        }
        Ok(())
    }

    fn tell(&self, key: SessionKey, event: KeptEvent) {
        let (kind, result) = match event {
            KeptEvent::Point(result) => {
                let revision = result.map(|written| written.version.revision);
                (EOC_EVENT_WORKER_POINT, revision)
            }
            KeptEvent::Save(result) => (EOC_EVENT_WORKER_SAVED, result.map(|saved| saved.revision)),
            KeptEvent::Overdue { revision, .. } => (EOC_EVENT_WORKER_UNPROTECTED, Ok(revision)),
            KeptEvent::Failed(error) => (EOC_EVENT_WORKER_POINT, Err(error)),
        };
        let mut told = crate::engine::event(kind, self.worker);
        told.document = self.number(key);
        match result {
            Ok(revision) => told.current.revision = revision,
            Err(error) => {
                eprintln!(
                    "stage=ffi_keep session={} kind={kind} error={error:?}",
                    key.number()
                );
                let failure = Failure::from(error);
                (told.status, told.commit) = (failure.status, failure.commit);
            }
        }
        self.engine.publish(told);
    }

    /// Nobody can save any more, so what is not in a file goes into a recovery point.
    fn keep_all(&mut self) {
        let clocks = clocks(self.started);
        for (document, key) in std::mem::take(&mut self.documents) {
            let kept = match self.instance.close(key) {
                Err(KeepError::Recovery(recovery::Error::Unsaved { .. })) => {
                    self.instance.write_point(key, &clocks)
                }
                closed => closed,
            };
            if let Err(error) = kept {
                eprintln!("stage=ffi_keep_last document={document} error={error:?}");
            }
        }
    }

    fn issue(&mut self, key: SessionKey) -> u64 {
        let known = self.number(key);
        if known != 0 {
            return known;
        }
        self.issued += 1;
        self.documents.insert(self.issued, key);
        self.issued
    }

    fn describe(&mut self, document: u64) -> Result<Info, Failure> {
        let basis = self.current(document)?;
        match self.ask(document, basis, Query::Info)? {
            Answer::Info(info) => Ok(info),
            _ => Err(Failure::internal("worker.answer")),
        }
    }

    fn info(&mut self, document: u64) -> Result<eoc_worker_document_info, Failure> {
        let key = self.key(document)?;
        let state = self.instance.file_state(key)?;
        let info = self.describe(document)?;
        let input = info
            .input
            .ok_or_else(|| Failure::internal("worker.input"))?;
        let [app, input, format, variant] = describe_input(input);
        let recovered = self
            .instance
            .recovered(key)?
            .map(|recovered| recovered.from);
        Ok(eoc_worker_document_info {
            size: 0,
            version: 0,
            document,
            revision: numbers(info.version),
            saved_revision: state.saved.revision,
            object_count: info.objects as u64,
            app,
            input,
            format,
            variant,
            modified: state.is_modified().into(),
            read_only: (state.access == Access::ReadOnly).into(),
            can_undo: info.can_undo.into(),
            can_redo: info.can_redo.into(),
            has_file: self.instance.file_path(key)?.is_some().into(),
            recovered: match recovered {
                None => EOC_RECOVERED_NONE,
                Some(Restored::File) => EOC_RECOVERED_FILE,
                Some(Restored::Point) => EOC_RECOVERED_POINT,
                Some(Restored::Bytes) => EOC_RECOVERED_BYTES,
            },
            unsettled: self.instance.open_operation(key)?.is_some().into(),
            reserved: 0,
        })
    }

    fn save_as(&mut self, document: u64, path: &Path, replace: bool) -> Result<(), Failure> {
        let key = self.key(document)?;
        let own = self.instance.file_path(key)?;
        // Files that do not exist yet have no canonical path and cannot be the document's own.
        if own.is_some_and(|own| same_file(own, path)) {
            self.instance.save(key)?;
            return Ok(());
        }
        let target = match Target::new_file(path) {
            Err(TargetError::Exists) if replace => Target::existing(path)?,
            target => target?,
        };
        self.instance.save_as(key, target)?;
        Ok(())
    }

    fn next_lost(&mut self) -> Result<Option<LostEntry>, Failure> {
        if self.lost.is_none() {
            let listed = self.store.branches()?;
            let found = self.instance.recover_lost(elapsed(self.started))?;
            let found = found.into_iter().map(|lost| {
                let listed = listed.iter().find(|listed| listed.id == lost.0);
                let path = listed.and_then(|listed| listed.target.clone());
                (lost, path)
            });
            self.lost = Some(found.collect());
        }
        let waiting = self.lost.iter_mut().flatten().count();
        for _ in 0..waiting {
            let next = self.lost.as_mut().and_then(VecDeque::pop_front);
            // A branch whose content was in its file has nothing to show.
            if let Some(next) = next
                && !matches!(next.0.1, Ok(None))
            {
                return Ok(Some(next));
            }
        }
        Ok(None)
    }

    fn state(&mut self, document: u64) -> Result<eoc_worker_state, Failure> {
        let info = self.describe(document)?;
        let (revision, objects) = (info.version.revision, info.objects as u64);
        Ok(describe(document, revision, objects))
    }

    fn open(&mut self, format: FileFormat) -> Result<u64, Failure> {
        let mut session = Session::default();
        let data = session.create(format).and_then(|id| {
            let snapshot = session.document(id)?.snapshot()?;
            session.encode(&snapshot, SaveTarget::NewFile)
        })?;
        let now = elapsed(self.started);
        let key = self.instance.open_untitled(&data, now)?;
        Ok(self.issue(key))
    }
}

fn same_file(own: &Path, other: &Path) -> bool {
    matches!((own.canonicalize(), other.canonicalize()), (Ok(a), Ok(b)) if a == b)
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
    let started = started.and_then(|custody| {
        let store = custody.store.clone();
        let mut instance = Instance::start(&pool, app, custody)?;
        instance.set_compute_limit(engine.slots())?;
        Ok((instance, store))
    });
    let (instance, store) = match started {
        Ok(started) => started,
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
        store,
        lost: None,
        views: 0,
        surfaces: BTreeMap::new(),
        words: BTreeMap::new(),
        offered: BTreeMap::new(),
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
    host.keep_all();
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
        engine: Arc::clone(engine),
        app,
        tasks: Mutex::default(),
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
            let format = host.app.default_format();
            host.open(format)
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
                host.run(document, (Basis::revision(expected), None), command)?;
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
            Ok(host.instance.write_point(key, &clocks)?)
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

/// Empty text for a credential means that none was given.
fn credential(bytes: &[u8]) -> Option<Credential> {
    (!bytes.is_empty()).then(|| Credential::new(bytes.to_vec()))
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_open_file(
    worker: eoc_worker,
    options: *const eoc_worker_file_options,
    document: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires readable options and a writable number.
        let (options, output) = unsafe { (input(options)?, Place::new(document)?) };
        // SAFETY: eoc.h requires the path to stay readable until this call returns.
        let path = PathBuf::from(unsafe { text(options.path, options.path_length)? });
        // SAFETY: eoc.h requires the credential to stay readable until this call returns.
        let secret = unsafe { bytes(options.credential, options.credential_length)? };
        let secret = credential(secret);
        output.write(registry::get::<WorkerCell>(worker)?.call(move |host| {
            let (document, _) = host.open_path(&path, secret)?;
            host.offered.remove(&document);
            Ok(document)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_document_info_get(
    worker: eoc_worker,
    document: u64,
    info: *mut eoc_worker_document_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        let cell = registry::get::<WorkerCell>(worker)?;
        output.write(cell.call(move |host| host.info(document))?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_save(
    worker: eoc_worker,
    document: u64,
    info: *mut eoc_worker_document_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(info)? };
        output.write(registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            host.instance.save(key)?;
            host.info(document)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_save_as(
    worker: eoc_worker,
    document: u64,
    path: *const c_char,
    length: u64,
    replace: u32,
    info: *mut eoc_worker_document_info,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a readable path and a writable sized struct.
        let (path, output) = unsafe { (text(path, length)?, Output::new(info)?) };
        if replace > 1 {
            return Err(Failure::argument("worker.replace"));
        }
        let path = PathBuf::from(path);
        output.write(registry::get::<WorkerCell>(worker)?.call(move |host| {
            host.save_as(document, &path, replace == 1)?;
            host.info(document)
        })?);
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_set_autosave(
    worker: eoc_worker,
    document: u64,
    milliseconds: u64,
) -> eoc_status {
    guard(|| {
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            if milliseconds == 0 {
                host.instance.autosave(key)?.disable();
                return Ok(());
            }
            let state = host.instance.file_state(key)?;
            host.instance.autosave(key)?.enable(&state, milliseconds)?;
            // The schedule takes a change made before this into account.
            host.edited = true;
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_settle(
    worker: eoc_worker,
    document: u64,
    result: *mut u32,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable number.
        let output = unsafe { Place::new(result)? };
        let settled = registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            Ok(host.instance.settle(key)?)
        })?;
        output.write(match settled {
            Settlement::Committed => EOC_SAVE_COMMITTED,
            Settlement::NotCommitted => EOC_SAVE_NOT_COMMITTED,
            Settlement::InProgress => EOC_SAVE_IN_PROGRESS,
            Settlement::Unknown => EOC_SAVE_UNKNOWN,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_recover_lost(
    worker: eoc_worker,
    lost: *mut eoc_worker_lost,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires a writable sized struct.
        let output = unsafe { Output::new(lost)? };
        let next = registry::get::<WorkerCell>(worker)?.call(|host| {
            let Some(((branch, result), path)) = host.next_lost()? else {
                return Ok(None);
            };
            let opened = result.map_err(Failure::from);
            let (document, status) = match opened {
                Ok(Some(key)) => (host.issue(key), EOC_OK),
                Ok(None) => (0, EOC_OK),
                Err(failure) => (0, failure.status),
            };
            Ok(Some((branch.to_bytes(), document, status, path)))
        })?;
        let (branch, document, status, path) = next.unwrap_or(([0; 16], 0, EOC_OK, None));
        let path = path.map(|path| path.to_string_lossy().into_owned().into_bytes());
        let path = path.map(|path| registry::insert_buffer(Buffer::Bytes(path)));
        let word = |from: usize| {
            let mut word = [0; 8];
            word.copy_from_slice(&branch[from..from + 8]);
            u64::from_ne_bytes(word)
        };
        output.write(eoc_worker_lost {
            size: 0,
            version: 0,
            branch: [word(0), word(8)],
            document,
            path: path.transpose()?.unwrap_or_default(),
            status,
            reserved: 0,
        });
        Ok(())
    })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn eoc_worker_recover_branch(
    worker: eoc_worker,
    branch: *const u64,
    credential: *const u8,
    credential_length: u64,
    document: *mut u64,
) -> eoc_status {
    guard(|| {
        // SAFETY: eoc.h requires two readable numbers, a readable credential and a writable number.
        let (branch, secret, output) = unsafe {
            (
                value(branch.cast::<[u64; 2]>())?,
                bytes(credential, credential_length)?,
                Place::new(document)?,
            )
        };
        let mut id = [0; 16];
        id[..8].copy_from_slice(&branch[0].to_ne_bytes());
        id[8..].copy_from_slice(&branch[1].to_ne_bytes());
        let secret = self::credential(secret);
        output.write(registry::get::<WorkerCell>(worker)?.call(move |host| {
            let now = elapsed(host.started);
            let id = BranchId::from_bytes(id);
            let key = host.instance.recover_branch(id, secret, now)?;
            Ok(key.map_or(0, |key| host.issue(key)))
        })?);
        Ok(())
    })
}

fn close_document(worker: eoc_worker, document: u64, discard: bool) -> eoc_status {
    guard(|| {
        registry::get::<WorkerCell>(worker)?.call(move |host| {
            let key = host.key(document)?;
            if discard {
                host.instance.discard(key)?;
            } else {
                host.instance.close(key)?;
            }
            host.documents.remove(&document);
            host.forget_window(document);
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_close_document(worker: eoc_worker, document: u64) -> eoc_status {
    close_document(worker, document, false)
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_discard_document(worker: eoc_worker, document: u64) -> eoc_status {
    close_document(worker, document, true)
}

#[unsafe(no_mangle)]
pub extern "C" fn eoc_worker_close(worker: eoc_worker) -> eoc_status {
    guard(|| {
        let (cell, _entry) = registry::remove::<WorkerCell>(worker)?;
        cell.stop()?;
        if in_callback() {
            return Ok(());
        }
        let stopped = cell.stopped.lock().map_err(Failure::poisoned)?;
        stopped.recv().map_err(|_| ended())?
    })
}
