use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use zeroize::Zeroize;

use crate::client::background;
use crate::codec::{Body, Fields};
use crate::events::Event;
use crate::outbox::{Bytes, Outbox, STREAM_WINDOW, StreamKey, credit, credit_frame};
#[cfg(unix)]
use crate::unix::Channel;
#[cfg(windows)]
use crate::windows::Channel;
use crate::wire::{Class, Frame, Lane, Op, Status};
use crate::{Error, MAX_IN_FLIGHT, REQUEST_WINDOW};

pub(super) const TIMEOUT: Duration = Duration::from_secs(10);

/// How long the rest of what a lost process had answered may take to arrive.
const DRAIN: Duration = Duration::from_secs(1);

/// Events a host may leave unread before the session continues from a snapshot.
const FEED_LIMIT: usize = 256;

#[derive(Clone, Copy)]
enum Fault {
    Io(io::ErrorKind),
    Protocol,
}

impl Fault {
    fn of(error: &Error) -> Self {
        match error {
            Error::Io(error) => Self::Io(error.kind()),
            _ => Self::Protocol,
        }
    }

    fn error(self) -> Error {
        match self {
            Self::Io(kind) => Error::Io(kind.into()),
            Self::Protocol => Error::Corrupt,
        }
    }
}

/// The bytes that go with a request, apart from its frames.
#[derive(Clone)]
pub(super) enum Bulk {
    None,
    Download,
    Upload(Bytes),
}

/// The unread part of one stream. It never holds more than the credit it granted.
struct Incoming {
    parts: VecDeque<Vec<u8>>,
    received: u64,
    credit: u64,
}

#[derive(Default)]
struct Feed {
    last: u64,
    lost: bool,
    told: bool,
    queue: VecDeque<(u64, Event)>,
}

pub(super) enum Next {
    Event(u64, Event),
    Lost,
    Disconnected,
    Nothing,
}

struct Waiting {
    op: Op,
    /// Requests of all sessions run in this order.
    order: u64,
    /// Whether the whole request left, so that the worker can have begun with it.
    sent: bool,
    bytes: u64,
    answer: Option<Frame>,
}

struct State {
    outbox: Outbox,
    generation: u128,
    limit: usize,
    greeting: Option<Frame>,
    waiting: HashMap<Lane, Waiting>,
    begun: u64,
    streams: HashMap<StreamKey, Incoming>,
    feeds: HashMap<u128, Feed>,
    last_query: u64,
    fault: Option<Fault>,
}

/// One connection to a worker. A single thread reads it and never waits for a consumer.
pub(super) struct Link {
    state: Mutex<State>,
    output: Condvar,
    input: Condvar,
    channel: Mutex<Option<Channel>>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

fn past(state: &State, request: u64) -> Result<(), Error> {
    (request <= state.last_query)
        .then_some(())
        .ok_or(Error::Corrupt)
}

impl State {
    fn expect(&mut self, frame: &Frame, sent: bool, answer: Option<Frame>) {
        self.begun += 1;
        let waiting = Waiting {
            op: frame.op,
            order: self.begun,
            sent,
            bytes: frame.size() as u64,
            answer,
        };
        self.waiting.insert(frame.lane(), waiting);
    }

    fn chunk(&mut self, frame: &Frame) -> Result<(), Error> {
        let mut fields = Fields(&frame.payload);
        let offset = fields.u64()?;
        let data = fields.0;
        let Some(stream) = self.streams.get_mut(&(frame.session, frame.request)) else {
            // The rest of a cancelled stream may still be on its way.
            return past(self, frame.request);
        };
        let size = data.len() as u64;
        if size == 0 || offset != stream.received || size > stream.credit {
            return Err(Error::Corrupt);
        }
        stream.received += size;
        stream.credit -= size;
        stream.parts.push_back(data.to_vec());
        Ok(())
    }

