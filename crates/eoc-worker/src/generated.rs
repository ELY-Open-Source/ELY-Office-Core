use std::sync::{Arc, OnceLock};

#[allow(dead_code)]
#[path = "../../eoc/tests/robust/rng.rs"]
mod rng;

use eoc::desk::{
    Answer, Basis, Command, Figure, ObjectInfo, Operation, Query, Question, Request, Update,
};
use eoc::model::{
    CellAddress, CellRange, CellValue, Comment, CommentTarget, ObjectId, SlideId, SlideRect,
};
use eoc::{DocumentApp, EditTarget};
use rng::Rng;

use crate::client::{decode_state, encode_checkpoint};
use crate::codec::{Body, Fields, decode_cause, encode_cause};
use crate::events::{Event, SessionSnapshot};
use crate::frames::FrameInfo;
use crate::hub::Hub;
use crate::playback::PlayCommand;
use crate::process::Process;
use crate::resources::ResourceRef;
use crate::server::step;
use crate::tasks::{decode_limits, decode_report, encode_limits, encode_report};
use crate::typed::Wire;
use crate::wire::{Class, Frame, Op, Status};
use crate::{
    Checkpoint, DocumentState, Error, FileStatus, MAX_ATOM_BYTES, MAX_ATOMS, Quota,
    local_handshake, typed,
};

const GENERATION: u128 = 9;

fn seeds() -> u64 {
    std::env::var("EOC_ROBUST_CASES").map_or(300, |value| value.parse().unwrap())
}

#[derive(Clone, Default)]
struct Paper {
    number: u64,
    state: Checkpoint,
}

impl Paper {
    fn visible(&self) -> DocumentState {
        DocumentState {
            revision: self.state.revision,
            count: self.state.cursor,
            last: self.state.atoms[..self.state.cursor].last().cloned(),
        }
    }

    // The reference: a list, a cursor and a revision that grows by one with each accepted write.
    fn apply(&self, op: Op, revision: u64, atom: &str) -> Result<Checkpoint, Status> {
        let mut next = self.state.clone();
        if revision != next.revision {
            return Err(Status::StaleRevision);
        }
        match op {
            Op::Inspect => return Ok(next),
            Op::InsertAtom if atom.is_empty() => return Err(Status::Conflict),
            Op::InsertAtom if atom.len() > MAX_ATOM_BYTES || next.cursor >= MAX_ATOMS => {
                return Err(Status::ResourceLimit);
            }
            Op::InsertAtom => {
                next.atoms.truncate(next.cursor);
                next.atoms.push(atom.to_owned());
                next.cursor += 1;
            }
            Op::Undo if next.cursor > 0 => next.cursor -= 1,
            Op::Redo if next.cursor < next.atoms.len() => next.cursor += 1,
            _ => return Err(Status::Conflict),
        }
        next.revision += 1;
        Ok(next)
    }
}

// One session as the host sees it: its documents and the writes it has not confirmed.
#[derive(Default)]
struct Owner {
    token: u128,
    papers: Vec<Paper>,
    accepted: u64,
    unconfirmed: Vec<(Frame, Frame)>,
}

struct Host {
    rng: Rng,
    seed: u64,
    hub: Hub,
    process: Process,
    link: u64,
    opened: u64,
    query: u64,
    owners: Vec<Owner>,
    committed: usize,
}

fn same(a: &Frame, b: &Frame) -> bool {
    (a.op, a.status, a.request, a.session, a.document)
        == (b.op, b.status, b.request, b.session, b.document)
        && a.payload == b.payload
}

impl Host {
    fn new(seed: u64) -> Self {
        let hub = Hub::new();
        let local = local_handshake();
        let link = hub.connect(Op::Start, local).unwrap();
        hub.activate(GENERATION).unwrap();
        let resources = Arc::clone(&hub.resources);
        let slots = hub.scheduler.clone();
        let process = Process::new(GENERATION, local.features, false, None, resources, slots);
        Self {
            rng: Rng::new(seed),
            seed,
            hub,
            process,
            link,
            opened: 1,
            query: 0,
            owners: Vec::new(),
            committed: 0,
        }
    }

    fn work(&mut self) {
        while let Some(job) = self.hub.try_job().unwrap() {
            step(&self.hub, &mut self.process, job).unwrap();
        }
    }

    fn answer(&mut self) -> Frame {
        loop {
            let next = self.hub.next_output(self.link).unwrap().unwrap();
            if next.op != Op::Event {
                return next;
            }
        }
    }

    fn call(&mut self, frame: Frame) -> Frame {
        self.hub.accept(frame).unwrap();
        self.work();
        self.answer()
    }

