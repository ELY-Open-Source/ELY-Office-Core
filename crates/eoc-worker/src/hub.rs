use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};

use eoc::model::memory::{self, Category, Charge, Priority};
use eoc::model::quota::{COMMIT_RESERVE, Quota};
use eoc::model::tasks::{self, Scheduler, TaskProgress, Watch};
use zeroize::Zeroize;

use crate::block::Block;
use crate::codec::{Body, Fields};
use crate::ledger::{Admission, Ledger, Lookup};
use crate::outbox::{Outbox, SESSION_STREAMS, STREAM_WINDOW, StreamKey, credit, credit_frame};
use crate::process::{Output, Refusal};
use crate::resources::Resources;
use crate::wire::{Class, Frame, Lane, Op, Status};
use crate::{Error, Handshake, REQUEST_WINDOW};

pub(super) enum Job {
    Run {
        request: Arc<Frame>,
        link: u64,
        watch: Arc<Watch>,
    },
    Release {
        frame: Frame,
        view: u64,
        picture: u64,
    },
    LinkLost,
}

/// Why the worker stops without a request that asks for it.
pub(super) enum End {
    /// The first greeting was refused and answered.
    Refused(Status),
    Failed(Error),
}

impl From<Error> for End {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

struct Upload {
    id: u64,
    generation: u64,
    size: usize,
    data: Block,
    credit: u64,
}

/// A large message travels like this, and it may hold a key.
impl Drop for Upload {
    fn drop(&mut self) {
        self.data.wipe();
    }
}

struct State {
    generation: u128,
    agreed: Option<Handshake>,
    greeting: Option<Op>,
    outbox: Outbox,
    linked: bool,
    writing: bool,
    /// Counts links. Answers to reads are dropped when their link is gone.
    link: u64,
    jobs: VecDeque<Job>,
    /// The request that is being worked on.
    running: Option<(Lane, Arc<Watch>)>,
    /// The requests in `jobs`, which are bounded by the window.
    queued: Charge,
    owed: BTreeSet<Lane>,
    last_query: u64,
    ledgers: HashMap<u128, Ledger>,
    uploads: BTreeMap<StreamKey, Upload>,
    end: Option<End>,
}

/// Shared by the receiving, sending and executing threads of the worker.
pub(super) struct Hub {
    state: Mutex<State>,
    work: Condvar,
    output: Condvar,
    pub resources: Arc<Mutex<Resources>>,
    /// Every document, picture and queue of this process is charged here.
    pub memory: memory::Ledger,
    /// Every request and the threads it starts run within this limit.
    pub scheduler: Scheduler,
}

/// The memory quota applies to ordinary work. Accepted writes may also use the reserve.
fn memory_limits() -> memory::Limits {
    let ordinary = Quota::MemoryBytes.platform_default();
    memory::Limits {
        process: ordinary + COMMIT_RESERVE,
        reserved: COMMIT_RESERVE,
        high: ordinary,
        low: ordinary,
        ..memory::Limits::default()
    }
}

fn answer(request: &Frame, status: Status) -> Frame {
    let mut reply = Frame::new(request.op, request.request, request.generation);
    reply.status = status;
    if request.op.class() != Class::Process {
        reply.session = request.session;
        reply.document = request.document;
    }
    reply
}

impl State {
    fn reply(&mut self, frame: Frame) {
        if self.linked {
            self.outbox.reply(frame);
        }
    }

    fn enqueue(&mut self, request: Arc<Frame>) -> Result<(), Error> {
        let bytes = self.queued.bytes() + request.size() as u64;
        if bytes > REQUEST_WINDOW {
            return Err(Error::ResourceLimit);
        }
        self.jobs.try_reserve(1).map_err(|_| Error::ResourceLimit)?;
        self.queued.adjust(bytes);
        self.jobs.push_back(Job::Run {
            request,
            link: self.link,
            watch: Arc::default(),
        });
        Ok(())
    }

    fn write(&mut self, frame: Frame) -> Result<(), Error> {
        let owner = frame.lane().session;
        let mut refused = answer(&frame, Status::InvalidHandle);
        let Some(ledger) = self.ledgers.get_mut(&owner) else {
            self.reply(refused);
            return Ok(());
        };
        match ledger.admit(frame) {
            Admission::New(request) => {
                let queued = self.enqueue(request);
                if queued.is_err()
                    && let Some(ledger) = self.ledgers.get_mut(&owner)
                {
                    ledger.withdraw_last();
                }
                queued?;
            }
            Admission::Pending => {}
            Admission::Settled(reply) => self.reply(reply),
            Admission::Refused(status) => {
                refused.status = status;
                self.reply(refused);
            }
        }
        Ok(())
    }