    fn event(&mut self, frame: &Frame) -> Result<(), Error> {
        let event = Event::decode(frame.document, &frame.payload)?;
        let Some(feed) = self.feeds.get_mut(&frame.session) else {
            return Ok(());
        };
        if feed.lost || frame.request <= feed.last {
            return Ok(());
        }
        if frame.request != feed.last + 1 {
            feed.lost = true;
        } else if feed.queue.len() >= FEED_LIMIT {
            feed.queue.clear();
            feed.lost = true;
        } else {
            feed.last = frame.request;
            feed.queue.push_back((frame.request, event));
        }
        Ok(())
    }

    fn answer(&mut self, frame: Frame) -> Result<(), Error> {
        let lane = frame.lane();
        if frame.op == Op::Sync
            && frame.status == Status::Success
            && let Some(feed) = self.feeds.get_mut(&frame.session)
        {
            feed.last = Fields(&frame.payload).u64()?;
            feed.lost = false;
            feed.queue.clear();
        }
        if frame.status != Status::Success {
            self.streams.remove(&(frame.session, frame.request));
        }
        match self.waiting.get_mut(&lane) {
            Some(waiting) => waiting.answer = Some(frame),
            None if lane.write => {}
            None => past(self, lane.request)?,
        }
        Ok(())
    }

    fn accept(&mut self, frame: Frame) -> Result<(), Error> {
        if frame.op.greeting() {
            self.greeting = Some(frame);
            return Ok(());
        }
        if frame.generation != self.generation {
            return Err(Error::Corrupt);
        }
        match frame.op {
            Op::Chunk => self.chunk(&frame),
            Op::Event => self.event(&frame),
            Op::Credit => self
                .outbox
                .grant((frame.session, frame.request), credit(&frame)?),
            op if op.class() == Class::Notice => Err(Error::Corrupt),
            _ => self.answer(frame),
        }
    }
}

impl Link {
    fn open(channel: Channel) -> Result<Arc<Self>, Error> {
        let reader = channel.try_clone()?;
        let writer = channel.try_clone()?;
        let link = Arc::new(Self {
            state: Mutex::new(State {
                outbox: Outbox::default(),
                generation: 0,
                limit: MAX_IN_FLIGHT as usize,
                greeting: None,
                waiting: HashMap::new(),
                begun: 0,
                streams: HashMap::new(),
                feeds: HashMap::new(),
                last_query: 0,
                fault: None,
            }),
            output: Condvar::new(),
            input: Condvar::new(),
            channel: Mutex::new(Some(channel)),
            threads: Mutex::default(),
        });
        for (name, run) in [
            ("eoc-read", {
                let link = Arc::clone(&link);
                Box::new(move || link.read(reader)) as Box<dyn FnOnce() + Send>
            }),
            ("eoc-write", {
                let link = Arc::clone(&link);
                Box::new(move || link.write(writer))
            }),
        ] {
            let spawned = thread::Builder::new().name(name.into()).spawn(run);
            match spawned {
                Ok(thread) => link
                    .threads
                    .lock()
                    .map_err(|_| Error::InternalError)?
                    .push(thread),
                Err(error) => {
                    link.close()?;
                    return Err(error.into());
                }
            }
        }
        Ok(link)
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, Error> {
        self.state.lock().map_err(|_| Error::InternalError)
    }

    fn live(&self) -> Result<MutexGuard<'_, State>, Error> {
        let state = self.lock()?;
        match state.fault {
            Some(fault) => Err(fault.error()),
            None => Ok(state),
        }
    }

    /// Why this link can no longer be used.
    pub(super) fn broken(&self) -> Result<Option<Error>, Error> {
        Ok(self.lock()?.fault.map(Fault::error))
    }

    fn fail(&self, fault: Fault) {
        if let Ok(mut state) = self.state.lock() {
            state.fault.get_or_insert(fault);
        }
        self.output.notify_all();
        self.input.notify_all();
    }