    fn reconnect(&mut self) {
        let mut hello = Frame::new(Op::Resume, 1, GENERATION);
        hello.hello = Some(local_handshake());
        self.link = self.hub.reconnect(hello).unwrap();
        assert_eq!(self.answer().op, Op::Resume);
    }

    fn open_session(&mut self) {
        self.opened += 1;
        let frame = Frame::new(Op::OpenSession, self.opened, GENERATION);
        let reply = self.call(frame.clone());
        assert_eq!(reply.status, Status::Success, "seed {}", self.seed);
        assert!(same(&self.call(frame), &reply), "seed {}", self.seed);
        self.owners.push(Owner {
            token: reply.session,
            ..Owner::default()
        });
    }

    fn write(&mut self, owner: usize, op: Op, document: u64, payload: Vec<u8>) -> Frame {
        let owner = &self.owners[owner];
        let mut frame = Frame::new(op, owner.accepted + 1, GENERATION);
        frame.session = owner.token;
        frame.document = document;
        frame.payload = payload;
        frame
    }

    // Sends one write along a random route. Every route must give the same single effect.
    fn deliver(&mut self, owner: usize, frame: Frame) -> Frame {
        let reply = match self.rng.below(8) {
            0 => {
                self.hub.accept(frame.clone()).unwrap();
                self.hub.disconnect().unwrap();
                self.work();
                self.reconnect();
                self.call(frame.clone())
            }
            1 => {
                self.hub.accept(frame.clone()).unwrap();
                self.work();
                self.hub.disconnect().unwrap();
                self.reconnect();
                self.work();
                self.call(frame.clone())
            }
            2 => {
                self.hub.accept(frame.clone()).unwrap();
                self.hub.accept(frame.clone()).unwrap();
                self.work();
                self.answer()
            }
            3 => {
                self.hub.accept(frame.clone()).unwrap();
                let mut cancel = Frame::new(Op::Cancel, frame.request, GENERATION);
                cancel.session = frame.session;
                cancel.payload = Body::default().u64(1).finish();
                self.hub.accept(cancel).unwrap();
                self.work();
                let reply = self.answer();
                assert_eq!(reply.status, Status::Cancelled, "seed {}", self.seed);
                reply
            }
            _ => self.call(frame.clone()),
        };
        let owner = &mut self.owners[owner];
        owner.accepted += 1;
        owner.unconfirmed.push((frame, reply.clone()));
        reply
    }

    fn create(&mut self, owner: usize) {
        let frame = self.write(owner, Op::NewDocument, 0, Vec::new());
        let reply = self.deliver(owner, frame);
        if reply.status == Status::Cancelled {
            return;
        }
        assert_eq!(reply.status, Status::Success, "seed {}", self.seed);
        self.owners[owner].papers.push(Paper {
            number: reply.document,
            ..Paper::default()
        });
    }

    fn restore(&mut self, owner: usize, index: usize) {
        let len = 1 + self.rng.below(6);
        let cursor = self.rng.below(len + 1);
        let state = Checkpoint {
            revision: (2 * len - cursor + 2 * self.rng.below(5)) as u64,
            cursor,
            atoms: (0..len).map(|_| self.rng.text()).collect(),
        };
        let number = self.owners[owner].papers[index].number;
        let frame = self.write(
            owner,
            Op::Restore,
            number,
            encode_checkpoint(&state).unwrap(),
        );
        let reply = self.deliver(owner, frame);
        self.settle(owner, index, Ok(state), &reply);
    }

    fn edit(&mut self, owner: usize, index: usize) {
        let atom = self.rng.text();
        let (op, atom) = match self.rng.below(5) {
            0 => (Op::Undo, ""),
            1 => (Op::Redo, ""),
            _ => (Op::InsertAtom, atom.as_str()),
        };
        let paper = self.owners[owner].papers[index].clone();
        let revision = if self.rng.one_in(6) {
            self.rng.below(50) as u64
        } else {
            paper.state.revision
        };
        let payload = Body::default().u64(revision).bytes(&[0; 24]);
        let payload = payload.bytes(atom.as_bytes()).finish();
        let frame = self.write(owner, op, paper.number, payload);
        let reply = self.deliver(owner, frame);
        self.settle(owner, index, paper.apply(op, revision, atom), &reply);
    }

