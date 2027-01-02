use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use eoc::FileFormat;
use eoc::desk::{Request, Update};
use eoc::model::tasks::{self, TaskProgress, blocking};

use eoc::Credential;

use crate::codec::{Body, Cause, Fields, decode_cause};
use crate::frames::CLOSE_VIEW;
use crate::launch::{Child, Lifeline};
use crate::ledger::LEDGER_LIMIT;
use crate::link::{Bulk, Link, Next, Owner, TIMEOUT, Transfer, cancel_frame};
use crate::outbox::Bytes;
use crate::playback::PlayCommand;
use crate::process::Refusal;
use crate::resident::Opening;
use crate::resources::ResourceRef;
use crate::wire::{Class, Frame, Lane, MAX_FRAME_BYTES, Op, Status, take};
use crate::{
    Delivery, Error, Failure, FrameInfo, FrameUpdate, Handshake, MAX_RESOURCE_BYTES, PlaybackState,
    Quota, SessionSnapshot, Start, Subject, Surface, launch, typed,
};

const MAX_CREDENTIAL_BYTES: usize = 4096;

/// Waits of `TIMEOUT` that work on a whole document may take, with a sign of life in between.
/// One more than the longest task time, so that the worker reports its own limit first.
const LENGTHY_ROUNDS: usize =
    (Quota::TaskMillis.ceiling() / (TIMEOUT.as_secs() * 1000)) as usize + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionHandle {
    generation: u128,
    token: u128,
}

impl SessionHandle {
    pub(super) fn token(self) -> u128 {
        self.token
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DocumentHandle {
    generation: u128,
    document: u64,
}

impl DocumentHandle {
    /// The number events and snapshots use for this document.
    pub fn number(self) -> u64 {
        self.document
    }
}

/// The number of one write in its session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct WriteNumber {
    generation: u128,
    session: u128,
    number: u64,
    serial: u64,
}

/// One submitted request. It stays valid until it is confirmed or the process ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WriteTicket {
    write: WriteNumber,
    session: SessionHandle,
    document: u64,
    revision: u64,
    /// Holds a request that was too long for its frame.
    shared: Option<ResourceRef>,
}

#[derive(Debug)]
pub enum Outcome {
    /// Accepted and not finished. Before the worker starts it, nothing is done.
    Pending(TaskProgress),
    /// The one result of this request, however often it was sent.
    Finished(Result<Box<Update>, Failure>),
    /// The worker never accepted it, so nothing changed.
    NotReceived,
    /// The process restarted or the result was already confirmed. The write must not be repeated.
    Unknown,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Timings {
    pub launch: Duration,
    pub takeover: Option<Duration>,
    pub replenishment: Option<Duration>,
}

struct Sent {
    serial: u64,
    frame: Frame,
}

/// The host's side of one write numbering.
#[derive(Default)]
struct Writes {
    issued: u64,
    /// Settled numbers above the confirmed prefix.
    settled: BTreeSet<u64>,
    confirmed: u64,
    sent: BTreeMap<u64, Sent>,
    /// Writes a broken link lost before the worker accepted them.
    unreceived: BTreeMap<u64, Frame>,
}

impl Writes {
    fn settle(&mut self, number: u64) -> Option<u64> {
        self.sent.remove(&number);
        self.settled.insert(number);
        let before = self.confirmed;
        while self.settled.remove(&(self.confirmed + 1)) {
            self.confirmed += 1;
        }
        (self.confirmed != before).then_some(self.confirmed)
    }
}

pub struct Worker {
    pub(super) child: Child,
    pub(super) lifeline: Option<Lifeline>,
    /// Numbers the files lent to this process.
    pub(super) lent: u64,
    /// Numbers the requests that were too long for a frame.
    pub(super) messages: u64,
    /// The compute limit the host chose. A new link repeats it.
    slots: Option<NonZeroUsize>,
    link: Owner,
    /// The session whose request an earlier link took down, until a new link works.
    broken_off: Option<u128>,
    alive: bool,
    generation: u128,
    last_query: u64,
    last_serial: u64,
    /// Session 0 numbers the writes of the process itself.
    writes: HashMap<u128, Writes>,
    offer: Handshake,
    handshake: Handshake,
    timings: Timings,
    pub(super) opening: Option<Opening>,
}

/// Waits for the process on an I/O slot. The interface thread is refused before anything is sent.
pub(super) fn background<T, E: From<Error>>(wait: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    blocking(wait).map_err(|error| match error {
        tasks::Error::InterfaceThread => Error::InterfaceThread,
        other => {
            eprintln!("stage=worker_wait error={other:?}");
            Error::InternalError
        }
    })?
}

impl Worker {
    pub fn start(program: &Path, start: Start, offer: Handshake) -> Result<Self, Error> {
        background(|| Self::launch(program, start, offer))
    }