    fn read(&self, mut channel: Channel) {
        let mut greeting = true;
        loop {
            let result =
                Frame::read(&mut channel, greeting).and_then(|frame| self.lock()?.accept(frame));
            if let Err(error) = result {
                self.fail(Fault::of(&error));
                return;
            }
            greeting = false;
            self.input.notify_all();
            self.output.notify_all();
        }
    }

    fn next_output(&self) -> Option<Frame> {
        let mut state = self.lock().ok()?;
        loop {
            if state.fault.is_some() {
                return None;
            }
            if let Some(frame) = state.outbox.next() {
                return Some(frame);
            }
            state = self.output.wait(state).ok()?;
        }
    }

    fn write(&self, mut channel: Channel) {
        while let Some(mut frame) = self.next_output() {
            let lane = frame.lane();
            let written = frame.write(&mut channel);
            // The host sends no other bytes than uploads, and a message among them may hold a key.
            if frame.op == Op::Chunk {
                frame.payload.zeroize();
            }
            if written.is_ok()
                && let Ok(mut state) = self.lock()
                && let Some(waiting) = state.waiting.get_mut(&lane)
            {
                waiting.sent = true;
            }
            if let Err(error) = written {
                self.fail(Fault::of(&error));
                return;
            }
        }
    }

    /// Breaks the connection and waits for both threads. Later calls have no effect.
    pub(super) fn close(&self) -> Result<(), Error> {
        self.fail(Fault::Io(io::ErrorKind::NotConnected));
        if let Some(channel) = &*self.channel.lock().map_err(|_| Error::InternalError)? {
            channel.close()?;
        }
        let threads: Vec<_> = self
            .threads
            .lock()
            .map_err(|_| Error::InternalError)?
            .drain(..)
            .collect();
        for thread in threads {
            thread.join().map_err(|_| Error::InternalError)?;
        }
        // macOS wakes a worker blocked in a write only when the last handle is gone.
        self.channel
            .lock()
            .map_err(|_| Error::InternalError)?
            .take();
        Ok(())
    }

    /// The session whose request a lost process was working on. Call this once the process is gone.
    ///
    /// Requests run one after another, so it is the oldest one that left and got no answer.
    pub(super) fn interrupted(&self) -> Result<Option<u128>, Error> {
        // Answers that arrived before the end are still being read.
        match self.wait_for(DRAIN, |state| state.fault.is_some()) {
            Ok(_) | Err(Error::Timeout) => {}
            Err(error) => return Err(error),
        }
        self.close()?;
        let state = self.lock()?;
        let open = (state.waiting.iter()).filter(|(_, w)| w.sent && w.answer.is_none());
        let oldest = open.min_by_key(|(_, waiting)| waiting.order);
        Ok(oldest
            .filter(|(_, waiting)| !waiting.op.routine())
            .map(|(lane, _)| lane.session))
    }

    pub(super) fn greet(&self, frame: Frame) -> Result<Frame, Error> {
        self.live()?.outbox.reply(frame);
        self.output.notify_all();
        let mut state = self.wait_for(TIMEOUT, |state| state.greeting.is_some())?;
        state.greeting.take().ok_or(Error::InternalError)
    }

    pub(super) fn activate(&self, generation: u128, limit: u32) -> Result<(), Error> {
        let mut state = self.lock()?;
        state.generation = generation;
        state.limit = limit as usize;
        state.outbox.set_generation(generation);
        Ok(())
    }

    fn wait_for(
        &self,
        timeout: Duration,
        ready: impl Fn(&State) -> bool,
    ) -> Result<MutexGuard<'_, State>, Error> {
        let started = Instant::now();
        let mut state = self.lock()?;
        loop {
            if ready(&state) {
                return Ok(state);
            }
            if let Some(fault) = state.fault {
                return Err(fault.error());
            }
            let left = timeout
                .checked_sub(started.elapsed())
                .filter(|left| !left.is_zero())
                .ok_or(Error::Timeout)?;
            state = self
                .input
                .wait_timeout(state, left)
                .map_err(|_| Error::InternalError)?
                .0;
        }
    }