    fn settle(
        &mut self,
        owner: usize,
        index: usize,
        expected: Result<Checkpoint, Status>,
        reply: &Frame,
    ) {
        if reply.status == Status::Cancelled {
            return;
        }
        match expected {
            Ok(state) => {
                assert_eq!(reply.status, Status::Success, "seed {}", self.seed);
                let paper = &mut self.owners[owner].papers[index];
                paper.state = state;
                assert_eq!(decode_state(&reply.payload).unwrap(), paper.visible());
                self.committed += 1;
            }
            Err(status) => {
                assert_eq!(reply.status, status, "seed {}", self.seed);
                assert!(reply.payload.is_empty());
            }
        }
    }

    fn inspect(&mut self, owner: usize, index: usize) {
        self.query += 1;
        let paper = self.owners[owner].papers[index].clone();
        let mut frame = Frame::new(Op::Inspect, self.query, GENERATION);
        frame.session = self.owners[owner].token;
        frame.document = paper.number;
        let payload = Body::default().u64(paper.state.revision);
        frame.payload = payload.bytes(&[0; 24]).finish();
        let reply = self.call(frame.clone());
        assert_eq!(reply.status, Status::Success, "seed {}", self.seed);
        assert_eq!(decode_state(&reply.payload).unwrap(), paper.visible());
        assert_eq!(self.call(frame).status, Status::Conflict);
    }

    // A repeated number returns the first answer, or a refusal once it is forgotten or misused.
    fn repeat(&mut self, owner: usize) {
        let unconfirmed = &self.owners[owner].unconfirmed;
        if unconfirmed.is_empty() {
            return;
        }
        let index = self.rng.below(unconfirmed.len());
        let (frame, reply) = unconfirmed[index].clone();
        let mut changed = frame.clone();
        assert!(same(&self.call(frame), &reply), "seed {}", self.seed);
        changed.document ^= 1 << 40;
        assert_eq!(self.call(changed).status, Status::Conflict);
        let mut early = self.write(owner, Op::NewDocument, 0, Vec::new());
        early.request += 1;
        assert_eq!(self.call(early).status, Status::Conflict);
        if self.rng.one_in(2) {
            let mut confirm = Frame::new(Op::Confirm, reply.request, GENERATION);
            confirm.session = reply.session;
            self.hub.accept(confirm).unwrap();
            let forgotten = self.owners[owner]
                .unconfirmed
                .drain(..=index)
                .next_back()
                .unwrap();
            assert_eq!(self.call(forgotten.0).status, Status::CommitUnknown);
        }
    }

    fn turn(&mut self) {
        if self.owners.is_empty() || self.owners.len() < 3 && self.rng.one_in(20) {
            return self.open_session();
        }
        let owner = self.rng.below(self.owners.len());
        if self.owners[owner].unconfirmed.len() > 50 {
            return self.repeat(owner);
        }
        let count = self.owners[owner].papers.len();
        if count == 0 || count < 4 && self.rng.one_in(10) {
            return self.create(owner);
        }
        let index = self.rng.below(count);
        let fresh = self.owners[owner].papers[index].state == Checkpoint::default();
        match self.rng.below(8) {
            0 if fresh => self.restore(owner, index),
            0 | 1 => self.inspect(owner, index),
            2 | 3 => self.repeat(owner),
            _ => self.edit(owner, index),
        }
    }
}

#[test]
fn every_route_of_a_request_has_one_effect_and_one_answer() {
    let mut committed = 0;
    for seed in 0..seeds() {
        let mut host = Host::new(seed);
        for _ in 0..60 {
            host.turn();
        }
        for owner in 0..host.owners.len() {
            for index in 0..host.owners[owner].papers.len() {
                host.inspect(owner, index);
            }
        }
        committed += host.committed;
    }
    assert!(committed > seeds() as usize * 5);
}

fn noise(rng: &mut Rng, data: &mut Vec<u8>) {
    for _ in 0..1 + rng.below(3) {
        let at = rng.below(data.len());
        match rng.below(4) {
            0 => data[at] ^= 1 << rng.below(8),
            1 => data[at] = [0, 1, 127, 128, 255][rng.below(5)],
            2 => data.truncate(at.max(1)),
            _ => data.insert(at, rng.next() as u8),
        }
    }
}

/// Every operation the wire can read, so that a new one is tested without being named here.
fn operations() -> Vec<Op> {
    let all = (0..=u8::MAX).filter_map(|code| Op::decode(code).ok());
    // This one does what its body says, which includes starting programs and deleting files.
    #[cfg(feature = "isolation-probe")]
    let all = all.filter(|op| *op != Op::Probe);
    all.collect()
}

/// Writes the frame, without its body if the operation has none.
fn send(frame: &mut Frame, stream: &mut Vec<u8>) {
    if frame.write(stream).is_err() {
        frame.payload.clear();
        frame.write(stream).unwrap();
    }
}

