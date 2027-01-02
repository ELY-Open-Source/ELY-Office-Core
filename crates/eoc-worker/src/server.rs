use std::io::{self, IsTerminal, Read};
use std::process::ExitCode;
use std::sync::Arc;
use std::thread;
#[cfg(windows)]
use std::time::Duration;
use std::time::Instant;

use eoc::model::tasks::{Queue, TaskSpec};
use eoc::model::{Model, ModelError, Object};
use eoc::{NegotiationError, Session};

use crate::hub::{End, Hub, Job};
use crate::launch::random_id;
use crate::priority::Background;
use crate::process::{Output, Process};
use crate::sandbox::{self, Inbox};
#[cfg(unix)]
use crate::unix::{self, Channel};
#[cfg(windows)]
use crate::windows::{self, Channel};
use crate::wire::{Frame, MAX_FRAME_BYTES, Op, Status};
use crate::{Error, Handshake, local_handshake};

fn self_check() -> Result<(), ModelError> {
    let mut session = Session::default();
    let id = session.add_document(Model::default(), None)?;
    let document = session.document(id)?;
    let empty = document.snapshot()?;
    let edit = document.edit(empty.version(), |draft| {
        draft.insert(Object::Paragraph("1".into()))?;
        Ok(())
    })?;
    let back = document.undo(edit.version())?;
    if edit.changes().inserted.len() != 1
        || edit.model().order().len() != 1
        || !empty.model().order().is_empty()
        || !back.model().order().is_empty()
        || back.content_id() != empty.content_id()
        || document.is_modified()?
    {
        return Err(ModelError::InternalError);
    }
    session.close(id)
}

fn negotiate(request: &Frame, key: u128) -> Result<Handshake, Status> {
    if key == 0 || request.session != key {
        return Err(Status::Unauthorized);
    }
    if !request.op.greeting()
        || request.request != 1
        || request.status != Status::Success
        || (request.generation != 0) != (request.op == Op::Resume)
        || request.document != 0
    {
        return Err(Status::Corrupt);
    }
    let offer = request.hello.ok_or(Status::Corrupt)?;
    let local = local_handshake();
    let agreed = local.negotiate(offer).map_err(|e| match e {
        NegotiationError::VersionMismatch => Status::VersionMismatch,
        NegotiationError::ResourceLimit => Status::ResourceLimit,
    })?;
    if agreed.max_message_bytes < MAX_FRAME_BYTES as u32
        || agreed.max_in_flight_bytes < local.max_in_flight_bytes
    {
        return Err(Status::ResourceLimit);
    }
    let required = match request.op {
        Op::Standby => Handshake::TAKEOVER,
        Op::Batch => Handshake::BATCH,
        Op::Resume => Handshake::RECONNECT,
        _ => 0,
    };
    if agreed.features & required != required {
        return Err(Status::Unsupported);
    }
    Ok(agreed)
}

/// Checks a later link against the process it claims to continue.
fn resume(request: &Frame, key: u128, hub: &Hub) -> Result<Handshake, Status> {
    let agreed = negotiate(request, key)?;
    let (generation, first) = hub.session_terms().map_err(|_| Status::InternalError)?;
    if request.op != Op::Resume {
        return Err(Status::Corrupt);
    }
    if generation == 0 || request.generation != generation {
        return Err(Status::InvalidHandle);
    }
    if first != Some(agreed) {
        return Err(Status::VersionMismatch);
    }
    Ok(agreed)
}

fn initialize(first: Op, confined: io::Result<()>) -> Result<Option<Background>, Status> {
    confined.map_err(|error| {
        eprintln!(
            "stage=sandbox kind={:?} os={:?}",
            error.kind(),
            error.raw_os_error()
        );
        Status::NotIsolated
    })?;
    let background = if first == Op::Standby {
        Some(Background::enter().map_err(|error| {
            eprintln!(
                "stage=priority kind={:?} os={:?}",
                error.kind(),
                error.raw_os_error()
            );
            Status::InternalError
        })?)
    } else {
        None
    };
    self_check().map_err(|error| {
        eprintln!("stage=model error={error:?}");
        Status::InternalError
    })?;
    Ok(background)
}

/// The private stream from the parent. It outlives every link and brings replacements.
struct Lifeline {
    parent: u32,
    #[cfg(unix)]
    socket: std::os::unix::net::UnixStream,
}

impl Lifeline {
    fn next(&mut self) -> io::Result<Option<(Channel, u128)>> {
        #[cfg(windows)]
        {
            let mut message = [0; 24];
            match io::stdin().lock().read_exact(&mut message) {
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                result => result?,
            }
            let (key, handle) = message.split_at(16);
            let word = |bytes: &[u8]| {
                <[u8; 8]>::try_from(bytes).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))
            };
            let channel = windows::adopt(u64::from_le_bytes(word(handle)?), self.parent)?;
            let key = u128::from(u64::from_le_bytes(word(&key[8..])?)) << 64
                | u128::from(u64::from_le_bytes(word(&key[..8])?));
            Ok(Some((channel, key)))
        }
        #[cfg(unix)]
        Ok(unix::adopt(&self.socket, self.parent)?
            .map(|(channel, key)| (channel, u128::from_le_bytes(key))))
    }
}

enum Ending {
    /// The host may bring another link.
    Lost(Error),
    /// The greeting was refused and answered.
    Refused(Status),
}