    /// Queues a request and its bulk data in one step, because credit may arrive at once.
    pub(super) fn begin(&self, frame: Frame, bulk: Bulk) -> Result<(), Error> {
        let mut state = self.live()?;
        let lane = frame.lane();
        let open = state
            .waiting
            .values()
            .filter(|waiting| waiting.answer.is_none());
        let (count, bytes) = open.fold((0, 0), |(count, sum), waiting| {
            (count + 1, sum + waiting.bytes)
        });
        let size = frame.size() as u64;
        if count >= state.limit || bytes + size > REQUEST_WINDOW {
            return Err(Error::ResourceLimit);
        }
        if !lane.write {
            state.last_query = state.last_query.max(lane.request);
        }
        let key = (lane.session, lane.request);
        match bulk {
            Bulk::None => {}
            Bulk::Download => {
                state.streams.insert(
                    key,
                    Incoming {
                        parts: VecDeque::new(),
                        received: 0,
                        credit: STREAM_WINDOW,
                    },
                );
            }
            Bulk::Upload(data) => state.outbox.stream(key, data, 0),
        }
        state.expect(&frame, false, None);
        state.outbox.reply(frame);
        self.output.notify_all();
        Ok(())
    }

    pub(super) fn wait(&self, lane: Lane) -> Result<Frame, Error> {
        let mut state = self.wait_for(TIMEOUT, |state| {
            state
                .waiting
                .get(&lane)
                .is_none_or(|waiting| waiting.answer.is_some())
        })?;
        state
            .waiting
            .remove(&lane)
            .and_then(|waiting| waiting.answer)
            .ok_or(Error::InvalidHandle)
    }

    pub(super) fn answered(&self, lane: Lane) -> Result<bool, Error> {
        Ok(self
            .lock()?
            .waiting
            .get(&lane)
            .is_some_and(|waiting| waiting.answer.is_some()))
    }

    /// Continues to expect the answer of a write that an earlier link carried.
    pub(super) fn expect(&self, frame: &Frame, answer: Option<Frame>) -> Result<(), Error> {
        self.lock()?.expect(frame, true, answer);
        Ok(())
    }

    pub(super) fn take_answer(&self, lane: Lane) -> Result<Option<Frame>, Error> {
        Ok(self
            .lock()?
            .waiting
            .remove(&lane)
            .and_then(|waiting| waiting.answer))
    }

    pub(super) fn notice(&self, frame: Frame) -> Result<(), Error> {
        self.live()?.outbox.notice(frame);
        self.output.notify_all();
        Ok(())
    }

    /// Stops an upload. If the worker has not answered yet, it is told to drop what it has.
    pub(super) fn end_upload(&self, lane: Lane) -> Result<(), Error> {
        let mut state = self.lock()?;
        state.outbox.cancel_stream((lane.session, lane.request));
        if state.waiting.remove(&lane).is_some() && state.fault.is_none() {
            let cancel = cancel_frame(state.generation, lane);
            state.outbox.notice(cancel);
            self.output.notify_all();
        }
        Ok(())
    }

    pub(super) fn open_feed(&self, session: u128, lost: bool) -> Result<(), Error> {
        self.lock()?.feeds.insert(
            session,
            Feed {
                lost,
                ..Feed::default()
            },
        );
        Ok(())
    }

    pub(super) fn close_session(&self, session: u128) -> Result<(), Error> {
        let mut state = self.lock()?;
        state.feeds.remove(&session);
        state.streams.retain(|&(owner, _), _| owner != session);
        state.waiting.retain(|lane, _| lane.session != session);
        state.outbox.close_session(session);
        self.input.notify_all();
        Ok(())
    }