    fn outcome(&self, frame: &Frame) -> Result<Frame, Error> {
        let mut fields = Fields(&frame.payload);
        let number = fields.u64()?;
        fields.end()?;
        let mut reply = answer(frame, Status::Success);
        let Some(ledger) = self.ledgers.get(&frame.session) else {
            reply.status = Status::InvalidHandle;
            return Ok(reply);
        };
        let body = Body::default().u64(ledger.accepted());
        reply.payload = match ledger.lookup(number) {
            Lookup::Missing => body.u64(0),
            Lookup::Pending => {
                let lane = Lane {
                    write: true,
                    session: frame.session,
                    request: number,
                };
                let running = self.running.as_ref().filter(|(other, _)| *other == lane);
                let progress = running.map_or_else(TaskProgress::default, |(_, w)| w.progress());
                body.u64(1).u64(progress.done).option(progress.total)
            }
            Lookup::Settled(first) => body
                .u64(2)
                .u64(first.status as u64)
                .u64(first.document)
                .bytes(&first.session.to_le_bytes())
                .bytes(&first.payload),
            Lookup::Expired => body.u64(3),
        }
        .finish();
        Ok(reply)
    }

    fn cancel(&mut self, frame: &Frame) -> Result<(), Error> {
        let mut fields = Fields(&frame.payload);
        let lane = Lane {
            write: fields.flag()?,
            session: frame.session,
            request: frame.request,
        };
        fields.end()?;
        let waiting = self
            .jobs
            .iter()
            .position(|job| matches!(job, Job::Run { request, .. } if request.lane() == lane));
        if let Some(index) = waiting {
            let Some(Job::Run { request, .. }) = self.jobs.remove(index) else {
                return Err(Error::InternalError);
            };
            self.queued
                .adjust(self.queued.bytes() - request.size() as u64);
            let reply = answer(&request, Status::Cancelled);
            if lane.write {
                self.ledgers
                    .get_mut(&lane.session)
                    .ok_or(Error::InternalError)?
                    .settle(&reply)?;
            }
            self.reply(reply);
            return Ok(());
        }
        if let Some((_, watch)) = self.running.as_ref().filter(|(other, _)| *other == lane) {
            watch.cancel();
        }
        if !lane.write {
            let key = (lane.session, lane.request);
            if self.uploads.remove(&key).is_some() {
                let mut reply = Frame::new(Op::Share, lane.request, self.generation);
                reply.session = lane.session;
                reply.status = Status::Cancelled;
                self.reply(reply);
            } else {
                self.outbox.cancel_stream(key);
            }
        }
        Ok(())
    }

