mod custody;

use std::collections::{BTreeMap, VecDeque};
use std::mem;
use std::num::NonZeroUsize;

use custody::Kept;
pub use custody::{
    Clocks, Custody, FileOpened, KeepError, KeptEvent, LostBranch, Recovered, Restored, Saved,
    Settlement,
};
use eoc::recovery::{BranchId, Listed};

use crate::{
    Checkpoint, Command, DocumentApp, DocumentHandle, DocumentState, Error, IdlePool, IdleStart,
    MAX_ATOM_BYTES, MAX_ATOMS, SessionHandle, Worker, local_handshake,
};

pub const QUEUE_LIMIT: usize = 32;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionKey {
    instance: u128,
    number: u64,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Ticket {
    session: SessionKey,
    generation: u128,
    sequence: u64,
}

impl SessionKey {
    pub fn number(self) -> u64 {
        self.number
    }
}

impl Ticket {
    pub fn session(self) -> SessionKey {
        self.session
    }
}

#[derive(Debug)]
pub struct Completion {
    pub ticket: Ticket,
    /// The revision the request named.
    pub expected: u64,
    pub result: Result<DocumentState, Error>,
}

#[derive(Debug)]
pub struct Affected {
    pub session: SessionKey,
    pub revision: u64,
    pub cancelled: Vec<Ticket>,
    pub unknown: Option<Ticket>,
    pub isolated: bool,
    /// Where the persistent recovery points of this session are.
    pub recovery: Option<BranchId>,
}

#[derive(Clone, Copy)]
struct Binding {
    session: SessionHandle,
    document: DocumentHandle,
}

fn release(worker: &mut Worker, session: SessionHandle) {
    if let Err(error) = worker.close_session(session) {
        eprintln!("stage=session_release error={error:?}");
    }
}

impl Binding {
    fn create(worker: &mut Worker) -> Result<Self, Error> {
        Self::with(worker, Worker::new_document)
    }

    fn with<E: From<Error>>(
        worker: &mut Worker,
        open: impl FnOnce(&mut Worker, SessionHandle) -> Result<DocumentHandle, E>,
    ) -> Result<Self, E> {
        let session = worker.open_session()?;
        match open(worker, session) {
            Ok(document) => Ok(Self { session, document }),
            Err(error) => {
                release(worker, session);
                Err(error)
            }
        }
    }

    fn release(self, worker: &mut Worker) {
        release(worker, self.session);
    }
}

/// The session a lost document is being reopened in. A kept document is opened when it is finished.
#[derive(Clone, Copy)]
struct Restoring {
    key: SessionKey,
    session: SessionHandle,
    document: Option<DocumentHandle>,
}

struct Request {
    ticket: Ticket,
    expected: u64,
    command: Command,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Interruption {
    #[default]
    None,
    Request,
    Recovery,
    Isolated,
}

#[derive(Default)]
struct Record {
    binding: Option<Binding>,
    checkpoint: Checkpoint,
    committed: Option<Ticket>,
    queue: VecDeque<Request>,
    issued: u64,
    interruption: Interruption,
    recovery: Option<BranchId>,
    kept: Option<Box<Kept>>,
}

impl Record {
    fn cancel(&mut self) -> Vec<Ticket> {
        self.queue.drain(..).map(|request| request.ticket).collect()
    }

    fn prepare(&mut self, request: &Request) -> Result<(), Error> {
        let checkpoint = &mut self.checkpoint;
        if request.expected != checkpoint.revision {
            return Err(Error::StaleRevision);
        }
        if self.kept.is_some() {
            return Ok(());
        }
        if let Command::InsertAtom(atom) = &request.command {
            crate::edits::check_insert(atom, checkpoint.cursor, MAX_ATOMS)?;
            if checkpoint.cursor == checkpoint.atoms.len() {
                checkpoint
                    .atoms
                    .try_reserve(1)
                    .map_err(|_| Error::ResourceLimit)?;
            }
        }
        Ok(())
    }

    fn accept(&mut self, request: Request, state: &DocumentState) -> Result<(), Error> {
        if self.kept.is_some() {
            // The client has compared the revision with the one the request named.
            if state.revision != request.expected {
                self.checkpoint.revision = state.revision;
                self.committed = Some(request.ticket);
            }
            self.interruption = Interruption::None;
            return Ok(());
        }
        let checkpoint = &mut self.checkpoint;
        let next = match &request.command {
            Command::InsertAtom(_) => Some(checkpoint.cursor + 1),
            Command::Undo => checkpoint.cursor.checked_sub(1),
            Command::Redo => Some(checkpoint.cursor + 1),
            Command::Inspect => Some(checkpoint.cursor),
        }
        .ok_or(Error::Corrupt)?;
        let write = request.command != Command::Inspect;
        let revision = request
            .expected
            .checked_add(u64::from(write))
            .ok_or(Error::Corrupt)?;
        let last = match &request.command {
            Command::InsertAtom(atom) => Some(atom),
            _ => checkpoint.atoms.get(..next).ok_or(Error::Corrupt)?.last(),
        };
        if state.revision != revision || state.count != next || state.last.as_ref() != last {
            return Err(Error::Corrupt);
        }
        if let Command::InsertAtom(atom) = request.command {
            checkpoint.atoms.truncate(checkpoint.cursor);
            checkpoint.atoms.push(atom);
        }
        if write {
            checkpoint.cursor = next;
            checkpoint.revision = revision;
            self.committed = Some(request.ticket);
        }
        self.interruption = Interruption::None;
        Ok(())
    }
}

pub struct Instance<'a> {
    pool: &'a IdlePool,
    app: DocumentApp,
    worker: Option<Worker>,
    identity: u128,
    opened: u64,
    sessions: BTreeMap<SessionKey, Record>,
    ready: VecDeque<SessionKey>,
    pending: VecDeque<SessionKey>,
    restoring: Option<Restoring>,
    affected: Vec<Affected>,
    events: Vec<(SessionKey, KeptEvent)>,
    custody: Option<Custody>,
    slots: Option<NonZeroUsize>,
    /// The branches found after the last loss, which every document compares itself with.
    listed: Option<Vec<Listed>>,
}

impl<'a> Instance<'a> {
    pub fn start(pool: &'a IdlePool, app: DocumentApp) -> Result<Self, Error> {
        let worker = pool.open(app, local_handshake())?;
        Ok(Self {
            pool,
            app,
            identity: worker.generation(),
            worker: Some(worker),
            opened: 0,
            sessions: BTreeMap::new(),
            ready: VecDeque::new(),
            pending: VecDeque::new(),
            restoring: None,
            affected: Vec::new(),
            events: Vec::new(),
            custody: None,
            slots: None,
            listed: None,
        })
    }

    /// Limits the compute threads of the current process and of those that replace it.
    pub fn set_compute_limit(&mut self, limit: NonZeroUsize) -> Result<(), Error> {
        self.slots = Some(limit);
        self.detect_exit()?;
        match &mut self.worker {
            Some(worker) => worker.set_compute_limit(limit),
            None => Ok(()),
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.worker.as_ref().map(Worker::pid)
    }

    pub fn first_screen(&mut self) -> Result<Option<IdleStart>, Error> {
        self.detect_exit()?;
        self.pool
            .first_screen(self.worker.as_mut().ok_or(Error::InvalidHandle)?)
    }

    fn ensure_worker(&mut self) -> Result<&mut Worker, Error> {
        if self.worker.is_none() {
            let mut worker = self.pool.open(self.app, local_handshake())?;
            if let Some(limit) = self.slots {
                worker.set_compute_limit(limit)?;
            }
            self.worker = Some(worker);
        }
        self.worker.as_mut().ok_or(Error::InternalError)
    }

    pub fn open(&mut self) -> Result<SessionKey, Error> {
        self.detect_exit()?;
        let number = self.opened.checked_add(1).ok_or(Error::ResourceLimit)?;
        let binding = Binding::create(self.ensure_worker()?)?;
        self.opened = number;
        let key = SessionKey {
            instance: self.identity,
            number,
        };
        self.sessions.insert(
            key,
            Record {
                binding: Some(binding),
                ..Record::default()
            },
        );
        Ok(key)
    }

    fn record(&self, key: SessionKey) -> Result<&Record, Error> {
        self.sessions.get(&key).ok_or(Error::InvalidHandle)
    }

    pub fn checkpoint(&self, key: SessionKey) -> Result<&Checkpoint, Error> {
        Ok(&self.record(key)?.checkpoint)
    }

    pub fn last_commit(&self, key: SessionKey) -> Result<Option<Ticket>, Error> {
        Ok(self.record(key)?.committed)
    }

    /// Keep the branch of a session's recovery points here, where a lost process cannot take it along.
    pub fn bind_recovery(&mut self, key: SessionKey, branch: BranchId) -> Result<(), Error> {
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        record.recovery = Some(branch);
        Ok(())
    }

    pub fn enqueue(
        &mut self,
        key: SessionKey,
        expected: u64,
        mut command: Command,
    ) -> Result<Ticket, Error> {
        self.detect_exit()?;
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        record.binding.ok_or(Error::InvalidHandle)?;
        let generation = self
            .worker
            .as_ref()
            .ok_or(Error::InvalidHandle)?
            .generation();
        if record.queue.len() >= QUEUE_LIMIT {
            return Err(Error::ResourceLimit);
        }
        if let Command::InsertAtom(atom) = &mut command {
            if atom.len() > MAX_ATOM_BYTES {
                return Err(Error::ResourceLimit);
            }
            if atom.capacity() > MAX_ATOM_BYTES {
                atom.shrink_to_fit();
            }
        }
        let sequence = record.issued.checked_add(1).ok_or(Error::ResourceLimit)?;
        let ticket = Ticket {
            session: key,
            generation,
            sequence,
        };
        record
            .queue
            .try_reserve(1)
            .map_err(|_| Error::ResourceLimit)?;
        if record.queue.is_empty() {
            self.ready
                .try_reserve(1)
                .map_err(|_| Error::ResourceLimit)?;
            self.ready.push_back(key);
        }
        record.queue.push_back(Request {
            ticket,
            expected,
            command,
        });
        record.issued = sequence;
        Ok(ticket)
    }

    pub fn is_current(&mut self, ticket: Ticket) -> Result<bool, Error> {
        self.detect_exit()?;
        Ok(self
            .worker
            .as_ref()
            .is_some_and(|w| w.generation() == ticket.generation)
            && self
                .sessions
                .get(&ticket.session)
                .is_some_and(|r| r.binding.is_some()))
    }

    pub fn run_next(&mut self) -> Result<Option<Completion>, Error> {
        self.detect_exit()?;
        let Some(key) = self.ready.pop_front() else {
            return Ok(None);
        };
        let record = self.sessions.get_mut(&key).ok_or(Error::InternalError)?;
        let request = record.queue.pop_front().ok_or(Error::InternalError)?;
        if !record.queue.is_empty() {
            self.ready.push_back(key);
        }
        let (ticket, expected) = (request.ticket, request.expected);
        let result = self.dispatch(request);
        Ok(Some(Completion {
            ticket,
            expected,
            result,
        }))
    }

    fn dispatch(&mut self, request: Request) -> Result<DocumentState, Error> {
        let key = request.ticket.session;
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        let binding = record.binding.ok_or(Error::InvalidHandle)?;
        let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
        if request.ticket.generation != worker.generation() {
            return Err(Error::InvalidHandle);
        }
        record.prepare(&request)?;
        let write = request.command != Command::Inspect;
        let result = worker.execute(
            binding.session,
            binding.document,
            request.expected,
            &request.command,
        );
        let unknown = write.then_some(request.ticket);
        if matches!(result, Err(Error::CommitUnknown)) {
            self.invalidate(Some(key), unknown);
            return result;
        }
        match worker.exited() {
            Ok(false) => {}
            Ok(true) => {
                let interrupted = matches!(
                    result,
                    Err(Error::Io(_) | Error::Timeout | Error::InternalError)
                );
                self.invalidate(
                    interrupted.then_some(key),
                    unknown.filter(|_| result.is_ok()),
                );
                return result.and(Err(if write {
                    Error::CommitUnknown
                } else {
                    Error::InvalidHandle
                }));
            }
            Err(error) => {
                eprintln!("stage=verify_process error={error:?}");
                self.invalidate(None, unknown);
                return Err(if write { Error::CommitUnknown } else { error });
            }
        }
        let state = result?;
        if let Err(error) = record.accept(request, &state) {
            eprintln!("stage=verify_result session={} error={error:?}", key.number);
            self.invalidate(Some(key), unknown);
            return Err(if write { Error::CommitUnknown } else { error });
        }
        Ok(state)
    }

    fn detect_exit(&mut self) -> Result<(), Error> {
        if let Some(worker) = &mut self.worker
            && worker.exited()?
        {
            self.invalidate(self.restoring.map(|r| r.key), None);
        }
        Ok(())
    }

    fn invalidate(&mut self, cause: Option<SessionKey>, unknown: Option<Ticket>) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let restoring = self.restoring.take().map(|r| r.key);
        self.ready.clear();
        self.listed = None;
        let start = self.affected.len();
        for (&key, record) in &mut self.sessions {
            if record.binding.take().is_none() && Some(key) != restoring {
                continue;
            }
            if Some(key) == cause {
                record.interruption = match record.interruption {
                    Interruption::None if restoring == Some(key) => Interruption::Recovery,
                    Interruption::None => Interruption::Request,
                    _ => Interruption::Isolated,
                };
            } else {
                self.pending.push_back(key);
            }
            self.affected.push(Affected {
                session: key,
                revision: record.checkpoint.revision,
                cancelled: record.cancel(),
                unknown: unknown.filter(|ticket| ticket.session == key),
                isolated: record.interruption == Interruption::Isolated,
                recovery: record.recovery,
            });
        }
        if let Some(key) = cause
            && self.sessions[&key].interruption != Interruption::Isolated
        {
            self.pending.push_back(key);
        }
        eprintln!(
            "stage=instance_exit pid={} affected={} pending={} session={:?}",
            worker.pid(),
            self.affected.len() - start,
            self.pending.len(),
            cause.map(|key| key.number)
        );
    }

    pub fn take_affected(&mut self) -> Result<Vec<Affected>, Error> {
        self.detect_exit()?;
        Ok(mem::take(&mut self.affected))
    }

    pub fn begin_recovery(&mut self) -> Result<Option<SessionKey>, Error> {
        self.detect_exit()?;
        if self.restoring.is_some() {
            return Err(Error::Conflict);
        }
        if self.pending.is_empty() {
            return Ok(None);
        }
        self.finish_saves();
        // A document whose commit has not reported yet waits, and the others go first.
        let next = self.pending.iter().position(|key| {
            let kept = self.sessions.get(key).and_then(|r| r.kept.as_ref());
            !kept.is_some_and(|kept| kept.awaits_result())
        });
        let index = next.ok_or(Error::Conflict)?;
        let key = self.pending[index];
        let kept = self.record(key)?.kept.is_some();
        let worker = self.ensure_worker()?;
        let started = if kept {
            worker.open_session().map(|session| (session, None))
        } else {
            Binding::create(worker).map(|binding| (binding.session, Some(binding.document)))
        };
        let (session, document) = started.inspect_err(|error| {
            eprintln!(
                "stage=recovery_start session={} error={error:?}",
                key.number
            );
        })?;
        self.pending.remove(index);
        self.restoring = Some(Restoring {
            key,
            session,
            document,
        });
        Ok(Some(key))
    }

    pub fn finish_recovery(&mut self) -> Result<DocumentState, Error> {
        self.detect_exit()?;
        let restoring = self.restoring.ok_or(Error::InvalidHandle)?;
        let (key, session) = (restoring.key, restoring.session);
        let Some(document) = restoring.document else {
            return self.finish_kept(key, session);
        };
        let binding = Binding { session, document };
        let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        let snapshot = &record.checkpoint;
        let result = worker.restore(binding.session, binding.document, snapshot);
        if matches!(result, Err(Error::CommitUnknown)) || worker.exited()? {
            self.invalidate(Some(key), None);
            return result.and(Err(Error::InvalidHandle));
        }
        self.restoring = None;
        let result = result.and_then(|state| {
            if state.revision != snapshot.revision
                || state.count != snapshot.cursor
                || state.last.as_ref()
                    != snapshot
                        .atoms
                        .get(..snapshot.cursor)
                        .ok_or(Error::Corrupt)?
                        .last()
            {
                return Err(Error::Corrupt);
            }
            Ok(state)
        });
        match result {
            Ok(state) => {
                record.binding = Some(binding);
                if record.interruption == Interruption::Recovery {
                    record.interruption = Interruption::None;
                }
                eprintln!(
                    "stage=recovered session={} revision={}",
                    key.number, state.revision
                );
                Ok(state)
            }
            Err(error) => {
                eprintln!(
                    "stage=recovery_failed session={} error={error:?}",
                    key.number
                );
                if let Err(cleanup) = worker.close_session(binding.session) {
                    eprintln!(
                        "stage=recovery_release session={} error={cleanup:?}",
                        key.number
                    );
                }
                Err(error)
            }
        }
    }

    fn finish_kept(
        &mut self,
        key: SessionKey,
        session: SessionHandle,
    ) -> Result<DocumentState, Error> {
        let result = self.restore_kept(key, session);
        if self
            .worker
            .as_mut()
            .is_none_or(|w| w.exited().is_ok_and(|e| e))
        {
            self.invalidate(Some(key), None);
            return Err(result.err().map_or(Error::InvalidHandle, Into::into));
        }
        self.restoring = None;
        match result {
            Ok((binding, state)) => {
                let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
                record.binding = Some(binding);
                if record.interruption == Interruption::Recovery {
                    record.interruption = Interruption::None;
                }
                eprintln!(
                    "stage=recovered session={} revision={}",
                    key.number, state.revision
                );
                Ok(state)
            }
            Err(error) => {
                eprintln!(
                    "stage=recovery_failed session={} error={error:?}",
                    key.number
                );
                if let Some(worker) = self.worker.as_mut() {
                    release(worker, session);
                }
                Err(error.into())
            }
        }
    }

    pub fn is_isolated(&self, key: SessionKey) -> Result<bool, Error> {
        Ok(self.record(key)?.interruption == Interruption::Isolated)
    }

    pub fn retry(&mut self, key: SessionKey) -> Result<(), Error> {
        self.detect_exit()?;
        let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
        if record.binding.is_some()
            || self.restoring.is_some_and(|r| r.key == key)
            || self.pending.contains(&key)
        {
            return Err(Error::Conflict);
        }
        self.pending
            .try_reserve(1)
            .map_err(|_| Error::ResourceLimit)?;
        record.interruption = Interruption::None;
        self.pending.push_back(key);
        Ok(())
    }

    /// A document with a file closes only when everything is saved. See `discard`.
    pub fn close(&mut self, key: SessionKey) -> Result<Vec<Ticket>, Error> {
        self.detect_exit()?;
        if self.record(key)?.kept.is_some() {
            self.close_kept(key, false)?;
        }
        self.release(key)
    }

    fn release(&mut self, key: SessionKey) -> Result<Vec<Ticket>, Error> {
        let restoring = self.restoring.filter(|r| r.key == key);
        let bound = self.record(key)?.binding.map(|binding| binding.session);
        if let Some(session) = bound.or(restoring.map(|r| r.session)) {
            let worker = self.worker.as_mut().ok_or(Error::InvalidHandle)?;
            worker.close_session(session)?;
        }
        if restoring.is_some() {
            self.restoring = None;
        }
        self.pending.retain(|&session| session != key);
        self.ready.retain(|&session| session != key);
        Ok(self
            .sessions
            .remove(&key)
            .ok_or(Error::InvalidHandle)?
            .cancel())
    }

    pub fn shutdown(mut self) -> Result<(), Error> {
        self.finish_saves();
        if let Some(worker) = self.worker.take() {
            worker.shutdown()?;
        }
        Ok(())
    }
}