    fn launch(program: &Path, start: Start, offer: Handshake) -> Result<Self, Error> {
        let began = Instant::now();
        let (mut command, channel, key) = launch::prepare(program)?;
        let secret = key.value;
        let link = Owner::open(channel)?;
        let launch = Instant::now();
        let child = command.spawn()?;
        drop(command);
        let mut worker = Self {
            child,
            lifeline: None,
            lent: 0,
            messages: 0,
            slots: None,
            link,
            broken_off: None,
            alive: true,
            generation: 0,
            last_query: 0,
            last_serial: 0,
            writes: HashMap::from([(
                0,
                Writes {
                    issued: 1,
                    confirmed: 1,
                    ..Writes::default()
                },
            )]),
            offer,
            handshake: offer,
            timings: Timings::default(),
            opening: None,
        };

        worker.lifeline = Some(launch::identify(&mut worker.child, key)?);

        let op = match start {
            Start::OnDemand => Op::Start,
            Start::Idle | Start::Replenish => Op::Standby,
            Start::Batch => Op::Batch,
        };
        let (generation, actual) = greet(&worker.link, op, secret, 0, offer)?;
        #[cfg(unix)]
        if let Some(lifeline) = &mut worker.lifeline {
            lifeline.settled();
        }
        if (op == Op::Standby && actual.features & Handshake::TAKEOVER == 0)
            || (op == Op::Batch && actual.features & Handshake::BATCH == 0)
        {
            return Err(Error::Corrupt);
        }
        worker.link.activate(generation, actual.max_in_flight)?;
        worker.generation = generation;
        worker.handshake = actual;
        worker.timings.launch = launch.elapsed();
        if start == Start::Replenish {
            worker.timings.replenishment = Some(began.elapsed());
        }
        Ok(worker)
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub(super) fn generation(&self) -> u128 {
        self.generation
    }

    pub(super) fn link(&self) -> Arc<Link> {
        self.link.share()
    }

    /// The session whose request the lost process was working on, if it was working on one.
    pub(super) fn interrupted(&self) -> Option<u128> {
        let found = self.link.interrupted();
        found
            .unwrap_or_else(|error| {
                eprintln!("stage=interrupted_request error={error:?}");
                None
            })
            .or(self.broken_off)
    }

    pub(super) fn exited(&mut self) -> Result<bool, Error> {
        Ok(self.child.try_wait()?.is_some())
    }

    /// Whether the process is gone, asked after a call that may have `failed` because of that.
    ///
    /// A process that is being ended refuses files and closes its link before it counts as ended.
    /// An answer proves that it lives. Without one `fetch` ends it and waits for its end.
    pub(super) fn lost(&mut self, failed: bool) -> Result<bool, Error> {
        if failed && self.alive && !self.exited()? {
            let mut question = Frame::new(Op::Outcome, 0, self.generation);
            question.payload = Body::default().u64(0).finish();
            if let Err(refusal) = self.read(question, Bulk::None) {
                eprintln!("stage=ask_worker error={:?}", refusal.error);
            }
        }
        self.exited()
    }

    pub fn handshake(&self) -> Handshake {
        self.handshake
    }

    pub fn timings(&self) -> Timings {
        self.timings
    }

    /// Breaks the link and leaves the process and its documents running.
    pub fn disconnect(&mut self) -> Result<(), Error> {
        background(|| self.link.close())
    }

    /// Links to the same process again and settles open writes. Nothing is sent a second time.
    pub fn reconnect(&mut self) -> Result<(), Error> {
        background(|| {
            let result = self.relink();
            if result.is_err() {
                self.link.close()?;
            }
            result
        })
    }

    fn relink(&mut self) -> Result<(), Error> {
        if !self.alive || self.exited()? {
            return Err(Error::InvalidHandle);
        }
        if self.handshake.features & Handshake::RECONNECT == 0 {
            return Err(Error::Unsupported);
        }
        self.link.close()?;
        let lifeline = self.lifeline.as_mut().ok_or(Error::InvalidHandle)?;
        let next = lifeline.reopen(&self.child)?;
        let link = Owner::open(next.channel)?;
        let old = std::mem::replace(&mut self.link, link);
        self.broken_off = old.interrupted()?;
        // Results kept by the worker may follow its greeting at once.
        self.link
            .activate(self.generation, self.handshake.max_in_flight)?;
        for (&session, writes) in &self.writes {
            if session != 0 {
                self.link.open_feed(session, true)?;
            }
            for sent in writes.sent.values() {
                let answer = old.take_answer(sent.frame.lane())?;
                self.link.expect(&sent.frame, answer)?;
            }
        }
        let (generation, agreed) = greet(
            &self.link,
            Op::Resume,
            next.key,
            self.generation,
            self.offer,
        )?;
        #[cfg(unix)]
        drop(next.passed);
        if generation != self.generation || agreed != self.handshake {
            return Err(Error::Corrupt);
        }
        let sessions: Vec<_> = self.writes.keys().copied().collect();
        for session in sessions {
            self.reconcile(session)?;
        }
        self.send_slots()?;
        self.broken_off = None;
        eprintln!("stage=reconnected pid={}", self.pid());
        Ok(())
    }

    fn reconcile(&mut self, session: u128) -> Result<(), Error> {
        let accepted = match self.lookup(session, 0) {
            // The close was applied and only its answer was lost.
            Err(Error::InvalidHandle) if session != 0 => return Ok(()),
            result => result?.0,
        };
        let writes = self.writes.get_mut(&session).ok_or(Error::InternalError)?;
        writes.unreceived.clear();
        for (_, sent) in writes.sent.split_off(&accepted.saturating_add(1)) {
            self.link.take_answer(sent.frame.lane())?;
            writes.unreceived.insert(sent.serial, sent.frame.clone());
        }
        writes.issued = accepted;
        if writes.confirmed != 0 {
            let mut frame = Frame::new(Op::Confirm, writes.confirmed, self.generation);
            frame.session = session;
            self.link.notice(frame)?;
        }
        let open: Vec<_> = writes.sent.values().map(|sent| sent.frame.lane()).collect();
        for lane in open {
            if self.link.answered(lane)? {
                continue;
            }
            match self.lookup(session, lane.request)?.1 {
                Known::Pending(_) => {}
                Known::Finished(reply) => {
                    let sent = &self.writes[&session].sent[&lane.request];
                    self.link.expect(&sent.frame, Some(reply))?;
                }
                Known::Missing | Known::Expired => return Err(Error::Corrupt),
            }
        }
        Ok(())
    }

    /// Asks what became of a write without sending it again.
    fn lookup(&mut self, session: u128, number: u64) -> Result<(u64, Known), Error> {
        let mut frame = Frame::new(Op::Outcome, 0, self.generation);
        frame.session = session;
        frame.payload = Body::default().u64(number).finish();
        let lane = self.query(frame, Bulk::None)?;
        let reply = self.link.wait(lane)?;
        reply.status.check()?;
        let mut fields = Fields(&reply.payload);
        let accepted = fields.u64()?;
        let known = match fields.u64()? {
            0 => Known::Missing,
            1 => Known::Pending(TaskProgress {
                done: fields.u64()?,
                total: fields.option()?,
            }),
            2 => {
                let status = u8::try_from(fields.u64()?).map_err(|_| Error::Corrupt)?;
                let sent = self
                    .writes
                    .get(&session)
                    .and_then(|writes| writes.sent.get(&number))
                    .ok_or(Error::Corrupt)?;
                let mut first = Frame::new(sent.frame.op, number, self.generation);
                first.status = Status::decode(status)?;
                first.document = fields.u64()?;
                first.session =
                    u128::from_le_bytes(take(&mut fields.0).map_err(|_| Error::Corrupt)?);
                first.payload = fields.0.to_vec();
                return Ok((accepted, Known::Finished(first)));
            }
            3 => Known::Expired,
            _ => return Err(Error::Corrupt),
        };
        fields.end()?;
        Ok((accepted, known))
    }

    fn check_alive(&self) -> Result<(), Error> {
        self.alive.then_some(()).ok_or(Error::InvalidHandle)
    }

    /// Replaces a broken link before anything new is sent on it.
    pub(super) fn connected(&mut self, op: Op) -> Result<(), Error> {
        self.check_alive()?;
        let Some(error) = self.link.broken()? else {
            return Ok(());
        };
        background(|| {
            self.reconnect().map_err(|cause| {
                eprintln!("stage=reconnect op={op:?} error={cause:?}");
                self.abandon(op, 0, error)
            })
        })
    }

    /// Sends a query, on a new link if the old one broke after the last check.
    fn request(&mut self, frame: Frame, bulk: Bulk) -> Result<Lane, Error> {
        match self.query(frame.clone(), bulk.clone()) {
            Err(Error::Io(_)) => {
                self.connected(frame.op)?;
                self.query(frame, bulk)
            }
            result => result,
        }
    }

    fn query(&mut self, mut frame: Frame, bulk: Bulk) -> Result<Lane, Error> {
        self.check_alive()?;
        let number = self.last_query.checked_add(1).ok_or(Error::ResourceLimit)?;
        frame.request = number;
        let lane = frame.lane();
        self.link.begin(frame, bulk)?;
        self.last_query = number;
        Ok(lane)
    }

    pub(super) fn issue(&mut self, frame: Frame) -> Result<WriteNumber, Error> {
        match self.enqueue(frame.clone()) {
            // The link broke after the last check. Nothing was queued, so this is no second attempt.
            Err(Error::Io(_)) => {
                self.connected(frame.op)?;
                self.enqueue(frame)
            }
            result => result,
        }
    }

    fn enqueue(&mut self, mut frame: Frame) -> Result<WriteNumber, Error> {
        self.check_alive()?;
        let owner = frame.lane().session;
        let writes = self.writes.get_mut(&owner).ok_or(Error::InvalidHandle)?;
        if writes.issued - writes.confirmed >= LEDGER_LIMIT as u64 {
            return Err(Error::ResourceLimit);
        }
        let number = writes.issued.checked_add(1).ok_or(Error::ResourceLimit)?;
        let serial = self
            .last_serial
            .checked_add(1)
            .ok_or(Error::ResourceLimit)?;
        frame.request = number;
        self.link.begin(frame.clone(), Bulk::None)?;
        writes.issued = number;
        writes.sent.insert(number, Sent { serial, frame });
        self.last_serial = serial;
        Ok(WriteNumber {
            generation: self.generation,
            session: owner,
            number,
            serial,
        })
    }

    fn sent(&self, ticket: WriteNumber) -> Result<&Sent, Error> {
        if ticket.generation != self.generation || !self.alive {
            return Err(Error::CommitUnknown);
        }
        self.writes
            .get(&ticket.session)
            .and_then(|writes| writes.sent.get(&ticket.number))
            .filter(|sent| sent.serial == ticket.serial)
            .ok_or(Error::CommitUnknown)
    }

    pub(super) fn unreceived(&self, ticket: WriteNumber) -> Option<&Frame> {
        if ticket.generation != self.generation {
            return None;
        }
        self.writes
            .get(&ticket.session)?
            .unreceived
            .get(&ticket.serial)
    }

    /// Waits for an answer. Work on whole documents may take long while the worker still replies.
    fn answer(&mut self, op: Op, lane: Lane) -> Result<Frame, Error> {
        for _ in 1..if op.lengthy() { LENGTHY_ROUNDS } else { 1 } {
            match self.link.wait(lane) {
                Err(Error::Timeout) => self.lookup(0, 0)?,
                result => return result,
            };
        }
        self.link.wait(lane)
    }

    /// Waits for the answer of one write. A lost link is replaced once and then asked.
    pub(super) fn collect(&mut self, ticket: WriteNumber) -> Result<Frame, Error> {
        let sent = self.sent(ticket)?;
        let (op, lane) = (sent.frame.op, sent.frame.lane());
        let error = match self.answer(op, lane) {
            Ok(reply) => return self.check_reply(op, lane, reply),
            Err(error) => error,
        };
        if matches!(error, Error::Corrupt) {
            return Err(self.abandon(op, lane.request, error));
        }
        if let Err(cause) = self.reconnect() {
            eprintln!("stage=reconnect op={op:?} error={cause:?}");
            return Err(self.abandon(op, lane.request, error));
        }
        if self.unreceived(ticket).is_some() {
            return Err(error);
        }
        match self.answer(op, lane) {
            Ok(reply) => self.check_reply(op, lane, reply),
            Err(error) => Err(self.abandon(op, lane.request, error)),
        }
    }

    /// Ends a process whose answers can no longer be trusted.
    pub(super) fn abandon(&mut self, op: Op, request: u64, error: Error) -> Error {
        if let Err(cleanup) = self.terminate() {
            eprintln!("stage=reap error={cleanup:?}");
        }
        eprintln!("stage=exchange op={op:?} request={request} error={error:?}");
        let changes_document = op.class() == Class::Session
            && !matches!(op, Op::CreateDocument | Op::CloseDocument | Op::SetLimits);
        if changes_document {
            Error::CommitUnknown
        } else {
            error
        }
    }

    fn check_reply(&mut self, op: Op, lane: Lane, reply: Frame) -> Result<Frame, Error> {
        let ok = reply.status == Status::Success;
        let creates = ok
            && matches!(
                op,
                Op::CreateDocument | Op::OpenResource | Op::OpenFile | Op::Rebuild
            );
        let valid = reply.op == op
            && reply.status != Status::VersionMismatch
            && if op.class() == Class::Process {
                (reply.session != 0) == (ok && op == Op::OpenSession) && reply.document == 0
            } else {
                reply.session == lane.session
                    && (reply.document != 0) == (creates || op.needs_document())
            };
        if !valid {
            return Err(self.abandon(op, lane.request, Error::Corrupt));
        }
        Ok(reply)
    }

    pub(super) fn write(&mut self, frame: Frame) -> Result<Frame, Refusal> {
        background(|| {
            self.connected(frame.op)?;
            let ticket = self.issue(frame)?;
            let reply = self.collect(ticket)?;
            self.settle(ticket)?;
            refuse(reply)
        })
    }

    pub(super) fn read(&mut self, frame: Frame, bulk: Bulk) -> Result<Frame, Refusal> {
        background(|| self.fetch(frame, bulk))
    }

    fn fetch(&mut self, frame: Frame, bulk: Bulk) -> Result<Frame, Refusal> {
        let op = frame.op;
        self.connected(op)?;
        let lane = self.request(frame, bulk)?;
        match self.answer(op, lane) {
            Ok(reply) => refuse(self.check_reply(op, lane, reply)?),
            Err(error) => {
                let broken = matches!(error, Error::Corrupt) || self.reconnect().is_err();
                Err(if broken {
                    self.abandon(op, lane.request, error)
                } else {
                    error
                }
                .into())
            }
        }
    }

    pub(super) fn settle(&mut self, ticket: WriteNumber) -> Result<(), Error> {
        let writes = self
            .writes
            .get_mut(&ticket.session)
            .ok_or(Error::InvalidHandle)?;
        if let Some(prefix) = writes.settle(ticket.number) {
            let mut frame = Frame::new(Op::Confirm, prefix, self.generation);
            frame.session = ticket.session;
            // The next link repeats a confirmation that was lost.
            if let Err(error) = self.link.notice(frame) {
                eprintln!("stage=confirm request={prefix} error={error:?}");
            }
        }
        Ok(())
    }

    pub(super) fn frame(&self, op: Op, session: u128, document: u64, payload: Vec<u8>) -> Frame {
        let mut frame = Frame::new(op, 0, self.generation);
        frame.session = session;
        frame.document = document;
        frame.payload = payload;
        frame
    }

    pub fn takeover(&mut self) -> Result<(), Error> {
        let began = Instant::now();
        let frame = self.frame(Op::Takeover, 0, 0, Vec::new());
        self.write(frame).map_err(|refusal| refusal.error)?;
        self.timings.takeover = Some(began.elapsed());
        Ok(())
    }

    pub fn open_session(&mut self) -> Result<SessionHandle, Error> {
        let frame = self.frame(Op::OpenSession, 0, 0, Vec::new());
        let token = self.write(frame).map_err(|refusal| refusal.error)?.session;
        self.writes.insert(token, Writes::default());
        self.link.open_feed(token, false)?;
        Ok(SessionHandle {
            generation: self.generation,
            token,
        })
    }

    pub(super) fn authorize(&self, session: SessionHandle) -> Result<u128, Error> {
        self.check_alive()?;
        if session.generation != self.generation
            || session.token == 0
            || !self.writes.contains_key(&session.token)
        {
            return Err(Error::InvalidHandle);
        }
        Ok(session.token)
    }

    pub(super) fn created(&self, reply: &Frame) -> DocumentHandle {
        DocumentHandle {
            generation: self.generation,
            document: reply.document,
        }
    }

    pub(super) fn target(
        &self,
        session: SessionHandle,
        document: DocumentHandle,
    ) -> Result<(u128, u64), Error> {
        if document.generation != self.generation || document.document == 0 {
            return Err(Error::InvalidHandle);
        }
        Ok((self.authorize(session)?, document.document))
    }

    /// Starts an empty document that can be saved in this format.
    pub fn create_document(
        &mut self,
        session: SessionHandle,
        format: FileFormat,
    ) -> Result<DocumentHandle, Failure> {
        let payload = typed::encode(&format);
        let frame = self.frame(Op::CreateDocument, self.authorize(session)?, 0, payload);
        let reply = self
            .write(frame)
            .map_err(|refusal| locate(refusal, None, None))?;
        Ok(self.created(&reply))
    }

    /// Sends a request without waiting. The requests of a session run in this order.
    pub fn submit(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        request: &Request,
    ) -> Result<WriteTicket, Failure> {
        let (token, number) = self.target(session, document)?;
        let (payload, shared) = self.message(session, typed::encode_cleared(request))?;
        let frame = self.frame(Op::Apply, token, number, payload);
        let sent = self.connected(frame.op).and_then(|()| self.issue(frame));
        match sent {
            Ok(write) => Ok(WriteTicket {
                write,
                session,
                document: number,
                revision: request.basis.revision,
                shared,
            }),
            Err(error) => {
                self.drop_message(session, shared);
                Err(error.into())
            }
        }
    }

    fn updated(&mut self, ticket: &WriteTicket, reply: Frame) -> Result<Update, Failure> {
        let subject = (Some(ticket.document), Some(ticket.revision));
        let reply = refuse(reply).map_err(|refusal| locate(refusal, subject.0, subject.1))?;
        typed::decode(&reply.payload)
            .map_err(|error| self.abandon(Op::Apply, reply.request, error).into())
    }

    /// Waits for a submitted request. Its result stays available until it is confirmed.
    pub fn wait(&mut self, ticket: &WriteTicket) -> Result<Update, Failure> {
        let write = ticket.write;
        let reply = if self.unreceived(write).is_some() {
            Err(Error::Io(std::io::ErrorKind::ConnectionReset.into()))
        } else {
            self.sent(write)
                .map(|sent| sent.frame.clone())
                .and_then(|request| {
                    let reply = background(|| self.collect(write))?;
                    self.link.expect(&request, Some(reply.clone()))?;
                    Ok(reply)
                })
        };
        let subject = (Some(ticket.document), Some(ticket.revision));
        let reply = reply.map_err(|error| locate(error.into(), subject.0, subject.1))?;
        self.updated(ticket, reply)
    }

    /// Reports what the worker knows about a request. It never runs the request.
    pub fn outcome(&mut self, ticket: &WriteTicket) -> Result<Outcome, Error> {
        match background(|| self.ask_outcome(ticket.write))? {
            Known::Pending(progress) => Ok(Outcome::Pending(progress)),
            Known::Missing => Ok(Outcome::NotReceived),
            Known::Expired => Ok(Outcome::Unknown),
            Known::Finished(reply) => {
                Ok(Outcome::Finished(self.updated(ticket, reply).map(Box::new)))
            }
        }
    }

    fn ask_outcome(&mut self, write: WriteNumber) -> Result<Known, Error> {
        loop {
            if self.unreceived(write).is_some() {
                return Ok(Known::Missing);
            }
            if self.sent(write).is_err() || self.connected(Op::Outcome).is_err() {
                return Ok(Known::Expired);
            }
            if self.unreceived(write).is_some() {
                return Ok(Known::Missing);
            }
            match self.lookup(write.session, write.number) {
                Ok((_, known)) => return Ok(known),
                // The link broke during the question, so it is asked again on the next one.
                Err(Error::Io(_)) => {}
                Err(error) => return Err(error),
            }
        }
    }

    /// Sends the same request again. Only one the worker never accepted gets a new number.
    pub fn resend(&mut self, ticket: &mut WriteTicket) -> Result<(), Error> {
        let write = ticket.write;
        self.connected(Op::Outcome)?;
        if let Some(frame) = self.unreceived(write).cloned() {
            ticket.write = self.issue(frame)?;
            if let Some(writes) = self.writes.get_mut(&write.session) {
                writes.unreceived.remove(&write.serial);
            }
            return Ok(());
        }
        let frame = self.sent(write)?.frame.clone();
        self.link.take_answer(frame.lane())?;
        self.link.begin(frame, Bulk::None)
    }

    /// Asks the worker to drop or stop a request. Waiting tells how it ended.
    pub fn cancel(&mut self, ticket: &WriteTicket) -> Result<(), Error> {
        let lane = self.sent(ticket.write)?.frame.lane();
        self.link.notice(cancel_frame(self.generation, lane))
    }

    /// Lets the worker forget the result. The ticket expires and cannot be sent again.
    pub fn confirm(&mut self, ticket: &WriteTicket) -> Result<(), Error> {
        let lane = self.sent(ticket.write)?.frame.lane();
        if !self.link.answered(lane)? {
            return Err(Error::Conflict);
        }
        self.link.take_answer(lane)?;
        self.settle(ticket.write)?;
        self.drop_message(ticket.session, ticket.shared.clone());
        Ok(())
    }

    pub fn close_document(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
    ) -> Result<(), Error> {
        let (token, number) = self.target(session, document)?;
        let frame = self.frame(Op::CloseDocument, token, number, Vec::new());
        self.write(frame).map_err(|refusal| refusal.error)?;
        Ok(())
    }

    pub fn close_session(&mut self, session: SessionHandle) -> Result<(), Error> {
        let token = self.authorize(session)?;
        let frame = self.frame(Op::CloseSession, token, 0, Vec::new());
        self.write(frame).map_err(|refusal| refusal.error)?;
        self.writes.remove(&token);
        self.link.close_session(token)
    }

    /// Gives a session read-only bytes. A number and generation it already holds is not sent.
    pub fn share(
        &mut self,
        session: SessionHandle,
        id: u64,
        generation: u64,
        data: &Arc<Vec<u8>>,
    ) -> Result<ResourceRef, Error> {
        self.upload(session, id, generation, Arc::clone(data) as Bytes)
    }

    pub(super) fn upload(
        &mut self,
        session: SessionHandle,
        id: u64,
        generation: u64,
        data: Bytes,
    ) -> Result<ResourceRef, Error> {
        let token = self.authorize(session)?;
        let size = (*data).as_ref().len();
        if size > MAX_RESOURCE_BYTES {
            return Err(Error::ResourceLimit);
        }
        let size = size as u64;
        let payload = Body::default().u64(id).u64(generation).u64(size).finish();
        let frame = self.frame(Op::Share, token, 0, payload);
        background(|| {
            self.connected(Op::Share)?;
            let lane = self.request(frame, Bulk::Upload(data))?;
            let reply = self.link.wait(lane);
            self.link.end_upload(lane)?;
            self.check_reply(Op::Share, lane, reply?)?.status.check()
        })?;
        Ok(ResourceRef {
            id,
            generation,
            range: 0..size,
        })
    }

    /// Limits the threads that compute at the same time in this process, also for running work.
    /// It starts with the available processors.
    pub fn set_compute_limit(&mut self, limit: NonZeroUsize) -> Result<(), Error> {
        self.slots = Some(limit);
        self.connected(Op::SetSlots)?;
        self.send_slots()
    }

    fn send_slots(&mut self) -> Result<(), Error> {
        let Some(limit) = self.slots else {
            return Ok(());
        };
        let payload = Body::default().u64(limit.get() as u64).finish();
        self.link.notice(self.frame(Op::SetSlots, 0, 0, payload))
    }

    /// Lets the worker drop shared bytes. Documents that already use them keep their copy.
    pub fn withdraw(
        &mut self,
        session: SessionHandle,
        id: u64,
        generation: u64,
    ) -> Result<(), Error> {
        let payload = Body::default().u64(id).u64(generation).finish();
        let frame = self.frame(Op::Withdraw, self.authorize(session)?, 0, payload);
        self.connected(Op::Withdraw)?;
        self.link.notice(frame)
    }

    pub fn open_document(
        &mut self,
        session: SessionHandle,
        source: &ResourceRef,
    ) -> Result<DocumentHandle, Failure> {
        self.open_shared(session, source, None)
    }

    /// As `open_document`, for an encrypted package.
    pub fn open_protected_document(
        &mut self,
        session: SessionHandle,
        source: &ResourceRef,
        credential: &Credential,
    ) -> Result<DocumentHandle, Failure> {
        self.open_shared(session, source, Some(credential))
    }

    pub(super) fn open_shared(
        &mut self,
        session: SessionHandle,
        source: &ResourceRef,
        credential: Option<&Credential>,
    ) -> Result<DocumentHandle, Failure> {
        let payload = source.encode(Body::default());
        let payload = with_credential(payload, credential)?;
        let frame = self.frame(Op::OpenResource, self.authorize(session)?, 0, payload);
        let reply = self
            .write(frame)
            .map_err(|refusal| locate(refusal, None, None))?;
        Ok(self.created(&reply))
    }

    pub fn attach_font(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        font: &ResourceRef,
    ) -> Result<(), Failure> {
        let (token, number) = self.target(session, document)?;
        let payload = font.encode(Body::default()).finish();
        let frame = self.frame(Op::AttachFont, token, number, payload);
        self.write(frame)
            .map_err(|refusal| locate(refusal, Some(number), None))?;
        Ok(())
    }

    /// Asks for a picture of an attached view, as its commands left it. `surface` says which
    /// picture the host already has.
    pub fn paint(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        view: u64,
        revision: u64,
        surface: &Surface,
    ) -> Result<FrameUpdate, Failure> {
        if self.handshake.pixel_formats & Handshake::RGBA8 == 0 {
            return Err(Error::Unsupported.into());
        }
        let target = self.target(session, document)?;
        let base = surface.base(&self.link, view);
        let payload = Body::default()
            .u64(view)
            .u64(revision)
            .option(base)
            .finish();
        self.picture(target, (view, revision), payload, base)
    }

    fn picture(
        &mut self,
        (token, number): (u128, u64),
        (view, revision): (u64, u64),
        payload: Vec<u8>,
        base: Option<u64>,
    ) -> Result<FrameUpdate, Failure> {
        let frame = self.frame(Op::Render, token, number, payload);
        let reply = self
            .read(frame, Bulk::Download)
            .map_err(|refusal| locate(refusal, Some(number), Some(revision)))?;
        let info = FrameInfo::decode(&reply.payload)
            .map_err(|error| self.abandon(Op::Render, reply.request, error))?;
        if info.view != view
            || info.revision != revision
            || info.base.is_some() && info.base != base
        {
            return Err(self
                .abandon(Op::Render, reply.request, Error::Corrupt)
                .into());
        }
        Ok(FrameUpdate::new(
            self.link.share(),
            self.generation,
            (token, number, reply.request),
            info,
        )?)
    }

    /// Brings a surface up to date, asking for the whole view when its base is gone.
    pub fn refresh(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        (view, revision): (u64, u64),
        surface: &mut Surface,
    ) -> Result<(), Failure> {
        let update = self.paint(session, document, view, revision, surface)?;
        surface.apply(update)
    }

    /// Frees a view with every picture the worker keeps for it.
    pub fn close_view(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        view: u64,
    ) -> Result<(), Error> {
        let (token, number) = self.target(session, document)?;
        self.connected(Op::Release)?;
        let payload = Body::default().u64(view).u64(CLOSE_VIEW).finish();
        self.link
            .notice(self.frame(Op::Release, token, number, payload))
    }

    pub(super) fn download(
        &mut self,
        op: Op,
        (token, number): (u128, u64),
        payload: Vec<u8>,
        revision: Option<u64>,
    ) -> Result<(Transfer, Frame), Failure> {
        let tag = Fields(&payload).u64()?;
        let expected = if op == Op::Media {
            Fields(&payload[8..]).u64()?
        } else {
            tag
        };
        let frame = self.frame(op, token, number, payload);
        let reply = self
            .read(frame, Bulk::Download)
            .map_err(|refusal| locate(refusal, Some(number), revision))?;
        let mut fields = Fields(&reply.payload);
        let total = match (fields.u64()?, fields.u64()?) {
            (same, total) if same == expected => total,
            _ => return Err(self.abandon(op, reply.request, Error::Corrupt).into()),
        };
        let transfer = Transfer::new(
            self.link.share(),
            self.generation,
            (token, reply.request),
            total,
        )?;
        Ok((transfer, reply))
    }

    /// Writes the document in its own format at exactly this revision.
    pub fn export(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        revision: u64,
    ) -> Result<Transfer, Failure> {
        let target = self.target(session, document)?;
        let payload = Body::default().u64(revision).finish();
        let (transfer, _) = self.download(Op::Export, target, payload, Some(revision))?;
        Ok(transfer)
    }

    /// Fetches the bytes of a media instance while its playback generation is current.
    pub fn media(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        instance: u64,
        generation: u64,
    ) -> Result<Transfer, Failure> {
        let target = self.target(session, document)?;
        let payload = Body::default().u64(instance).u64(generation).finish();
        let (transfer, _) = self.download(Op::Media, target, payload, None)?;
        Ok(transfer)
    }

    /// Runs one playback step at most once and returns the state after it.
    pub fn play(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        revision: u64,
        now_ms: u64,
        command: PlayCommand,
    ) -> Result<PlaybackState, Failure> {
        let (token, number) = self.target(session, document)?;
        let payload = command
            .encode(Body::default().u64(now_ms).u64(revision))
            .finish();
        let reply = self
            .write(self.frame(Op::Play, token, number, payload))
            .map_err(|refusal| locate(refusal, Some(number), Some(revision)))?;
        let mut fields = Fields(&reply.payload);
        PlaybackState::decode(&mut fields)
            .and_then(|state| fields.end().map(|()| state))
            .map_err(|error| self.abandon(Op::Play, reply.request, error).into())
    }

    /// Returns the next event of a session, or its full state after events were lost.
    pub fn next_event(
        &mut self,
        session: SessionHandle,
        timeout: Duration,
    ) -> Result<Option<Delivery>, Error> {
        if self.handshake.features & Handshake::EVENTS == 0 {
            return Err(Error::Unsupported);
        }
        let token = self.authorize(session)?;
        Ok(match background(|| self.link.next_event(token, timeout))? {
            Next::Nothing => None,
            Next::Disconnected => Some(Delivery::Disconnected),
            Next::Event(sequence, event) => Some(Delivery::Event { sequence, event }),
            Next::Lost => {
                let frame = self.frame(Op::Sync, token, 0, Vec::new());
                let reply = self
                    .read(frame, Bulk::None)
                    .map_err(|refusal| refusal.error)?;
                let snapshot = SessionSnapshot::decode(&reply.payload)
                    .map_err(|error| self.abandon(Op::Sync, reply.request, error))?;
                Some(Delivery::Snapshot(snapshot))
            }
        })
    }

    pub(super) fn terminate(&mut self) -> Result<(), Error> {
        self.alive = false;
        let exited = self.child.try_wait()?;
        if exited.is_none() {
            match self.child.kill() {
                // Windows refuses this while the process is being ended already.
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    eprintln!("stage=end_worker os={:?}", error.raw_os_error());
                }
                result => result?,
            }
            self.child.wait()?;
        }
        self.link.close()?;
        if let Some(status) = exited {
            eprintln!("stage=worker_exit pid={} status={status}", self.pid());
        }
        Ok(())
    }