fn request(rng: &mut Rng) -> Request {
    let text = rng.text();
    let command = match rng.below(5) {
        0 => Command::Type(text),
        1 => Command::Paste(vec![text]),
        2 => Command::Undo,
        3 => Command::SetFocused(true),
        _ => Command::Transaction(vec![
            Operation::InsertParagraph {
                before: None,
                text: text.clone(),
            },
            Operation::AddSheet { name: text },
        ]),
    };
    Request {
        basis: Basis::revision(rng.below(2) as u64),
        view: rng.one_in(2).then_some(1),
        command,
    }
}

fn question(rng: &mut Rng) -> Question {
    let query = match rng.below(4) {
        0 => Query::Info,
        1 => Query::Slides,
        2 => Query::Objects {
            first: rng.below(3),
            count: rng.below(3),
        },
        _ => Query::View(1),
    };
    Question {
        basis: Basis::revision(rng.below(2) as u64),
        query,
    }
}

/// `held` is the size of resource 1, which the worker already has.
fn body(rng: &mut Rng, held: u64) -> Vec<u8> {
    let resource = ResourceRef {
        id: 1,
        generation: 1,
        range: 0..held,
    };
    let inline = Body::default().u64(0);
    let mut body = match rng.below(8) {
        4 => return inline.bytes(&typed::encode(&request(rng))).finish(),
        5 => return inline.bytes(&typed::encode(&question(rng))).finish(),
        6 => return resource.encode(Body::default().u64(1)).finish(),
        7 => return resource.encode(Body::default()).finish(),
        0 => {
            let size = 8 + rng.below(64);
            return rng.bytes(size);
        }
        1 => vec![0; 8 * (1 + rng.below(5))],
        _ => words(rng),
    };
    if rng.one_in(2) {
        body.extend(rng.text().into_bytes());
    }
    body
}

fn package(rng: &mut Rng) -> Vec<u8> {
    static BLANK: OnceLock<Vec<u8>> = OnceLock::new();
    let blank = BLANK.get_or_init(|| {
        let mut session = eoc::Session::default();
        let format = eoc::FileFormat::Docx(eoc::Conformance::Transitional);
        let id = session.create(format).unwrap();
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        session.encode(&snapshot, eoc::SaveTarget::NewFile).unwrap()
    });
    let mut bytes = blank.clone();
    if rng.one_in(2) {
        noise(rng, &mut bytes);
    }
    bytes
}

/// Lends the worker an open file under number 1. The result keeps both ends open.
#[cfg(unix)]
fn lend(process: &mut Process, content: &[u8]) -> impl Sized + use<> {
    let path = std::env::temp_dir().join(format!("eoc-generated-{}", std::process::id()));
    std::fs::write(&path, content).unwrap();
    let mut options = std::fs::OpenOptions::new();
    let file = options.read(true).write(true).open(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let (host, worker) = std::os::unix::net::UnixStream::pair().unwrap();
    crate::unix::grant(&host, 1u128.to_le_bytes(), &file).unwrap();
    process.inbox = Some(crate::sandbox::Inbox::new(worker));
    (host, file)
}

/// A Windows worker without an inbox refuses the request before it uses the handle number.
#[cfg(windows)]
fn lend(_: &mut Process, _: &[u8]) {}

struct Closing<'a>(&'a Hub);

impl Drop for Closing<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.0.disconnect() {
            eprintln!("{error:?}");
        }
    }
}

impl Host {
    /// Sends one request on a document and returns its answer.
    fn desk(&mut self, op: Op, document: u64, payload: Vec<u8>) -> Frame {
        let frame = if op.class() == Class::Session {
            let frame = self.write(0, op, document, payload);
            self.owners[0].accepted += 1;
            frame
        } else {
            self.query += 1;
            let mut frame = Frame::new(op, self.query, GENERATION);
            frame.session = self.owners[0].token;
            frame.document = document;
            frame.payload = payload;
            frame
        };
        self.call(frame)
    }

    /// Runs the waiting jobs while another thread takes the answers, as in a real worker.
    fn finish(mut self) -> Vec<Frame> {
        let (hub, link, process) = (&self.hub, self.link, &mut self.process);
        std::thread::scope(|scope| {
            let reader = scope.spawn(move || {
                let mut found = Vec::new();
                while let Some(frame) = hub.next_output(link).unwrap() {
                    found.push(frame);
                }
                found
            });
            // A panic below has to end the reader too.
            let closing = Closing(hub);
            while let Some(job) = hub.try_job().unwrap() {
                step(hub, process, job).unwrap();
            }
            hub.drain().unwrap();
            drop(closing);
            reader.join().unwrap()
        })
    }