    pub(super) fn next_event(&self, session: u128, timeout: Duration) -> Result<Next, Error> {
        let waited = self.wait_for(timeout, |state| {
            state
                .feeds
                .get(&session)
                .is_none_or(|feed| feed.lost || !feed.queue.is_empty())
        });
        let mut state = match waited {
            Err(Error::Timeout) => return Ok(Next::Nothing),
            Err(Error::InternalError) => return Err(Error::InternalError),
            Err(_) => self.lock()?,
            Ok(state) => state,
        };
        let broken = state.fault;
        let feed = state.feeds.get_mut(&session).ok_or(Error::InvalidHandle)?;
        if let Some((sequence, event)) = feed.queue.pop_front() {
            return Ok(Next::Event(sequence, event));
        }
        Ok(match broken {
            Some(_) if !feed.told => {
                feed.told = true;
                Next::Disconnected
            }
            Some(fault) => return Err(fault.error()),
            None => Next::Lost,
        })
    }
}

/// The host's hold on a link. Dropping it ends both threads.
pub(super) struct Owner(Arc<Link>);

impl Owner {
    pub(super) fn open(channel: Channel) -> Result<Self, Error> {
        Link::open(channel).map(Self)
    }

    pub(super) fn share(&self) -> Arc<Link> {
        Arc::clone(&self.0)
    }
}

impl std::ops::Deref for Owner {
    type Target = Arc<Link>;

    fn deref(&self) -> &Arc<Link> {
        &self.0
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        if let Err(error) = self.0.close() {
            eprintln!("stage=link_close error={error:?}");
        }
    }
}

/// A running download. Credit goes back only for bytes that were read from it.
pub struct Transfer {
    link: Arc<Link>,
    generation: u128,
    key: StreamKey,
    total: u64,
    taken: u64,
}

