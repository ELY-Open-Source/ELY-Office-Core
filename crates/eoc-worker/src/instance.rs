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
    DocumentApp, DocumentHandle, Error, IdlePool, IdleStart, SessionHandle, Worker, local_handshake,
};

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionKey {
    instance: u128,
    number: u64,
}

impl SessionKey {
    pub fn number(self) -> u64 {
        self.number
    }
}

/// A document that its worker took down with it.
#[derive(Debug)]
pub struct Affected {
    pub session: SessionKey,
    /// The last revision the worker confirmed.
    pub revision: u64,
    /// The worker was lost during an edit of this document, which may or may not have run.
    pub unknown: bool,
    pub isolated: bool,
    /// Where the persistent recovery points of this document are.
    pub recovery: BranchId,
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

/// The session a lost document is being reopened in.
#[derive(Clone, Copy)]
struct Restoring {
    key: SessionKey,
    session: SessionHandle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Interruption {
    #[default]
    None,
    Request,
    Recovery,
    Isolated,
}

struct Record {
    binding: Option<Binding>,
    /// The last revision the worker confirmed.
    revision: u64,
    interruption: Interruption,
    kept: Box<Kept>,
}

/// The documents of one application, which share a worker and outlive it.
pub struct Instance<'a> {
    pool: &'a IdlePool,
    app: DocumentApp,
    worker: Option<Worker>,
    identity: u128,
    opened: u64,
    sessions: BTreeMap<SessionKey, Record>,
    pending: VecDeque<SessionKey>,
    restoring: Option<Restoring>,
    affected: Vec<Affected>,
    events: Vec<(SessionKey, KeptEvent)>,
    custody: Custody,
    slots: Option<NonZeroUsize>,
    /// The branches found after the last loss, which every document compares itself with.
    listed: Option<Vec<Listed>>,
}

impl<'a> Instance<'a> {
    /// Starts an instance that keeps the files and recovery points of its documents.
    pub fn start(pool: &'a IdlePool, app: DocumentApp, custody: Custody) -> Result<Self, Error> {
        let worker = pool.open(app, local_handshake())?;
        Ok(Self {
            pool,
            app,
            identity: worker.generation(),
            worker: Some(worker),
            opened: 0,
            sessions: BTreeMap::new(),
            pending: VecDeque::new(),
            restoring: None,
            affected: Vec::new(),
            events: Vec::new(),
            custody,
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

    fn record(&self, key: SessionKey) -> Result<&Record, Error> {
        self.sessions.get(&key).ok_or(Error::InvalidHandle)
    }

    /// The last revision of a document that its worker confirmed.
    pub fn revision(&self, key: SessionKey) -> Result<u64, Error> {
        Ok(self.record(key)?.revision)
    }

    /// Whether a worker holds the document now.
    pub fn is_open(&mut self, key: SessionKey) -> Result<bool, Error> {
        self.detect_exit()?;
        Ok(self.record(key)?.binding.is_some())
    }

    fn detect_exit(&mut self) -> Result<(), Error> {
        if let Some(worker) = &mut self.worker
            && worker.exited()?
        {
            self.invalidate(self.restoring.map(|r| r.key), false);
        }
        Ok(())
    }

    /// The document whose own request was running when the process ended.
    ///
    /// Something else may have ended the process, and then no document is at fault.
    fn culprit(&self, worker: &Worker) -> Option<SessionKey> {
        let session = worker.interrupted()?;
        let restoring = self.restoring.filter(|r| r.session.token() == session);
        restoring.map(|r| r.key).or_else(|| {
            let bound = |record: &Record| record.binding.map(|binding| binding.session.token());
            let mut sessions = self.sessions.iter();
            sessions
                .find(|(_, record)| bound(record) == Some(session))
                .map(|(&key, _)| key)
        })
    }

    /// Notes the loss of the worker. `unknown` says that it was lost during an edit of `cause`.
    fn invalidate(&mut self, cause: Option<SessionKey>, unknown: bool) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        let culprit = self.culprit(&worker);
        let restoring = self.restoring.take().map(|r| r.key);
        self.listed = None;
        let start = self.affected.len();
        for (&key, record) in &mut self.sessions {
            if record.binding.take().is_none() && Some(key) != restoring {
                continue;
            }
            if Some(key) == culprit {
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
                revision: record.revision,
                unknown: unknown && Some(key) == cause,
                isolated: record.interruption == Interruption::Isolated,
                recovery: record.kept.branch(),
            });
        }
        if let Some(key) = culprit
            && self.sessions[&key].interruption != Interruption::Isolated
        {
            self.pending.push_back(key);
        }
        eprintln!(
            "stage=instance_exit pid={} affected={} pending={} request={:?} running={:?}",
            worker.pid(),
            self.affected.len() - start,
            self.pending.len(),
            cause.map(|key| key.number),
            culprit.map(|key| key.number)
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
            let record = self.sessions.get(key);
            !record.is_some_and(|record| record.kept.awaits_result())
        });
        let index = next.ok_or(Error::Conflict)?;
        let key = self.pending[index];
        let started = self.ensure_worker()?.open_session();
        let session = started.inspect_err(|error| {
            eprintln!(
                "stage=recovery_start session={} error={error:?}",
                key.number
            );
        })?;
        self.pending.remove(index);
        self.restoring = Some(Restoring { key, session });
        Ok(Some(key))
    }

    /// Reopens the document that `begin_recovery` named and returns its revision.
    pub fn finish_recovery(&mut self) -> Result<u64, Error> {
        self.detect_exit()?;
        let Restoring { key, session } = self.restoring.ok_or(Error::InvalidHandle)?;
        let result = self.restore_kept(key, session);
        if self
            .worker
            .as_mut()
            .is_none_or(|w| w.lost(result.is_err()).is_ok_and(|lost| lost))
        {
            self.invalidate(Some(key), false);
            return Err(result.err().map_or(Error::InvalidHandle, Into::into));
        }
        self.restoring = None;
        match result {
            Ok(binding) => {
                let record = self.sessions.get_mut(&key).ok_or(Error::InvalidHandle)?;
                record.binding = Some(binding);
                if record.interruption == Interruption::Recovery {
                    record.interruption = Interruption::None;
                }
                eprintln!(
                    "stage=recovered session={} revision={}",
                    key.number, record.revision
                );
                Ok(record.revision)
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

    /// Closes a document whose work is saved. See `discard`.
    pub fn close(&mut self, key: SessionKey) -> Result<(), KeepError> {
        self.detect_exit()?;
        self.close_kept(key, false)?;
        Ok(self.release(key)?)
    }

    fn release(&mut self, key: SessionKey) -> Result<(), Error> {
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
        self.sessions.remove(&key);
        Ok(())
    }

    pub fn shutdown(mut self) -> Result<(), Error> {
        self.finish_saves();
        if let Some(worker) = self.worker.take() {
            worker.shutdown()?;
        }
        Ok(())
    }
}