    /// The next frame of any operation, addressed and numbered as its class requires.
    fn next(&mut self, op: Op) -> Frame {
        let owner = &self.owners[0];
        let data = package(&mut self.rng);
        let mut resources = self.hub.resources.lock().unwrap();
        resources.store(owner.token, 1, 1, &data).unwrap();
        drop(resources);
        let request = match op.class() {
            Class::Process => self.opened + 1,
            Class::Session => owner.accepted + 1,
            Class::Query => self.query + 1,
            Class::Greeting | Class::Notice => 1 + self.rng.below(3) as u64,
        };
        let mut frame = Frame::new(op, request, GENERATION);
        if op.needs_session() || op.class() != Class::Process {
            frame.session = owner.token;
        }
        if op.needs_document() {
            frame.document = owner.papers[0].number;
        }
        frame.payload = body(&mut self.rng, data.len() as u64);
        frame
    }
}

#[test]
fn every_operation_answers_any_body_once_with_a_typed_status() {
    for op in operations() {
        if op.greeting() {
            continue;
        }
        let mut handled = 0;
        for seed in 0..seeds().div_ceil(3) {
            let label = format!("{op:?} seed {seed}");
            let mut host = Host::new(rng::mix(seed, &format!("{op:?}")));
            host.open_session();
            while host.owners[0].papers.is_empty() {
                host.create(0);
            }
            let mut frame = host.next(op);
            let _lent = op.takes_file().then(|| {
                frame.payload.extend(1u64.to_le_bytes());
                let content = package(&mut host.rng);
                lend(&mut host.process, &content)
            });
            let mut stream = Vec::new();
            send(&mut frame, &mut stream);
            let read = Frame::read(&mut stream.as_slice(), false).unwrap();
            assert!(same(&read, &frame), "{label}");
            if let Err(error) = host.hub.accept(read) {
                assert!(
                    matches!(error, Error::Corrupt | Error::ResourceLimit),
                    "{label}: {error:?}"
                );
                handled += 1;
                continue;
            }
            let mut answers = host.finish();
            // An accepted upload is answered with credit first and with its result at the end.
            answers.retain(|reply| !matches!(reply.op, Op::Event | Op::Chunk));
            if op.class() == Class::Notice {
                handled += 1;
                continue;
            }
            let [reply] = answers.as_slice() else {
                panic!("{label}: {answers:?}");
            };
            assert_eq!(reply.request, frame.request, "{label}");
            assert!(matches!(reply.op, Op::Credit) || reply.op == op, "{label}");
            assert_ne!(reply.status, Status::InternalError, "{label}");
            let routed = !matches!(reply.status, Status::InvalidHandle | Status::Unsupported);
            handled += u64::from(routed || cfg!(windows) && op.takes_file());
        }
        assert!(handled > 0, "{op:?} never got past its address");
    }
}

#[test]
fn damaged_requests_are_refused_or_end_the_link_with_a_typed_error() {
    for seed in 0..seeds() {
        let mut host = Host::new(seed);
        host.open_session();
        host.create(0);
        let session = host.owners[0].token;
        let mut stream = Vec::new();
        let mut choices = operations();
        choices.retain(|op| matches!(op.class(), Class::Session | Class::Query));
        for _ in 0..6 {
            let op = choices[host.rng.below(choices.len())];
            let mut frame = Frame::new(op, 1 + host.rng.below(4) as u64, GENERATION);
            frame.session = session;
            frame.document = 1;
            frame.payload = words(&mut host.rng);
            send(&mut frame, &mut stream);
        }
        noise(&mut host.rng, &mut stream);
        let mut input = stream.as_slice();
        let error = loop {
            let accepted = Frame::read(&mut input, false).and_then(|frame| host.hub.accept(frame));
            host.work();
            if let Err(error) = accepted {
                break error;
            }
        };
        assert!(
            matches!(error, Error::Corrupt | Error::ResourceLimit)
                || matches!(&error, Error::Io(end) if end.kind() == std::io::ErrorKind::UnexpectedEof),
            "seed {seed}: {error:?}"
        );
    }
}