    fn close_session(&mut self, session: u128) {
        self.ledgers.remove(&session);
        self.uploads.retain(|&(owner, _), _| owner != session);
        self.outbox.close_session(session);
    }
}

impl Hub {
    pub(super) fn new() -> Self {
        let memory = memory::Ledger::new(memory_limits()).expect("ordered memory limits");
        let scope = memory.scope(Priority::Ordinary);
        let limit = tasks::available_compute().unwrap_or_else(|error| {
            eprintln!("stage=compute_limit error={error:?}");
            NonZeroUsize::MIN
        });
        Self {
            state: Mutex::new(State {
                generation: 0,
                agreed: None,
                greeting: None,
                outbox: Outbox::new(&scope),
                linked: false,
                writing: false,
                link: 0,
                jobs: VecDeque::new(),
                running: None,
                queued: scope.record(Category::Queue, 0),
                owed: BTreeSet::new(),
                last_query: 0,
                ledgers: HashMap::new(),
                uploads: BTreeMap::new(),
                end: None,
            }),
            work: Condvar::new(),
            output: Condvar::new(),
            resources: Arc::new(Mutex::new(Resources::new(scope))),
            scheduler: Scheduler::with_ledger(limit, memory.clone()),
            memory,
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.state.lock().map_err(|_| Error::InternalError)
    }

    /// Marks a verified first link as usable and wakes the thread that answers its greeting.
    pub(super) fn connect(&self, greeting: Op, agreed: Handshake) -> Result<u64, Error> {
        let mut state = self.lock()?;
        state.linked = true;
        state.link += 1;
        state.greeting = Some(greeting);
        state.agreed = Some(agreed);
        self.work.notify_all();
        Ok(state.link)
    }

    /// Continues on a new link. The greeting's answer goes out before any kept result.
    pub(super) fn reconnect(&self, answer: Frame) -> Result<u64, Error> {
        let mut state = self.lock()?;
        state.linked = true;
        state.link += 1;
        state.reply(answer);
        self.work.notify_all();
        Ok(state.link)
    }

    pub(super) fn session_terms(&self) -> Result<(u128, Option<Handshake>), Error> {
        let state = self.lock()?;
        Ok((state.generation, state.agreed))
    }

    pub(super) fn wait_greeting(&self) -> Result<Op, End> {
        let mut state = self.lock()?;
        loop {
            if let Some(end) = state.end.take() {
                return Err(end);
            }
            if let Some(greeting) = state.greeting.take() {
                return Ok(greeting);
            }
            state = self
                .work
                .wait(state)
                .map_err(|_| End::Failed(Error::InternalError))?;
        }
    }

    pub(super) fn activate(&self, generation: u128) -> Result<(), Error> {
        let mut state = self.lock()?;
        state.generation = generation;
        state.outbox.set_generation(generation);
        // The greeting was request 1 of the process numbering.
        state.ledgers.insert(0, Ledger::starting_after(1));
        Ok(())
    }

    pub(super) fn reply(&self, frame: Frame) -> Result<(), Error> {
        self.lock()?.reply(frame);
        self.output.notify_all();
        Ok(())
    }

    /// Ends the worker. The executing thread sees the reason before its next request.
    pub(super) fn stop(&self, end: End) {
        if let Ok(mut state) = self.state.lock() {
            state.end.get_or_insert(end);
        }
        self.work.notify_all();
        self.output.notify_all();
    }

    pub(super) fn disconnect(&self) -> Result<(), Error> {
        let mut state = self.lock()?;
        state.linked = false;
        state.outbox.reset();
        state.owed.clear();
        state.uploads.clear();
        let mut freed = 0;
        state.jobs.retain(|job| match job {
            Job::Run { request, .. } if request.op.class() == Class::Query => {
                freed += request.size() as u64;
                false
            }
            _ => true,
        });
        let left = state.queued.bytes() - freed;
        state.queued.adjust(left);
        state.jobs.push_back(Job::LinkLost);
        self.work.notify_all();
        self.output.notify_all();
        Ok(())
    }

    /// Takes one frame from the host. An error means the host broke the protocol.
    pub(super) fn accept(&self, frame: Frame) -> Result<(), Error> {
        let mut guard = self.lock()?;
        let state = &mut *guard;
        let class = frame.op.class();
        if class == Class::Greeting || class == Class::Notice && frame.status != Status::Success {
            return Err(Error::Corrupt);
        }
        if class == Class::Notice {
            if frame.generation != state.generation {
                return Err(Error::Corrupt);
            }
            self.notice(state, frame)?;
            self.work.notify_all();
            self.output.notify_all();
            return Ok(());
        }
        let agreed = state.agreed.ok_or(Error::Corrupt)?;
        state.owed.insert(frame.lane());
        if state.owed.len() > agreed.max_in_flight as usize {
            return Err(Error::ResourceLimit);
        }
        if frame.generation != state.generation || state.generation == 0 {
            let mut reply = answer(&frame, Status::InvalidHandle);
            reply.generation = state.generation;
            state.reply(reply);
        } else if frame.status != Status::Success {
            state.reply(answer(&frame, Status::Corrupt));
        } else if class != Class::Query {
            state.write(frame)?;
        } else if frame.request <= state.last_query {
            state.reply(answer(&frame, Status::Conflict));
        } else {
            state.last_query = frame.request;
            if frame.op == Op::Outcome {
                let reply = state.outcome(&frame)?;
                state.reply(reply);
            } else if !state.ledgers.contains_key(&frame.session) || frame.session == 0 {
                state.reply(answer(&frame, Status::InvalidHandle));
            } else if frame.op == Op::Share {
                self.share(state, &frame)?;
            } else if matches!(frame.op, Op::Render | Op::Export | Op::Media)
                && state.outbox.check_stream(frame.session).is_err()
            {
                state.reply(answer(&frame, Status::ResourceLimit));
            } else {
                state.enqueue(Arc::new(frame))?;
            }
        }
        self.work.notify_all();
        self.output.notify_all();
        Ok(())
    }

    fn notice(&self, state: &mut State, mut frame: Frame) -> Result<(), Error> {
        let key = (frame.session, frame.request);
        match frame.op {
            Op::Confirm => {
                if let Some(ledger) = state.ledgers.get_mut(&frame.session) {
                    ledger.confirm(frame.request)?;
                }
            }
            Op::Cancel => state.cancel(&frame)?,
            Op::Credit => state.outbox.grant(key, credit(&frame)?)?,
            Op::Release => {
                let mut fields = Fields(&frame.payload);
                let (view, picture) = (fields.u64()?, fields.u64()?);
                fields.end()?;
                state.jobs.push_back(Job::Release {
                    frame,
                    view,
                    picture,
                });
            }
            Op::Withdraw => {
                let mut fields = Fields(&frame.payload);
                let (id, generation) = (fields.u64()?, fields.u64()?);
                fields.end()?;
                self.resources
                    .lock()
                    .map_err(|_| Error::InternalError)?
                    .withdraw(frame.session, id, generation);
            }
            Op::Chunk => {
                let taken = self.chunk(state, &frame);
                frame.payload.zeroize();
                taken?;
            }
            Op::SetSlots => {
                let mut fields = Fields(&frame.payload);
                let slots = usize::try_from(fields.u64()?).map_err(|_| Error::Corrupt)?;
                fields.end()?;
                let slots = NonZeroUsize::new(slots).ok_or(Error::Corrupt)?;
                self.scheduler.set_limit(slots.get());
            }
            _ => return Err(Error::Corrupt),
        }
        Ok(())
    }

    fn share(&self, state: &mut State, frame: &Frame) -> Result<(), Error> {
        let mut fields = Fields(&frame.payload);
        let (id, generation) = (fields.u64()?, fields.u64()?);
        let size = usize::try_from(fields.u64()?).map_err(|_| Error::Corrupt)?;
        fields.end()?;
        let agreed = state.agreed.ok_or(Error::Corrupt)?;
        let offer = if agreed.features & Handshake::RESOURCES == 0 {
            Err(Error::Unsupported)
        } else {
            self.resources
                .lock()
                .map_err(|_| Error::InternalError)?
                .offer(frame.session, id, generation, size)
        };
        let active = state
            .uploads
            .range((frame.session, 0)..=(frame.session, u64::MAX))
            .count();
        let room = offer.and_then(|held| {
            if held {
                return Ok(None);
            }
            if active >= SESSION_STREAMS {
                return Err(Error::ResourceLimit);
            }
            let scope = self.memory.scope(Priority::Ordinary);
            Block::with_capacity(Some(&scope), Category::SharedMemory, size).map(Some)
        });
        let status = match room {
            Ok(None) => Status::Success,
            Err(error) => Status::of(&error),
            Ok(Some(data)) => {
                let key = (frame.session, frame.request);
                state.uploads.insert(
                    key,
                    Upload {
                        id,
                        generation,
                        size,
                        data,
                        credit: STREAM_WINDOW,
                    },
                );
                let credit = credit_frame(state.generation, key, STREAM_WINDOW);
                state.outbox.notice(credit);
                return Ok(());
            }
        };
        state.reply(answer(frame, status));
        Ok(())
    }

    /// Copies a chunk into the worker's own memory before anything reads it.
    fn chunk(&self, state: &mut State, frame: &Frame) -> Result<(), Error> {
        let key = (frame.session, frame.request);
        let mut fields = Fields(&frame.payload);
        let offset = fields.u64()?;
        let bytes = fields.0;
        let Some(upload) = state.uploads.get_mut(&key) else {
            // The rest of a cancelled upload may still be on its way.
            return if frame.request <= state.last_query {
                Ok(())
            } else {
                Err(Error::Corrupt)
            };
        };
        if bytes.is_empty()
            || offset != upload.data.len() as u64
            || bytes.len() as u64 > upload.credit
            || upload.data.len() + bytes.len() > upload.size
        {
            return Err(Error::Corrupt);
        }
        upload.data.append(bytes);
        if upload.data.len() < upload.size {
            let credit = credit_frame(state.generation, key, bytes.len() as u64);
            state.outbox.notice(credit);
            return Ok(());
        }
        let upload = state.uploads.remove(&key).ok_or(Error::InternalError)?;
        let stored = self
            .resources
            .lock()
            .map_err(|_| Error::InternalError)?
            .store(frame.session, upload.id, upload.generation, &upload.data);
        let mut reply = Frame::new(Op::Share, frame.request, state.generation);
        reply.session = frame.session;
        reply.status = stored
            .err()
            .map_or(Status::Success, |error| Status::of(&error));
        state.reply(reply);
        Ok(())
    }

    pub(super) fn next_job(&self) -> Result<Job, Error> {
        let mut state = self.lock()?;
        loop {
            if let Some(end) = state.end.take() {
                return Err(match end {
                    End::Refused(_) => Error::InternalError,
                    End::Failed(error) => error,
                });
            }
            if let Some(job) = state.jobs.pop_front() {
                if let Job::Run { request, watch, .. } = &job {
                    let left = state.queued.bytes() - request.size() as u64;
                    let lane = request.lane();
                    state.queued.adjust(left);
                    state.running = Some((lane, Arc::clone(watch)));
                }
                return Ok(job);
            }
            state = self.work.wait(state).map_err(|_| Error::InternalError)?;
        }
    }

    #[cfg(test)]
    pub(super) fn try_job(&self) -> Result<Option<Job>, Error> {
        let waits = !self.lock()?.jobs.is_empty();
        waits.then(|| self.next_job()).transpose()
    }

    /// Records the only outcome of a request, then queues the answer, its events and its bytes.
    pub(super) fn finish(
        &self,
        request: &Frame,
        link: u64,
        result: Result<(), Refusal>,
        mut reply: Frame,
        output: Output,
    ) -> Result<Status, Error> {
        let mut guard = self.lock()?;
        let state = &mut *guard;
        state.running = None;
        let lane = request.lane();
        if let Err(refusal) = result {
            refusal.answer(&mut reply);
        }
        let done = reply.status == Status::Success;
        if done && request.op == Op::OpenSession {
            state.ledgers.insert(reply.session, Ledger::default());
            if state
                .agreed
                .is_some_and(|agreed| agreed.features & Handshake::EVENTS != 0)
            {
                state.outbox.open_journal(reply.session);
            }
        }
        if done && request.op == Op::Sync {
            let sequence = state.outbox.rebase(request.session)?;
            reply.payload[..8].copy_from_slice(&sequence.to_le_bytes());
        }
        if lane.write {
            state
                .ledgers
                .get_mut(&lane.session)
                .ok_or(Error::InternalError)?
                .settle(&reply)?;
        }
        if done && request.op == Op::CloseSession {
            state.close_session(request.session);
            self.resources
                .lock()
                .map_err(|_| Error::InternalError)?
                .close_session(request.session);
        }
        let status = reply.status;
        if lane.write || link == state.link && state.linked {
            state.reply(reply);
            if let Some(data) = output.stream {
                state
                    .outbox
                    .stream((request.session, request.request), data, STREAM_WINDOW);
            }
        }
        for event in output.events {
            state.outbox.publish(request.session, event);
        }
        self.output.notify_all();
        Ok(status)
    }

    /// Gives the sending thread its next frame, or `None` once its link is gone.
    pub(super) fn next_output(&self, link: u64) -> Result<Option<Frame>, Error> {
        let mut state = self.lock()?;
        state.writing = false;
        self.work.notify_all();
        loop {
            if state.link != link || !state.linked {
                return Ok(None);
            }
            if let Some(frame) = state.outbox.next() {
                if frame.op.class() != Class::Notice {
                    state.owed.remove(&frame.lane());
                }
                state.writing = true;
                return Ok(Some(frame));
            }
            state = self.output.wait(state).map_err(|_| Error::InternalError)?;
        }
    }

    /// Waits until every queued answer has left, or the link is gone.
    pub(super) fn drain(&self) -> Result<(), Error> {
        let mut state = self.lock()?;
        while state.linked && (state.writing || !state.outbox.idle()) {
            state = self.work.wait(state).map_err(|_| Error::InternalError)?;
        }
        Ok(())
    }
}