    pub fn shutdown(mut self) -> Result<(), Error> {
        background(|| self.stop())
    }

    fn stop(&mut self) -> Result<(), Error> {
        let frame = self.frame(Op::Shutdown, 0, 0, Vec::new());
        self.write(frame).map_err(|refusal| refusal.error)?;
        let began = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.alive = false;
                self.link.close()?;
                return if status.success() {
                    Ok(())
                } else {
                    Err(Error::Exit(status.code()))
                };
            }
            if began.elapsed() >= TIMEOUT {
                return Err(Error::Timeout);
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

enum Known {
    Missing,
    Pending(TaskProgress),
    Finished(Frame),
    Expired,
}

/// The answer to a download request that another thread waits for.
pub(super) struct Awaited {
    link: Arc<Link>,
    generation: u128,
    op: Op,
    lane: Lane,
    document: u64,
    revision: u64,
}

impl Worker {
    /// Sends a download request and returns at once.
    pub(super) fn request_download(
        &mut self,
        op: Op,
        (token, document): (u128, u64),
        payload: Vec<u8>,
        revision: u64,
    ) -> Result<Awaited, Error> {
        self.connected(op)?;
        let frame = self.frame(op, token, document, payload);
        let lane = self.query(frame, Bulk::Download)?;
        Ok(Awaited {
            link: self.link.share(),
            generation: self.generation,
            op,
            lane,
            document,
            revision,
        })
    }
}

impl Awaited {
    pub(super) fn read(self) -> Result<Vec<u8>, Failure> {
        background(|| {
            let mut rounds = LENGTHY_ROUNDS;
            let reply = loop {
                rounds -= 1;
                match self.link.wait(self.lane) {
                    Err(Error::Timeout) if rounds > 0 => {}
                    reply => break reply?,
                }
            };
            if (reply.op, reply.session, reply.document)
                != (self.op, self.lane.session, self.document)
            {
                return Err(Error::Corrupt.into());
            }
            let reply = refuse(reply)
                .map_err(|refusal| locate(refusal, Some(self.document), Some(self.revision)))?;
            let mut fields = Fields(&reply.payload);
            if fields.u64()? != self.revision {
                return Err(Error::Corrupt.into());
            }
            let key = (self.lane.session, self.lane.request);
            let transfer = Transfer::new(self.link, self.generation, key, fields.u64()?)?;
            Ok(transfer.read_to_end()?)
        })
    }
}

/// A credential is the rest of the body it is sent in.
pub(super) fn with_credential(
    body: Body,
    credential: Option<&Credential>,
) -> Result<Vec<u8>, Error> {
    let given = credential.map_or(&[][..], Credential::as_bytes);
    if given.len() > MAX_CREDENTIAL_BYTES {
        return Err(Error::InvalidPassword);
    }
    let body = body.finish();
    // Room for the number of a lent file, since growing would leave a copy of the credential behind.
    let mut payload = Vec::with_capacity(body.len() + given.len() + 8);
    payload.extend_from_slice(&body);
    payload.extend_from_slice(given);
    Ok(payload)
}

pub(super) fn refuse(reply: Frame) -> Result<Frame, Refusal> {
    match reply.status.check() {
        Ok(()) => Ok(reply),
        Err(error) => {
            let Cause {
                place,
                quota,
                step,
                loss,
            } = if reply.op.locates() {
                decode_cause(&reply)?
            } else {
                Cause::default()
            };
            Err(Refusal {
                error,
                place,
                quota: quota.map(Box::new),
                step: step
                    .map(u32::try_from)
                    .transpose()
                    .map_err(|_| Error::Corrupt)?,
                loss,
            })
        }
    }
}

pub(super) fn locate(refusal: Refusal, document: Option<u64>, revision: Option<u64>) -> Failure {
    let subject = Subject {
        document,
        revision,
        place: refusal.place,
        step: refusal.step.map(u64::from),
        loss: refusal.loss,
    };
    Failure {
        quota: refusal.quota.map(|quota| *quota),
        ..refusal.error.at(subject)
    }
}

fn greet(
    link: &Link,
    op: Op,
    key: u128,
    generation: u128,
    offer: Handshake,
) -> Result<(u128, Handshake), Error> {
    let mut first = Frame::new(op, 1, generation);
    first.session = key;
    first.hello = Some(offer);
    let ready = link.greet(first)?;
    let actual = ready.hello.ok_or(Error::Corrupt)?;
    if ready.op != op || ready.request != 1 || ready.session != 0 || ready.document != 0 {
        return Err(Error::Corrupt);
    }
    if ready.status != Status::Success && ready.generation != 0 {
        return Err(Error::Corrupt);
    }
    if ready.status == Status::VersionMismatch {
        return Err(Error::VersionMismatch {
            expected: offer,
            actual,
        });
    }
    ready.status.check()?;
    if ready.generation == 0
        || crate::local_handshake().negotiate(offer) != Ok(actual)
        || actual.max_message_bytes < MAX_FRAME_BYTES as u32
    {
        return Err(Error::Corrupt);
    }
    Ok((ready.generation, actual))
}

impl Drop for Worker {
    fn drop(&mut self) {
        if self.alive
            && let Err(error) = self.terminate()
        {
            eprintln!("stage=reap error={error:?}");
        }
    }
}