// Message bodies are lists of 64-bit fields, so mostly small numbers reach the later checks.
fn words(rng: &mut Rng) -> Vec<u8> {
    let mut body = Body::default();
    for _ in 0..1 + rng.below(16) {
        body = body.u64(match rng.below(12) {
            0 => u64::MAX,
            1 => u64::from(u32::MAX),
            2 => rng.below(5000) as u64,
            3 => rng.next(),
            _ => rng.below(12) as u64,
        });
    }
    let mut bytes = body.finish();
    if rng.one_in(8) {
        bytes.truncate(8.max(rng.below(bytes.len())));
    }
    bytes
}

#[test]
fn every_accepted_message_decodes_to_the_same_value_after_encoding() {
    let mut accepted = [0; 5];
    for seed in 0..seeds() * 20 {
        let mut rng = Rng::new(seed);
        let bytes = words(&mut rng);
        if let Ok(event) = Event::decode(7, &bytes) {
            assert_eq!(
                Event::decode(7, &event.encode()).unwrap(),
                event,
                "seed {seed}"
            );
            accepted[0] += 1;
        }
        let mut status = Body::default();
        for index in 0..12 {
            status = status.u64(rng.below(if index < 9 { 5000 } else { 2 }) as u64);
        }
        let mut status = status.finish();
        let written = FileStatus::decode(&status).unwrap();
        assert_eq!(written.encode(), status, "seed {seed}");
        noise(&mut rng, &mut status);
        if let Ok(read) = FileStatus::decode(&status) {
            assert_eq!(read.encode(), status, "seed {seed}");
        }
        if let Ok(snapshot) = SessionSnapshot::decode(&bytes) {
            let again = SessionSnapshot::decode(&snapshot.encode()).unwrap();
            assert_eq!(again, snapshot, "seed {seed}");
            accepted[1] += 1;
        }
        if let Ok(command) = PlayCommand::decode(Fields(&bytes)) {
            let again = command.encode(Body::default()).finish();
            let again = PlayCommand::decode(Fields(&again)).unwrap();
            assert_eq!(again, command, "seed {seed}");
            accepted[2] += 1;
        }
        if let Ok(resource) = ResourceRef::decode(&mut Fields(&bytes)) {
            let again = resource.encode(Body::default()).finish();
            let again = ResourceRef::decode(&mut Fields(&again)).unwrap();
            assert_eq!(again, resource, "seed {seed}");
            accepted[3] += 1;
        }
        let (width, height) = (1 + rng.below(64) as u64, 1 + rng.below(64) as u64);
        let mut picture = Body::default();
        for value in [
            1, 1, 0, 0, 0, 0, 0, 0, width, height, 1, 0, 0, width, height,
        ] {
            picture = picture.u64(value);
        }
        let mut picture = picture.finish();
        assert!(FrameInfo::decode(&picture).is_ok());
        noise(&mut rng, &mut picture);
        if let Ok(info) = FrameInfo::decode(&picture) {
            assert_eq!(
                FrameInfo::decode(&info.encode()).unwrap(),
                info,
                "seed {seed}"
            );
            accepted[4] += 1;
        }
    }
    assert!(accepted.iter().all(|&count| count > 0), "{accepted:?}");
}

/// Counts what decodes. Such a value has to survive another trip unchanged.
fn survives<T: Wire>(bytes: &[u8], count: &mut u32) {
    if let Ok(value) = typed::decode::<T>(bytes) {
        let once = typed::encode(&value);
        let again = typed::decode::<T>(&once).unwrap();
        assert_eq!(typed::encode(&again), once);
        *count += 1;
    }
}

#[test]
fn every_accepted_request_and_answer_survives_another_trip() {
    let mut accepted = [0; 5];
    for seed in 0..seeds() * 50 {
        let mut rng = Rng::new(rng::mix(seed, "typed"));
        let mut bytes = match rng.below(4) {
            0 => typed::encode(&request(&mut rng)),
            1 => typed::encode(&question(&mut rng)),
            // Mostly zeros and ones, which are absent options, empty lists and first variants.
            _ => {
                let mut body = Body::default();
                for _ in 0..1 + rng.below(14) {
                    let top = [1, 2, 30][rng.below(3)];
                    body = body.u64(rng.below(top) as u64);
                }
                body.finish()
            }
        };
        if rng.one_in(3) {
            noise(&mut rng, &mut bytes);
        }
        survives::<Request>(&bytes, &mut accepted[0]);
        survives::<Question>(&bytes, &mut accepted[1]);
        survives::<Update>(&bytes, &mut accepted[2]);
        survives::<Answer>(&bytes, &mut accepted[3]);
        survives::<eoc::FileFormat>(&bytes, &mut accepted[4]);
    }
    assert!(accepted.iter().all(|&count| count > 0), "{accepted:?}");
}