fn send(hub: &Hub, mut channel: Channel, link: u64) {
    while let Ok(Some(frame)) = hub.next_output(link) {
        if let Err(error) = frame.write(&mut channel) {
            eprintln!("stage=send op={:?} error={error:?}", frame.op);
            return;
        }
    }
}

/// Ends the worker's side of a link and a write that the host does not read.
/// The host has to see the end, even if it reads nothing and the process lives on.
#[cfg(unix)]
fn break_off(channel: &Channel, _ended: impl Fn() -> bool) -> io::Result<()> {
    // On macOS a blocked write also outlives the peer's shutdown, so this side must not wait for it.
    channel.close()
}

#[cfg(windows)]
fn break_off(channel: &Channel, ended: impl Fn() -> bool) -> io::Result<()> {
    while !ended() {
        channel.cancel()?;
        thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}

/// Serves one link until it ends. A host that breaks the protocol loses the link, while the work
/// the worker has accepted goes on and its answers wait for the next link.
fn receive(hub: &Arc<Hub>, mut channel: Channel, key: u128, first: bool) -> Result<Ending, Error> {
    let greeting = match Frame::read(&mut channel, true) {
        Err(error @ Error::Io(_)) => return Ok(Ending::Lost(error)),
        result => result?,
    };
    let checked = if first {
        match greeting.op {
            Op::Resume => Err(Status::Corrupt),
            _ => negotiate(&greeting, key),
        }
    } else {
        resume(&greeting, key, hub)
    };
    let mut reply = Frame::new(greeting.op, greeting.request, 0);
    let agreed = match checked {
        Ok(agreed) => agreed,
        Err(status) => {
            reply.status = status;
            reply.hello = Some(local_handshake());
            reply.write(&mut channel)?;
            return Ok(Ending::Refused(status));
        }
    };
    let output = channel.try_clone()?;
    let link = if first {
        hub.connect(greeting.op, agreed)?
    } else {
        reply.hello = Some(agreed);
        reply.generation = greeting.generation;
        hub.reconnect(reply)?
    };
    let sender = thread::Builder::new().name("eoc-send".into()).spawn({
        let hub = Arc::clone(hub);
        move || send(&hub, output, link)
    })?;
    let ending = loop {
        match Frame::read(&mut channel, false).and_then(|frame| hub.accept(frame)) {
            Ok(()) => {}
            Err(error @ (Error::Io(_) | Error::Corrupt | Error::ResourceLimit)) => {
                if !matches!(error, Error::Io(_)) {
                    eprintln!("stage=link_broken code={:?}", Status::of(&error));
                }
                break Ending::Lost(error);
            }
            Err(error) => return Err(error),
        }
    };
    hub.disconnect()?;
    break_off(&channel, || sender.is_finished())?;
    sender.join().map_err(|_| Error::InternalError)?;
    Ok(ending)
}

fn listen(hub: &Arc<Hub>, mut lifeline: Lifeline, channel: Channel, key: u128) -> End {
    let mut link = (channel, key);
    let mut first = true;
    loop {
        let lost = match receive(hub, link.0, link.1, first) {
            Ok(Ending::Lost(error)) => error,
            Ok(Ending::Refused(status)) if first => return End::Refused(status),
            Ok(Ending::Refused(status)) => {
                eprintln!("stage=resume status={status:?}");
                Error::Io(io::ErrorKind::ConnectionReset.into())
            }
            Err(error) => return error.into(),
        };
        if hub
            .session_terms()
            .is_ok_and(|(generation, _)| generation == 0)
        {
            return lost.into();
        }
        link = match lifeline.next() {
            Ok(Some(next)) => next,
            Ok(None) => return lost.into(),
            Err(error) => return Error::Io(error).into(),
        };
        first = false;
    }
}

/// Runs one job. Returns the final status once the host asked the worker to stop.
pub(super) fn step(hub: &Hub, process: &mut Process, job: Job) -> Result<Option<Status>, Error> {
    let (request, link, watch) = match job {
        Job::Run {
            request,
            link,
            watch,
        } => (request, link, watch),
        Job::Release {
            frame,
            view,
            picture,
        } => {
            process.release(&frame, view, picture);
            return Ok(None);
        }
        Job::LinkLost => {
            process.forget_frames();
            return Ok(None);
        }
    };
    let mut reply = Frame::new(request.op, request.request, process.generation);
    if !matches!(request.op, Op::OpenSession | Op::CloseSession) {
        reply.session = request.session;
        reply.document = request.document;
    }
    let mut output = Output {
        watch,
        ..Output::default()
    };
    let work = || process.handle(&request, &mut reply, &mut output);
    let result = hub
        .scheduler
        .enter(TaskSpec::new(Queue::Standard), work)
        .unwrap_or_else(|error| {
            eprintln!("stage=request_slot error={error:?}");
            Err(Error::InternalError.into())
        });
    let status = hub.finish(&request, link, result, reply, output)?;
    if status != Status::Success {
        eprintln!("stage={:?} status={status:?}", request.op);
    } else if request.op == Op::Shutdown {
        hub.drain()?;
        return Ok(Some(status));
    }
    Ok(None)
}

fn execute(hub: &Hub, process: &mut Process) -> Result<Status, Error> {
    loop {
        if let Some(status) = step(hub, process, hub.next_job()?)? {
            return Ok(status);
        }
    }
}

fn serve(lifeline: Lifeline, channel: Channel, inbox: Inbox, key: u128) -> Result<Status, Error> {
    let started = Instant::now();
    // Some systems confine only the calling thread and those it starts later.
    let confined = sandbox::confine();
    let hub = Arc::new(Hub::new());
    // Started before the idle priority is entered, so only this thread runs in the background.
    thread::Builder::new().name("eoc-receive".into()).spawn({
        let hub = Arc::clone(&hub);
        move || {
            let end = listen(&hub, lifeline, channel, key);
            hub.stop(end);
        }
    })?;
    let first = match hub.wait_greeting() {
        Ok(greeting) => greeting,
        Err(End::Refused(status)) => return Ok(status),
        Err(End::Failed(error)) => return Err(error),
    };
    let (_, agreed) = hub.session_terms()?;
    let agreed = agreed.ok_or(Error::InternalError)?;
    let mut reply = Frame::new(first, 1, 0);
    let background = match initialize(first, confined) {
        Ok(background) => background,
        Err(status) => {
            reply.status = status;
            reply.hello = Some(local_handshake());
            hub.reply(reply)?;
            hub.drain()?;
            return Ok(status);
        }
    };
    let mut process = Process::new(
        random_id()?,
        agreed.features,
        first == Op::Batch,
        background,
        Arc::clone(&hub.resources),
        hub.scheduler.clone(),
    );
    process.inbox = Some(inbox);
    hub.activate(process.generation)?;
    reply.hello = Some(agreed);
    reply.generation = process.generation;
    eprintln!("stage=ready elapsed_us={}", started.elapsed().as_micros());
    hub.reply(reply)?;
    execute(&hub, &mut process)
}

#[cfg(windows)]
fn inherited(parent_pid: u32) -> io::Result<Channel> {
    let client = windows::take_output()?;
    windows::verify_client(&client, parent_pid)?;
    Channel::new(client)
}

fn bootstrap() -> Result<Status, Error> {
    if std::env::args_os().len() != 1 || io::stdin().is_terminal() || io::stdout().is_terminal() {
        return Err(Error::Unauthorized);
    }
    #[cfg(windows)]
    let mut input = io::stdin().lock();
    #[cfg(unix)]
    let mut input = {
        use std::os::fd::AsFd;
        unix::socket(io::stdin().as_fd().try_clone_to_owned()?)?
    };
    let mut pid = [0; 4];
    let mut key = [0; 16];
    input.read_exact(&mut pid)?;
    input.read_exact(&mut key)?;
    let parent = u32::from_le_bytes(pid);
    #[cfg(windows)]
    let (lifeline, channel, inbox) = {
        drop(input);
        (Lifeline { parent }, inherited(parent)?, Inbox)
    };
    #[cfg(unix)]
    let (lifeline, channel, inbox) = {
        let channel = unix::inherited(parent)?;
        let (files, name) = unix::adopt(&input, parent)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        if name != key {
            return Err(Error::Unauthorized);
        }
        let lifeline = Lifeline {
            parent,
            socket: input,
        };
        (lifeline, channel, Inbox::new(files.into_socket()))
    };
    serve(lifeline, channel, inbox, u128::from_le_bytes(key))
}

pub fn run() -> ExitCode {
    let status = match bootstrap() {
        Ok(status) => status,
        Err(Error::Io(error)) => {
            eprintln!(
                "stage=transport kind={:?} os={:?}",
                error.kind(),
                error.raw_os_error()
            );
            return ExitCode::FAILURE;
        }
        Err(Error::Unauthorized) => Status::Unauthorized,
        Err(Error::Corrupt) => Status::Corrupt,
        Err(Error::ResourceLimit) => Status::ResourceLimit,
        Err(error) => {
            eprintln!("stage=bootstrap error={error:?}");
            Status::InternalError
        }
    };
    eprintln!("stage=exit status={status:?}");
    ExitCode::from(status as u8)
}

#[cfg(all(test, target_os = "linux"))]
#[path = "../tests/common/memory.rs"]
mod memory;

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use super::*;
    use crate::codec::Body;
    use crate::typed;
    use crate::wire::CHUNK_BYTES;
    use eoc::desk::{Answer, Basis, Command, Operation, Query, Question, Request};
    use eoc::model::memory::Category;
    use eoc::render::Viewport;
    use eoc::{Conformance, FileFormat, Layout};
    #[cfg(target_os = "linux")]
    use zeroize::Zeroizing;

    #[test]
    fn handshake_requires_the_bootstrap_key_and_clean_initial_state() {
        let mut request = Frame::new(Op::Start, 1, 0);
        request.hello = Some(local_handshake());
        assert_eq!(negotiate(&request, 0), Err(Status::Unauthorized));
        request.session = 42;
        assert_eq!(negotiate(&request, 43), Err(Status::Unauthorized));
        assert_eq!(negotiate(&request, 42), Ok(local_handshake()));
        request.generation = 1;
        assert_eq!(negotiate(&request, 42), Err(Status::Corrupt));
        request.generation = 0;
        request.document = 3;
        assert_eq!(negotiate(&request, 42), Err(Status::Corrupt));
        request.document = 0;
        request.request = 2;
        assert_eq!(negotiate(&request, 42), Err(Status::Corrupt));
        request.request = 1;
        request.status = Status::Unauthorized;
        assert_eq!(negotiate(&request, 42), Err(Status::Corrupt));
        request.status = Status::Success;
        request.op = Op::Resume;
        assert_eq!(negotiate(&request, 42), Err(Status::Corrupt));
    }

    #[test]
    fn a_later_link_must_name_the_running_process_and_the_agreed_terms() {
        let local = local_handshake();
        let hub = Hub::new();
        let mut request = Frame::new(Op::Resume, 1, 9);
        request.session = 42;
        request.hello = Some(local);
        assert_eq!(resume(&request, 42, &hub), Err(Status::InvalidHandle));
        hub.connect(Op::Start, local).unwrap();
        hub.activate(9).unwrap();
        assert_eq!(resume(&request, 42, &hub), Ok(local));
        assert_eq!(resume(&request, 41, &hub), Err(Status::Unauthorized));
        request.generation = 8;
        assert_eq!(resume(&request, 42, &hub), Err(Status::InvalidHandle));
        request.generation = 9;
        let mut fewer = local;
        fewer.features &= !Handshake::EVENTS;
        request.hello = Some(fewer);
        assert_eq!(resume(&request, 42, &hub), Err(Status::VersionMismatch));
        let mut old = local;
        old.protocol = 1;
        request.hello = Some(old);
        assert_eq!(resume(&request, 42, &hub), Err(Status::VersionMismatch));
    }

    struct Bench {
        hub: Arc<Hub>,
        process: Process,
        link: u64,
    }

    impl Bench {
        fn new() -> Self {
            let local = local_handshake();
            let hub = Arc::new(Hub::new());
            let link = hub.connect(Op::Start, local).unwrap();
            hub.activate(9).unwrap();
            let resources = Arc::clone(&hub.resources);
            let process = Process::new(
                9,
                local.features,
                false,
                None,
                resources,
                hub.scheduler.clone(),
            );
            Self { hub, process, link }
        }

        fn send(&mut self, frame: Frame) -> Frame {
            self.hub.accept(frame).unwrap();
            self.run();
            loop {
                let next = self.hub.next_output(self.link).unwrap().unwrap();
                if next.op != Op::Event {
                    return next;
                }
            }
        }

        fn run(&mut self) {
            while let Some(job) = self.hub.try_job().unwrap() {
                step(&self.hub, &mut self.process, job).unwrap();
            }
        }

        fn session(&mut self, request: u64) -> u128 {
            let reply = self.send(Frame::new(Op::OpenSession, request, 9));
            assert_eq!(reply.status, Status::Success);
            reply.session
        }

        /// How many objects the document has at revision 0 or after one write.
        fn count(&mut self, session: u128, document: u64, request: u64, revision: u64) -> Frame {
            self.send(count(session, document, request, revision))
        }
    }

    fn message(op: Op, lane: (u128, u64), request: u64, data: &[u8]) -> Frame {
        let mut frame = Frame::new(op, request, 9);
        (frame.session, frame.document) = lane;
        frame.payload = Body::cleared().u64(0).bytes(data).finish();
        frame
    }

    fn count(session: u128, document: u64, request: u64, revision: u64) -> Frame {
        let question = Question {
            basis: Basis::revision(revision),
            query: Query::Info,
        };
        let data = typed::encode(&question);
        message(Op::Ask, (session, document), request, &data)
    }

    fn objects(reply: &Frame) -> usize {
        assert_eq!(reply.status, Status::Success);
        match typed::decode(&reply.payload[8..]).unwrap() {
            Answer::Info(info) => info.objects,
            other => panic!("{other:?}"),
        }
    }

    fn apply(lane: (u128, u64), request: u64, revision: u64, command: Command) -> Frame {
        let data = typed::encode_cleared(&Request {
            basis: Basis::revision(revision),
            view: (!matches!(command, Command::Transaction(_))).then_some(5),
            command,
        });
        message(Op::Apply, lane, request, &data)
    }

    fn insert(session: u128, document: u64, request: u64, revision: u64, text: &str) -> Frame {
        let command = Command::Transaction(vec![Operation::InsertParagraph {
            before: None,
            text: text.to_owned(),
        }]);
        apply((session, document), request, revision, command)
    }

    fn create(session: u128, request: u64) -> Frame {
        let mut frame = Frame::new(Op::CreateDocument, request, 9);
        frame.session = session;
        frame.payload = typed::encode(&FileFormat::Docx(Conformance::Transitional));
        frame
    }

    /// Commands that give view 5 a window of 320 by 200 pixels.
    fn window() -> [Command; 2] {
        let side = std::num::NonZeroU64::new(9_525_000).unwrap();
        let layout = Layout {
            content_width_emu: side,
            content_height_emu: side,
        };
        let viewport = Viewport::new(320, 200, 1., 1.).unwrap();
        [Command::AttachView(layout), Command::SetViewport(viewport)]
    }

    #[test]
    fn invalid_requests_never_create_documents_or_revoke_access() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let mut foreign = create(session, 1);
        foreign.generation = 8;
        assert_eq!(bench.send(foreign).status, Status::InvalidHandle);
        let reply = bench.send(create(session ^ 1, 1));
        assert_eq!((reply.status, reply.document), (Status::InvalidHandle, 0));
        assert_eq!(bench.send(create(session, 2)).status, Status::Conflict);
        let reply = bench.send(create(session, 1));
        assert_eq!((reply.status, reply.document), (Status::Success, 1));
        let again = bench.send(create(session, 1));
        assert_eq!((again.status, again.document), (Status::Success, 1));
        let mut close = Frame::new(Op::CloseSession, 2, 9);
        close.session = session;
        assert_eq!(bench.send(close.clone()).status, Status::Conflict);
        close.request = 3;
        close.document = 1;
        assert_eq!(bench.send(close).status, Status::Corrupt);
        assert_eq!(bench.count(session, 1, 1, 0).status, Status::Success);
        assert_eq!(bench.count(session, 2, 2, 0).status, Status::InvalidHandle);
    }

    #[test]
    fn malformed_edits_never_mutate_or_reuse_an_accepted_request_number() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        let untouched = bench.count(session, document, 1, 0).payload.clone();
        let whole = insert(session, document, 2, 0, "x").payload.clone();
        let longer = [whole.as_slice(), &[0]].concat();
        let mut number = 1;
        for (op, payload) in [
            (Op::Apply, Vec::new()),
            (Op::Apply, vec![2; 8]),
            (Op::Apply, whole[..whole.len() - 1].to_vec()),
            (Op::Apply, longer),
            (Op::CreateDocument, vec![0xff; 8]),
        ] {
            number += 1;
            let mut frame = Frame::new(op, number, 9);
            frame.session = session;
            frame.document = if op == Op::Apply { document } else { 0 };
            frame.payload = payload;
            let reply = bench.send(frame);
            assert_eq!(reply.status, Status::Corrupt);
            assert!(reply.payload.is_empty());
            let reused = insert(session, document, number, 0, "x");
            assert_eq!(bench.send(reused).status, Status::Conflict);
        }
        let mut short = count(session, document, 2, 0);
        short.payload.pop();
        assert_eq!(bench.send(short).status, Status::Corrupt);
        assert_eq!(
            bench.count(session, document, 2, 0).status,
            Status::Conflict
        );
        assert_eq!(bench.count(session, document, 3, 0).payload, untouched);
    }

    #[test]
    fn a_repeated_write_answers_once_more_without_running_again() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        let blank = bench.count(session, document, 1, 0);
        let write = insert(session, document, 2, 0, "x");
        let first = bench.send(write.clone());
        assert_eq!(first.status, Status::Success);
        let second = bench.send(write.clone());
        assert_eq!(second.payload, first.payload);
        let once = bench.count(session, document, 2, 1);
        assert_eq!(objects(&once), objects(&blank) + 1);
        let mut confirm = Frame::new(Op::Confirm, 2, 9);
        confirm.session = session;
        bench.hub.accept(confirm).unwrap();
        assert_eq!(bench.send(write).status, Status::CommitUnknown);
        let still = bench.count(session, document, 3, 1);
        assert_eq!(still.payload, once.payload);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_key_leaves_the_memory_of_the_worker_with_its_request() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        for (round, size) in [(0, 1), (1, 100_000)] {
            let first = round * 3 + 1;
            let mut blank = create(session, first);
            blank.payload = typed::encode(&FileFormat::Xlsx(Conformance::Transitional));
            let document = bench.send(blank).document;
            let question = Question {
                basis: Basis::revision(0),
                query: Query::Objects { first: 0, count: 1 },
            };
            let lane = (session, document);
            let data = typed::encode(&question);
            let reply = bench.send(message(Op::Ask, lane, round * 2 + 1, &data));
            let Answer::Objects(objects) = typed::decode(&reply.payload[8..]).unwrap() else {
                panic!("{reply:?}");
            };
            for (step, protect) in [(1, true), (2, false)] {
                let (key, trace) = memory::key(10 + 2 * round as u8 + u8::from(protect));
                assert!(trace.found());
                let sheet = objects[0].id;
                let lock = Operation::ProtectSheet {
                    sheet,
                    protect,
                    key: Some(key),
                };
                let command = Command::Transaction(if protect {
                    vec![memory::padding(sheet, size), lock]
                } else {
                    vec![lock]
                });
                let mut frame = apply(lane, first + step, step - 1, command);
                if size > CHUNK_BYTES && protect {
                    // What is too large for a frame comes as an upload.
                    let data = Zeroizing::new(frame.payload[8..].to_vec());
                    let (upload, whole) = (round * 2 + 2, data.len() as u64);
                    let offer = body(Op::Share, (session, 0), upload, &[7, 1, whole]);
                    bench.hub.accept(offer).unwrap();
                    for (at, part) in data.chunks(CHUNK_BYTES).enumerate() {
                        bench.hub.next_output(bench.link).unwrap().unwrap();
                        let mut chunk = Frame::new(Op::Chunk, upload, 9);
                        chunk.session = session;
                        let offset = (at * CHUNK_BYTES) as u64;
                        chunk.payload = Body::cleared().u64(offset).bytes(part).finish();
                        bench.hub.accept(chunk).unwrap();
                    }
                    let shared = bench.hub.next_output(bench.link).unwrap().unwrap();
                    assert_eq!((shared.op, shared.status), (Op::Share, Status::Success));
                    frame = body(Op::Apply, lane, first + step, &[1, 7, 1, 0, whole]);
                } else if size > CHUNK_BYTES {
                    continue;
                }
                // The second request has the wrong key.
                let expected = if protect {
                    Status::Success
                } else {
                    Status::InvalidPassword
                };
                assert_eq!(bench.send(frame).status, expected);
                let mut withdraw = body(Op::Withdraw, (session, 0), 0, &[7, 1]);
                withdraw.document = 0;
                bench.hub.accept(withdraw).unwrap();
                let mut confirm = Frame::new(Op::Confirm, first + step, 9);
                confirm.session = session;
                bench.hub.accept(confirm).unwrap();
                assert!(trace.vanishes(), "{round} {protect}");
            }
        }
    }

    #[test]
    fn a_waiting_write_can_be_cancelled_and_keeps_that_result() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        let write = insert(session, document, 2, 0, "x");
        bench.hub.accept(write.clone()).unwrap();
        let mut cancel = Frame::new(Op::Cancel, 2, 9);
        cancel.session = session;
        cancel.payload = 1_u64.to_le_bytes().to_vec();
        bench.hub.accept(cancel).unwrap();
        bench.run();
        let reply = bench.hub.next_output(bench.link).unwrap().unwrap();
        assert_eq!((reply.op, reply.status), (Op::Apply, Status::Cancelled));
        assert_eq!(bench.send(write).status, Status::Cancelled);
        assert_eq!(bench.count(session, document, 1, 0).status, Status::Success);
    }

    #[test]
    fn a_host_that_exceeds_the_agreed_window_ends_the_link() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        for request in 1..=u64::from(crate::MAX_IN_FLIGHT) {
            let frame = count(session, document, request, 0);
            bench.hub.accept(frame).unwrap();
        }
        let extra = count(session, document, 99, 0);
        assert!(matches!(bench.hub.accept(extra), Err(Error::ResourceLimit)));
    }

    #[cfg(windows)]
    fn pair() -> (Channel, Channel) {
        let name = random_id().unwrap().to_le_bytes();
        let (host, worker) = windows::endpoints(name).unwrap();
        (Channel::new(host).unwrap(), Channel::new(worker).unwrap())
    }

    #[cfg(unix)]
    fn pair() -> (Channel, Channel) {
        let (host, worker) = std::os::unix::net::UnixStream::pair().unwrap();
        (Channel::new(host).unwrap(), Channel::new(worker).unwrap())
    }

    fn greeting() -> Frame {
        let mut hello = Frame::new(Op::Resume, 1, 9);
        hello.session = 7;
        hello.hello = Some(local_handshake());
        hello
    }

    #[test]
    fn a_broken_frame_ends_the_link_and_keeps_every_accepted_write() {
        let mut short = Frame::new(Op::Release, 1, 9);
        short.payload = vec![0; 8];
        let mut release = Vec::new();
        short.write(&mut release).unwrap();
        for broken in [release, vec![0xff; 80]] {
            let mut bench = Bench::new();
            let session = bench.session(2);
            let document = bench.send(create(session, 1)).document;
            let blank = objects(&bench.count(session, document, 1, 0));
            bench.hub.disconnect().unwrap();
            let write = insert(session, document, 2, 0, "x");
            let (mut host, worker) = pair();
            // A worker holds its first link as standard output too, which must not keep it open.
            #[cfg(unix)]
            let _output = worker.try_clone().unwrap();
            let ending = thread::scope(|scope| {
                let serving = scope.spawn(|| receive(&bench.hub, worker, 7, false));
                greeting().write(&mut host).unwrap();
                assert_eq!(Frame::read(&mut host, true).unwrap().op, Op::Resume);
                write.write(&mut host).unwrap();
                host.write_all(&broken).unwrap();
                let ending = serving.join().unwrap();
                assert!(matches!(host.read(&mut [0]), Ok(0) | Err(_)));
                ending
            });
            assert!(matches!(ending, Ok(Ending::Lost(Error::Corrupt))));
            // Nobody has run the write yet. It must still happen, and only once.
            bench.run();
            bench.link = bench.hub.reconnect(greeting()).unwrap();
            let resumed = bench.hub.next_output(bench.link).unwrap().unwrap();
            assert_eq!(resumed.op, Op::Resume);
            assert_eq!(bench.send(write).status, Status::Success);
            let count = bench.count(session, document, 2, 1);
            assert_eq!(objects(&count), blank + 1);
        }
    }

    /// Waits for another thread. A stuck one is released first, so that the run does not hang.
    fn in_time<T>(result: &Receiver<T>, release: impl FnOnce()) -> T {
        let found = result.recv_timeout(Duration::from_secs(60));
        if found.is_err() {
            release();
        }
        found.expect("still blocked")
    }

    #[test]
    fn a_blocked_sender_ends_although_the_host_stays_and_reads_nothing() {
        let (host, mut worker) = pair();
        let own = worker.try_clone().unwrap();
        let written = AtomicU64::new(0);
        thread::scope(|scope| {
            let (done, result) = channel();
            let count = &written;
            let sender = scope.spawn(move || {
                while worker.write_all(&[7; 256]).is_ok() {
                    count.fetch_add(1, Ordering::SeqCst);
                }
                done.send(()).unwrap();
            });
            // The buffer is full once nothing has moved for a while.
            let mut before = 0;
            loop {
                thread::sleep(Duration::from_millis(200));
                let now = written.load(Ordering::SeqCst);
                if now > 0 && now == before {
                    break;
                }
                before = now;
            }
            assert!(!sender.is_finished());
            let breaking = scope.spawn(move || break_off(&own, || sender.is_finished()));
            in_time(&result, || drop(host));
            breaking.join().unwrap().unwrap();
        });
    }

    #[test]
    fn a_host_that_neither_reads_nor_leaves_does_not_keep_the_next_link_away() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        let blank = objects(&bench.send(count(session, document, 1, 0)));
        bench.hub.disconnect().unwrap();
        let insert = insert(session, document, 2, 0, "x");
        let (mut host, worker) = pair();
        let ending = thread::scope(|scope| {
            let (done, result) = channel();
            let hub = &bench.hub;
            scope.spawn(move || done.send(receive(hub, worker, 7, false)).unwrap());
            greeting().write(&mut host).unwrap();
            insert.write(&mut host).unwrap();
            // Each request is answered at once, and nobody reads the answers.
            let mut flood = host.try_clone().unwrap();
            let sender = scope.spawn(move || {
                let asks = (1..).map(|n| count(session ^ 1, document, n, 0));
                for ask in asks {
                    if ask.write(&mut flood).is_err() {
                        break;
                    }
                }
            });
            let ending = in_time(&result, move || host.close().unwrap());
            sender.join().unwrap();
            ending
        });
        assert!(matches!(ending, Ok(Ending::Lost(Error::ResourceLimit))));
        // The write the worker had accepted happens once, and the next link gets its answer.
        bench.run();
        bench.link = bench.hub.reconnect(greeting()).unwrap();
        let resumed = bench.hub.next_output(bench.link).unwrap().unwrap();
        assert_eq!(resumed.op, Op::Resume);
        assert_eq!(bench.send(insert).status, Status::Success);
        let once = bench.send(count(session, document, 1_000_000_000, 1));
        assert_eq!(objects(&once), blank + 1);
    }

    /// Windows gives the main thread of a worker 1 MiB. Twelve entries make the map split a node.
    #[test]
    fn many_documents_fit_on_the_smallest_main_stack() {
        let work = || {
            let mut bench = Bench::new();
            let session = bench.session(2);
            for request in 1..=40 {
                let reply = bench.send(create(session, request));
                assert_eq!(reply.status, Status::Success, "{request}");
            }
        };
        let thread = thread::Builder::new().stack_size(1 << 20).spawn(work);
        thread.unwrap().join().unwrap();
    }

    #[test]
    fn a_write_that_found_no_room_is_not_reported_as_accepted() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        let refused = (2..100).find(|&request| {
            let text = "x".repeat(MAX_FRAME_BYTES / 2);
            let large = insert(session, document, request, 0, &text);
            match bench.hub.accept(large) {
                Ok(()) => false,
                Err(error) => matches!(error, Error::ResourceLimit),
            }
        });
        let refused = refused.unwrap();
        bench.hub.disconnect().unwrap();
        bench.run();
        bench.link = bench.hub.reconnect(greeting()).unwrap();
        for (number, state) in [(refused - 1, 2), (refused, 0)] {
            let mut ask = Frame::new(Op::Outcome, number, 9);
            ask.session = session;
            ask.payload = number.to_le_bytes().to_vec();
            let mut reply = bench.send(ask.clone());
            if reply.op == Op::Resume {
                reply = bench.hub.next_output(bench.link).unwrap().unwrap();
            }
            assert_eq!(reply.op, Op::Outcome);
            assert_eq!(
                reply.payload[8..16],
                [state, 0, 0, 0, 0, 0, 0, 0],
                "{number}"
            );
        }
    }

    #[test]
    fn a_host_that_reads_nothing_reaches_a_limit_instead_of_growing_queues() {
        let mut bench = Bench::new();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        // The host stays and never reads, so only the worker itself can free its blocked sender.
        let (_host, worker) = pair();
        let own = worker.try_clone().unwrap();
        // Every check waits until the sender has ended, since a failed one would leave it waiting.
        let (accepted, refused, late) = thread::scope(|scope| {
            let (hub, link) = (&bench.hub, bench.link);
            let sender = scope.spawn(move || send(hub, worker, link));
            let (mut accepted, mut refusals) = (0, 0);
            let refused = loop {
                let mut frame = Frame::new(Op::Sync, accepted + 1, 9);
                frame.session = session;
                if let Err(error) = hub.accept(frame) {
                    refusals += 1;
                    if refusals == 20 {
                        break Some(error);
                    }
                    // The sender may still be filling the pipe, which makes room again.
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                refusals = 0;
                accepted += 1;
                while let Some(job) = hub.try_job().unwrap() {
                    step(hub, &mut bench.process, job).unwrap();
                }
                if accepted == 1 {
                    // A sender that starts late must not make the first window look like the limit.
                    hub.drain().unwrap();
                }
                if accepted == 100_000 {
                    break None;
                }
            };
            let late = hub.accept(insert(session, document, 2, 0, "x"));
            hub.disconnect().unwrap();
            break_off(&own, || sender.is_finished()).unwrap();
            sender.join().unwrap();
            (accepted, refused, late)
        });
        assert!(matches!(refused, Some(Error::ResourceLimit)));
        assert!(accepted > u64::from(crate::MAX_IN_FLIGHT));
        assert!(matches!(late, Err(Error::ResourceLimit)));
    }

    #[test]
    fn an_upload_past_its_credit_or_out_of_order_ends_the_link() {
        for (offset, size) in [(0_u64, 5 * 32 * 1024), (1, 8), (0, 0)] {
            let mut bench = Bench::new();
            let session = bench.session(2);
            let mut offer = Frame::new(Op::Share, 1, 9);
            offer.session = session;
            for value in [7_u64, 1, 6 * 32 * 1024] {
                offer.payload.extend(value.to_le_bytes());
            }
            bench.hub.accept(offer).unwrap();
            let mut chunk = Frame::new(Op::Chunk, 1, 9);
            chunk.session = session;
            chunk.payload = offset.to_le_bytes().to_vec();
            chunk.payload.resize(8 + size, 1);
            assert!(matches!(bench.hub.accept(chunk), Err(Error::Corrupt)));
        }
    }

    fn body(op: Op, lane: (u128, u64), request: u64, values: &[u64]) -> Frame {
        let mut frame = Frame::new(op, request, 9);
        (frame.session, frame.document) = lane;
        for value in values {
            frame.payload.extend(value.to_le_bytes());
        }
        frame
    }

    #[test]
    fn requests_run_on_a_slot_and_the_host_sets_how_many_there_are() {
        let mut bench = Bench::new();
        let slots = bench.hub.scheduler.clone();
        let set = |values: &[u64]| bench.hub.accept(body(Op::SetSlots, (0, 0), 0, values));
        for wrong in [&[][..], &[0], &[2, 2]] {
            assert!(matches!(set(wrong), Err(Error::Corrupt)), "{wrong:?}");
        }
        // The limit changes at once, also while a request holds a slot.
        slots
            .enter(TaskSpec::new(Queue::Standard), || {
                set(&[3]).unwrap();
                assert_eq!((slots.stats().limit, slots.stats().running), (3, 1));
            })
            .unwrap();
        set(&[1]).unwrap();
        let session = bench.session(2);
        let created = bench.send(create(session, 1));
        assert_eq!(created.status, Status::Success);
        let used = slots.stats();
        assert_eq!((used.limit, used.peak, used.running), (1, 1, 0));
    }

    #[test]
    fn uploads_pictures_and_queues_are_charged_once_and_all_returned() {
        let mut bench = Bench::new();
        let memory = bench.hub.memory.clone();
        let total = |category| memory.usage().category(category);
        let font = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
        let size = font.len() as u64;
        let idle = memory.usage().bytes;
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        let lane = (session, document);
        for (request, text) in [(2, "x"), (3, "y")] {
            let write = insert(session, document, request, request - 2, text);
            assert_eq!(bench.send(write).status, Status::Success);
        }

        // The room is reserved with the offer, before any byte arrives.
        let offer = body(Op::Share, (session, 0), 1, &[7, 1, size]);
        bench.hub.accept(offer).unwrap();
        assert_eq!(total(Category::SharedMemory), size);
        let mut offset = 0;
        for part in font.chunks(CHUNK_BYTES) {
            bench.hub.next_output(bench.link).unwrap().unwrap();
            let mut chunk = body(Op::Chunk, (session, 0), 1, &[offset]);
            chunk.payload.extend(part);
            offset += part.len() as u64;
            bench.hub.accept(chunk).unwrap();
        }
        let shared = bench.hub.next_output(bench.link).unwrap().unwrap();
        assert_eq!((shared.op, shared.status), (Op::Share, Status::Success));
        assert_eq!(total(Category::SharedMemory), size);
        let attach = body(Op::AttachFont, lane, 4, &[7, 1, 0, size]);
        assert_eq!(bench.send(attach).status, Status::Success);
        // The document's fonts use the same allocation.
        assert_eq!(total(Category::SharedMemory), size);
        let usage = memory.usage();
        let block = usage.blocks.iter().find(|b| b.bytes == size).unwrap();
        assert_eq!(block.holders.len(), 2);

        for (request, command) in (5..).zip(window()) {
            let reply = bench.send(apply(lane, request, 2, command));
            assert_eq!(reply.status, Status::Success);
        }
        let pixels = 320 * 200 * 4;
        let render = |bench: &mut Bench, request, revision| {
            let reply = bench.send(body(Op::Render, lane, request, &[5, revision, 0, 0]));
            assert_eq!(reply.status, Status::Success);
            while total(Category::Queue) > 0 {
                bench.hub.next_output(bench.link).unwrap().unwrap();
            }
        };
        render(&mut bench, 2, 2);
        // The stream sends the held picture itself, so it is not charged again.
        assert_eq!(total(Category::SharedMemory), size + pixels);
        assert_eq!(total(Category::Tiles), 0);
        let held = memory.usage().documents[0].bytes;
        assert!(held >= pixels);
        let write = insert(session, document, 7, 2, "z");
        assert_eq!(bench.send(write).status, Status::Success);
        render(&mut bench, 3, 3);
        assert_eq!(total(Category::SharedMemory), size + 2 * pixels);

        bench
            .hub
            .accept(body(Op::Withdraw, (session, 0), 0, &[7, 1]))
            .unwrap();
        assert_eq!(total(Category::SharedMemory), size + 2 * pixels);
        let mut close = Frame::new(Op::CloseSession, 3, 9);
        close.session = session;
        assert_eq!(bench.send(close).status, Status::Success);
        assert_eq!(memory.usage().bytes, idle);
        assert!(memory.usage().documents.is_empty() && memory.usage().blocks.is_empty());
    }

    #[test]
    fn an_upload_or_picture_without_room_is_refused_and_the_session_goes_on() {
        use eoc::model::memory::Limits;

        let mut bench = Bench::new();
        let memory = bench.hub.memory.clone();
        let session = bench.session(2);
        let document = bench.send(create(session, 1)).document;
        for (request, command) in (2..).zip(window()) {
            let reply = bench.send(apply((session, document), request, 0, command));
            assert_eq!(reply.status, Status::Success);
        }
        let used = memory.usage().bytes;
        let room = used + 100_000;
        memory
            .set_limits(Limits {
                process: room,
                high: room,
                low: used + 1,
                ..Limits::default()
            })
            .unwrap();
        let offer = body(Op::Share, (session, 0), 1, &[7, 1, 200_000]);
        assert_eq!(bench.send(offer).status, Status::ResourceLimit);
        let picture = bench.send(body(Op::Render, (session, document), 2, &[5, 0, 0, 0]));
        assert_eq!(picture.status, Status::ResourceLimit);
        assert_eq!(memory.usage().bytes, used);
        assert_eq!(bench.count(session, document, 3, 0).status, Status::Success);
    }
}