impl Transfer {
    pub(super) fn new(
        link: Arc<Link>,
        generation: u128,
        key: StreamKey,
        total: u64,
    ) -> Result<Self, Error> {
        if total == 0 {
            link.lock()?.streams.remove(&key);
        }
        Ok(Self {
            link,
            generation,
            key,
            total,
            taken: 0,
        })
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    /// Bytes received and not read yet. The worker stops before this passes the window.
    pub fn buffered(&self) -> Result<u64, Error> {
        Ok(self
            .link
            .lock()?
            .streams
            .get(&self.key)
            .map_or(0, |stream| stream.received - self.taken))
    }

    /// Returns the next part, or `None` after the last one.
    pub fn read(&mut self) -> Result<Option<Vec<u8>>, Error> {
        if self.taken == self.total {
            return Ok(None);
        }
        let key = self.key;
        let ready = |state: &State| {
            state
                .streams
                .get(&key)
                .is_none_or(|stream| !stream.parts.is_empty())
        };
        // Only this transfer takes parts, so the state is still ready afterwards.
        background(|| self.link.wait_for(TIMEOUT, ready).map(drop))?;
        let mut state = self.link.lock()?;
        let stream = state.streams.get_mut(&key).ok_or(Error::InvalidHandle)?;
        let part = stream.parts.pop_front().ok_or(Error::InternalError)?;
        let size = part.len() as u64;
        self.taken += size;
        if stream.received > self.total {
            return Err(Error::Corrupt);
        }
        if stream.received == self.total {
            if stream.parts.is_empty() {
                state.streams.remove(&key);
            }
            return Ok(Some(part));
        }
        stream.credit += size;
        if state.fault.is_none() {
            state
                .outbox
                .notice(credit_frame(self.generation, key, size));
            self.link.output.notify_all();
        }
        Ok(Some(part))
    }

    pub fn read_to_end(mut self) -> Result<Vec<u8>, Error> {
        let size = usize::try_from(self.total).map_err(|_| Error::ResourceLimit)?;
        let mut all = Vec::new();
        all.try_reserve_exact(size)
            .map_err(|_| Error::ResourceLimit)?;
        while let Some(part) = self.read()? {
            all.extend_from_slice(&part);
        }
        Ok(all)
    }
}

pub(super) fn cancel_frame(generation: u128, lane: Lane) -> Frame {
    let mut frame = Frame::new(Op::Cancel, lane.request, generation);
    frame.session = lane.session;
    frame.payload = Body::default().u64(u64::from(lane.write)).finish();
    frame
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if self.taken == self.total {
            return;
        }
        let lane = Lane {
            write: false,
            session: self.key.0,
            request: self.key.1,
        };
        if let Ok(mut state) = self.link.lock()
            && state.streams.remove(&self.key).is_some()
            && state.fault.is_none()
        {
            state.outbox.notice(cancel_frame(self.generation, lane));
            self.link.output.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    fn pair() -> (Channel, Channel) {
        let name = crate::launch::random_id().unwrap().to_le_bytes();
        let (host, worker) = crate::windows::endpoints(name).unwrap();
        (Channel::new(host).unwrap(), Channel::new(worker).unwrap())
    }

    #[cfg(unix)]
    fn pair() -> (Channel, Channel) {
        let (host, worker) = crate::unix::pair().unwrap();
        (Channel::new(host).unwrap(), Channel::new(worker).unwrap())
    }

    fn request(op: Op, session: u128, number: u64) -> Frame {
        let mut frame = Frame::new(op, number, 9);
        (frame.session, frame.document) = (session, 1);
        frame
    }

    /// Sends the requests in order, answers some of them and ends the worker's side.
    fn lost(requests: &[(Op, u128)], answered: &[usize]) -> Option<u128> {
        let (host, mut worker) = pair();
        let link = Link::open(host).unwrap();
        link.activate(9, MAX_IN_FLIGHT).unwrap();
        let frames = requests.iter().zip(1..);
        let frames: Vec<_> = frames.map(|(&(op, s), n)| request(op, s, n)).collect();
        for frame in &frames {
            link.begin(frame.clone(), Bulk::None).unwrap();
        }
        for frame in &frames {
            let got = Frame::read(&mut worker, false).unwrap();
            assert_eq!(got.lane(), frame.lane());
        }
        // A link takes the first frame it reads for the greeting.
        let mut greeting = Frame::new(Op::Start, 1, 9);
        greeting.hello = Some(crate::local_handshake());
        greeting.write(&mut worker).unwrap();
        for &index in answered {
            frames[index].write(&mut worker).unwrap();
        }
        drop(worker);
        link.interrupted().unwrap()
    }

    #[test]
    fn only_the_request_that_ran_is_named_when_a_worker_is_lost() {
        use Op::{Apply, Ask, Capture, FileStatus};

        assert_eq!(lost(&[], &[]), None);
        assert_eq!(lost(&[(Apply, 1)], &[]), Some(1));
        assert_eq!(lost(&[(Apply, 1)], &[0]), None);
        // The worker takes one request after the other, so the later ones had not begun.
        assert_eq!(lost(&[(Capture, 2), (Apply, 1)], &[]), Some(2));
        assert_eq!(lost(&[(Capture, 2), (Apply, 1)], &[0]), Some(1));
        assert_eq!(lost(&[(Capture, 2), (FileStatus, 1)], &[]), Some(2));
        assert_eq!(lost(&[(FileStatus, 1), (Ask, 2)], &[]), None);
        assert_eq!(lost(&[(FileStatus, 1)], &[]), None);
    }

    #[test]
    fn a_request_that_never_left_is_not_named() {
        let (host, worker) = pair();
        let link = Link::open(host).unwrap();
        link.activate(9, MAX_IN_FLIGHT).unwrap();
        drop(worker);
        // The end may be noticed before or after the request is queued.
        let begun = link.begin(request(Op::Apply, 1, 1), Bulk::None);
        assert!(matches!(begun, Ok(()) | Err(Error::Io(_))));
        assert_eq!(link.interrupted().unwrap(), None);
    }
}