#[test]
fn quotas_and_causes_decode_to_the_same_value_after_encoding() {
    let mut accepted = [0; 3];
    for seed in 0..seeds() * 5 {
        let mut rng = Rng::new(rng::mix(seed, "quotas"));
        let mut limits = Body::default();
        for quota in Quota::ALL {
            let ceiling = quota.ceiling();
            limits = limits.u64(match rng.below(24) {
                0 => ceiling + 1 + rng.below(3) as u64,
                1 => ceiling,
                _ => rng.next() % (ceiling + 1),
            });
        }
        let mut limits = limits.finish();
        let mut report = limits.clone();
        for index in 0..11 {
            let top = if index == 8 { 10 } else { 5000 };
            report.extend((rng.below(top) as u64).to_le_bytes());
        }
        if rng.one_in(2) {
            noise(&mut rng, &mut limits);
            noise(&mut rng, &mut report);
        }
        if let Ok(value) = decode_limits(&limits) {
            assert_eq!(encode_limits(Body::default(), &value).finish(), limits);
            accepted[0] += 1;
        }
        if let Ok((limits, report)) = decode_report(&report) {
            let again = decode_report(&encode_report(&limits, &report)).unwrap();
            assert_eq!(again, (limits, report), "seed {seed}");
            accepted[1] += 1;
        }
        let mut refusal = Frame::new(Op::OpenFile, 1, GENERATION);
        refusal.payload = words(&mut rng);
        if let Ok(cause) = decode_cause(&refusal) {
            refusal.payload = encode_cause(cause);
            assert_eq!(decode_cause(&refusal).unwrap(), cause, "seed {seed}");
            accepted[2] += 1;
        }
    }
    assert!(accepted.iter().all(|&count| count > 0), "{accepted:?}");
}

#[test]
fn every_accepted_frame_and_state_has_one_encoding() {
    for seed in 0..seeds() {
        let mut rng = Rng::new(seed);
        let mut hello = Frame::new(Op::Start, 1, 0);
        hello.session = 42;
        hello.hello = Some(local_handshake());
        let mut frame = Frame::new(Op::InsertAtom, rng.next(), GENERATION);
        frame.payload = rng.bytes(8);
        frame.payload.extend(rng.text().into_bytes());
        for (frame, first) in [(hello, true), (frame, false)] {
            let mut data = Vec::new();
            frame.write(&mut data).unwrap();
            if rng.one_in(2) {
                noise(&mut rng, &mut data);
            }
            let mut input = data.as_slice();
            if let Ok(frame) = Frame::read(&mut input, first) {
                let used = data.len() - input.len();
                let mut again = Vec::new();
                frame.write(&mut again).unwrap();
                assert_eq!(again, data[..used], "seed {seed}");
            }
        }
        let text = rng.text();
        let mut state = rng.next().to_le_bytes().to_vec();
        state.extend((1 + rng.below(MAX_ATOMS) as u16).to_le_bytes());
        state.extend(text.as_bytes());
        assert_eq!(decode_state(&state).unwrap().last, Some(text));
        noise(&mut rng, &mut state);
        if let Ok(value) = decode_state(&state) {
            let mut again = value.revision.to_le_bytes().to_vec();
            again.extend((value.count as u16).to_le_bytes());
            again.extend(value.last.unwrap_or_default().into_bytes());
            assert_eq!(again, state, "seed {seed}");
        }
    }
}

/// A well-formed edit whose IDs and positions often fit the document.
fn operation(
    rng: &mut Rng,
    app: DocumentApp,
    objects: &[ObjectInfo],
    slides: &[SlideId],
) -> Operation {
    let id = match objects.len() {
        0 => ObjectId::from_value(rng.below(500) as u64),
        count if rng.one_in(8) => ObjectId::from_value(count as u64),
        count => objects[rng.below(count)].id,
    };
    let slide = match slides.len() {
        0 => SlideId::from_value(rng.below(500) as u64),
        count => slides[rng.below(count)],
    };
    let cell = CellAddress {
        table: id,
        row: rng.below(9) as u32,
        column: rng.below(9) as u32,
    };
    let (small, text) = (rng.below(12), rng.text());
    let author = "A".to_owned();
    let kind = match app {
        _ if rng.one_in(8) => rng.below(12),
        DocumentApp::Doc => rng.below(4),
        DocumentApp::Table => 4 + rng.below(4),
        DocumentApp::Show => 8 + rng.below(4),
    };
    match kind {
        0 => Operation::ReplaceText {
            target: EditTarget::Object(id),
            bytes: 0..small / 9,
            text,
        },
        1 => Operation::InsertParagraph {
            before: rng.one_in(2).then_some(id),
            text,
        },
        2 => Operation::RemoveObject(id),
        3 => Operation::MoveObject {
            object: id,
            to: rng.below(objects.len() + 1),
        },
        4 => Operation::SetCell {
            cell,
            value: CellValue::Formula(if rng.one_in(3) { text } else { "=1+2".into() }),
        },
        5 => Operation::SetCell {
            cell,
            value: CellValue::Number(small as f64),
        },
        6 => Operation::MergeCells(CellRange {
            table: id,
            first_row: cell.row,
            first_column: cell.column,
            row_count: 2,
            column_count: 3,
        }),
        7 => Operation::AddSheet { name: text },
        8 => Operation::InsertComment(Comment {
            target: CommentTarget::Slide {
                slide,
                x_emu: -1,
                y_emu: 1,
            },
            author,
            created_unix_ms: 0,
            text,
        }),
        9 => Operation::InsertDrawing {
            slide: Some(slide),
            frame: SlideRect {
                left_emu: 0,
                top_emu: 0,
                width_emu: 9_525 * (1 + small as u64),
                height_emu: 9_525,
            },
            figure: if rng.one_in(3) {
                Figure::Picture {
                    bytes: rng.bytes(small),
                    crop: Default::default(),
                    alt_text: text,
                }
            } else {
                Figure::TextBox(text)
            },
        },
        10 => Operation::InsertSlide {
            at: rng.below(slides.len() + 1),
        },
        _ => Operation::MoveSlide {
            slide,
            to: rng.below(slides.len().max(1)),
        },
    }
}

#[test]
fn damaged_edits_and_questions_get_a_typed_answer_and_leave_a_readable_document() {
    let (mut committed, mut refused) = (0, 0);
    for seed in 0..seeds() {
        let mut rng = Rng::new(rng::mix(seed, "desk"));
        let mut host = Host::new(seed);
        host.open_session();
        let app = [DocumentApp::Doc, DocumentApp::Table, DocumentApp::Show][rng.below(3)];
        let format = typed::encode(&app.default_format());
        let frame = host.write(0, Op::CreateDocument, 0, format);
        let document = host.call(frame).document;
        host.owners[0].accepted += 1;
        let mut revision = 0;
        for _ in 0..12 {
            let read = |host: &mut Host, query| {
                let basis = Basis::revision(revision);
                let question = typed::encode(&Question { basis, query });
                let payload = Body::default().u64(0).bytes(&question).finish();
                let reply = host.desk(Op::Ask, document, payload);
                assert_eq!(reply.status, Status::Success, "seed {seed}");
                typed::decode::<Answer>(&reply.payload[8..]).unwrap()
            };
            let count = usize::MAX;
            let Answer::Objects(objects) = read(&mut host, Query::Objects { first: 0, count })
            else {
                panic!("seed {seed}");
            };
            let Answer::Slides(slides) = read(&mut host, Query::Slides) else {
                panic!("seed {seed}");
            };
            let slides: Vec<_> = slides.iter().map(|slide| slide.id).collect();
            let basis = Basis::revision(revision);
            let (op, data) = if rng.one_in(4) {
                let target = objects.first().map(|object| EditTarget::Object(object.id));
                let query = target.map_or(Query::Changes, Query::Text);
                (Op::Ask, typed::encode(&Question { basis, query }))
            } else {
                let steps = 1 + rng.below(3);
                let steps: Vec<_> = (0..steps)
                    .map(|_| operation(&mut rng, app, &objects, &slides))
                    .collect();
                let command = match rng.below(6) {
                    0 => Command::Undo,
                    1 => Command::Redo,
                    _ => Command::Transaction(steps),
                };
                let view = None;
                let request = Request {
                    basis,
                    view,
                    command,
                };
                (Op::Apply, typed::encode(&request))
            };
            let mut payload = Body::default().u64(0).bytes(&data).finish();
            if rng.one_in(3) {
                noise(&mut rng, &mut payload);
                payload.resize(payload.len().max(8), 0);
            }
            let reply = host.desk(op, document, payload);
            assert_ne!(reply.status, Status::InternalError, "{op:?} seed {seed}");
            if reply.status != Status::Success {
                decode_cause(&reply).unwrap();
                refused += 1;
            } else if op == Op::Apply {
                revision = typed::decode::<Update>(&reply.payload)
                    .unwrap()
                    .version
                    .revision;
                committed += 1;
            }
        }
    }
    assert!(
        committed > seeds() && refused > seeds(),
        "{committed} {refused}"
    );
}
