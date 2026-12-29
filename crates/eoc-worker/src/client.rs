use std::path::Path;
use std::process::Child;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::resident::Opening;
use crate::wire::{Frame, MAX_FRAME_BYTES, Op, Status, take};
use crate::{
    Checkpoint, Command, DocumentState, Error, Handshake, MAX_ATOM_BYTES, MAX_ATOMS, Start, launch,
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn decode_state(mut bytes: &[u8]) -> Result<DocumentState, Error> {
    let revision = u64::from_le_bytes(take(&mut bytes).map_err(|_| Error::Corrupt)?);
    let count = usize::from(u16::from_le_bytes(
        take(&mut bytes).map_err(|_| Error::Corrupt)?,
    ));
    if count > MAX_ATOMS || bytes.len() > MAX_ATOM_BYTES || (count == 0) != bytes.is_empty() {
        return Err(Error::Corrupt);
    }
    let last = if bytes.is_empty() {
        None
    } else {
        Some(
            std::str::from_utf8(bytes)
                .map_err(|_| Error::Corrupt)?
                .to_owned(),
        )
    };
    Ok(DocumentState {
        revision,
        count,
        last,
    })
}

fn encode_checkpoint(snapshot: &Checkpoint) -> Result<Vec<u8>, Error> {
    if snapshot.atoms.len() > MAX_ATOMS {
        return Err(Error::ResourceLimit);
    }
    if snapshot.cursor > snapshot.atoms.len() {
        return Err(Error::Corrupt);
    }
    let mut size = 12;
    for atom in &snapshot.atoms {
        if atom.is_empty() {
            return Err(Error::Corrupt);
        }
        if atom.len() > MAX_ATOM_BYTES {
            return Err(Error::ResourceLimit);
        }
        size += 2 + atom.len();
    }
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(|_| Error::ResourceLimit)?;
    bytes.extend_from_slice(&snapshot.revision.to_le_bytes());
    bytes.extend_from_slice(&(snapshot.cursor as u16).to_le_bytes());
    bytes.extend_from_slice(&(snapshot.atoms.len() as u16).to_le_bytes());
    for atom in &snapshot.atoms {
        bytes.extend_from_slice(&(atom.len() as u16).to_le_bytes());
        bytes.extend_from_slice(atom.as_bytes());
    }
    Ok(bytes)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct SessionHandle {
    generation: u128,
    token: u128,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct DocumentHandle {
    generation: u128,
    document: u64,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Timings {
    pub launch: Duration,
    pub takeover: Option<Duration>,
    pub replenishment: Option<Duration>,
}

pub struct Worker {
    child: Child,
    requests: Option<SyncSender<Frame>>,
    replies: Receiver<Result<Frame, Error>>,
    pump: Option<JoinHandle<()>>,
    generation: u128,
    last_request: u64,
    handshake: Handshake,
    timings: Timings,
    pub(super) opening: Option<Opening>,
}

impl Worker {
    pub fn start(program: &Path, start: Start, offer: Handshake) -> Result<Self, Error> {
        let began = Instant::now();
        let (mut command, mut channel, key) = launch::prepare(program)?;
        let (requests, incoming) = mpsc::sync_channel::<Frame>(1);
        let (outgoing, replies) = mpsc::sync_channel(1);
        let pump = thread::Builder::new()
            .name("eoc-control".into())
            .spawn(move || {
                for frame in incoming {
                    let result = frame
                        .write(&mut channel)
                        .and_then(|()| Frame::read(&mut channel, frame.op.greeting()));
                    let failed = result.is_err();
                    if outgoing.send(result).is_err() || failed {
                        break;
                    }
                }
            })?;
        let launch = Instant::now();
        let child = command.spawn()?;
        drop(command);
        let mut worker = Self {
            child,
            requests: Some(requests),
            replies,
            pump: Some(pump),
            generation: 0,
            last_request: 1,
            handshake: offer,
            timings: Timings::default(),
            opening: None,
        };
        launch::identify(&mut worker.child, key)?;

        let op = match start {
            Start::OnDemand => Op::Start,
            Start::Idle | Start::Replenish => Op::Standby,
            Start::Batch => Op::Batch,
        };
        let mut first = Frame::new(op, 1, 0);
        first.session = key;
        first.hello = Some(offer);
        let ready = worker.exchange(first)?;
        let actual = ready.hello.ok_or(Error::Corrupt)?;
        if ready.session != 0 || ready.document != 0 {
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
            || (op == Op::Standby && actual.features & Handshake::TAKEOVER == 0)
            || (op == Op::Batch && actual.features & Handshake::BATCH == 0)
        {
            return Err(Error::Corrupt);
        }
        worker.generation = ready.generation;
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

    pub(super) fn exited(&mut self) -> Result<bool, Error> {
        Ok(self.child.try_wait()?.is_some())
    }

    pub fn handshake(&self) -> Handshake {
        self.handshake
    }

    pub fn timings(&self) -> Timings {
        self.timings
    }

    fn exchange(&mut self, frame: Frame) -> Result<Frame, Error> {
        let (op, request) = (frame.op, frame.request);
        self.requests
            .as_ref()
            .ok_or(Error::InvalidHandle)?
            .send(frame)
            .map_err(|_| Error::InternalError)?;
        let reply = self.replies.recv_timeout(TIMEOUT).map_err(|e| match e {
            RecvTimeoutError::Timeout => Error::Timeout,
            RecvTimeoutError::Disconnected => Error::InternalError,
        })??;
        if reply.op != op || reply.request != request {
            return Err(Error::Corrupt);
        }
        Ok(reply)
    }

    fn control(&mut self, op: Op, session: u128, document: u64) -> Result<Frame, Error> {
        self.request(op, session, document, Vec::new())
    }

    fn exchange_failure(&mut self, op: Op, id: u64, error: Error) -> Error {
        if let Err(cleanup) = self.terminate() {
            eprintln!("stage=reap error={cleanup:?}");
        }
        eprintln!("stage=exchange op={op:?} request={id} error={error:?}");
        if op.edits() && op != Op::Inspect {
            Error::CommitUnknown
        } else {
            error
        }
    }

    fn request(
        &mut self,
        op: Op,
        session: u128,
        document: u64,
        payload: Vec<u8>,
    ) -> Result<Frame, Error> {
        if self.requests.is_none() {
            return Err(Error::InvalidHandle);
        }
        let id = self
            .last_request
            .checked_add(1)
            .ok_or(Error::ResourceLimit)?;
        let mut frame = Frame::new(op, id, self.generation);
        frame.session = session;
        frame.document = document;
        frame.payload = payload;
        let result = self.exchange(frame).and_then(|reply| {
            let ok = reply.status == Status::Success;
            if reply.generation != self.generation || reply.status == Status::VersionMismatch {
                return Err(Error::Corrupt);
            }
            if op.edits() {
                if reply.session != session || reply.document != document {
                    return Err(Error::Corrupt);
                }
            } else if (reply.session != 0) != (ok && op == Op::OpenSession)
                || reply.document != if ok && op == Op::NewDocument { id } else { 0 }
            {
                return Err(Error::Corrupt);
            }
            Ok(reply)
        });
        let reply = result.map_err(|error| self.exchange_failure(op, id, error))?;
        self.last_request = id;
        reply.status.check()?;
        Ok(reply)
    }

    pub fn takeover(&mut self) -> Result<(), Error> {
        let began = Instant::now();
        self.control(Op::Takeover, 0, 0)?;
        self.timings.takeover = Some(began.elapsed());
        Ok(())
    }

    pub fn open_session(&mut self) -> Result<SessionHandle, Error> {
        let reply = self.control(Op::OpenSession, 0, 0)?;
        Ok(SessionHandle {
            generation: self.generation,
            token: reply.session,
        })
    }

    fn authorize(&self, session: SessionHandle) -> Result<u128, Error> {
        if session.generation != self.generation || session.token == 0 {
            return Err(Error::InvalidHandle);
        }
        Ok(session.token)
    }

    pub fn new_document(&mut self, session: SessionHandle) -> Result<DocumentHandle, Error> {
        let reply = self.control(Op::NewDocument, self.authorize(session)?, 0)?;
        Ok(DocumentHandle {
            generation: self.generation,
            document: reply.document,
        })
    }

    fn edit(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        op: Op,
        revision: u64,
        payload: Vec<u8>,
    ) -> Result<DocumentState, Error> {
        if document.generation != self.generation || document.document == 0 {
            return Err(Error::InvalidHandle);
        }
        let token = self.authorize(session)?;
        let reply = self.request(op, token, document.document, payload)?;
        let expected = if matches!(op, Op::Inspect | Op::Restore) {
            Some(revision)
        } else {
            revision.checked_add(1)
        };
        let state = decode_state(&reply.payload)
            .map_err(|error| self.exchange_failure(op, reply.request, error))?;
        if Some(state.revision) != expected {
            return Err(self.exchange_failure(op, reply.request, Error::Corrupt));
        }
        Ok(state)
    }

    pub fn execute(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        expected: u64,
        command: &Command,
    ) -> Result<DocumentState, Error> {
        let (op, atom) = match command {
            Command::InsertAtom(atom) => (Op::InsertAtom, atom.as_str()),
            Command::Undo => (Op::Undo, ""),
            Command::Redo => (Op::Redo, ""),
            Command::Inspect => (Op::Inspect, ""),
        };
        if atom.len() > MAX_ATOM_BYTES {
            return Err(Error::ResourceLimit);
        }
        let mut payload = Vec::new();
        payload
            .try_reserve_exact(8 + atom.len())
            .map_err(|_| Error::ResourceLimit)?;
        payload.extend_from_slice(&expected.to_le_bytes());
        payload.extend_from_slice(atom.as_bytes());
        self.edit(session, document, op, expected, payload)
    }

    pub fn restore(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        snapshot: &Checkpoint,
    ) -> Result<DocumentState, Error> {
        self.edit(
            session,
            document,
            Op::Restore,
            snapshot.revision,
            encode_checkpoint(snapshot)?,
        )
    }

    pub fn close_document(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
    ) -> Result<(), Error> {
        if document.generation != self.generation {
            return Err(Error::InvalidHandle);
        }
        self.control(
            Op::CloseDocument,
            self.authorize(session)?,
            document.document,
        )?;
        Ok(())
    }

    pub fn close_session(&mut self, session: SessionHandle) -> Result<(), Error> {
        self.control(Op::CloseSession, self.authorize(session)?, 0)?;
        Ok(())
    }

    fn join_pump(&mut self) -> Result<(), Error> {
        self.requests.take();
        if let Some(pump) = self.pump.take() {
            pump.join().map_err(|_| Error::InternalError)?;
        }
        Ok(())
    }

    pub(super) fn terminate(&mut self) -> Result<(), Error> {
        let exited = self.child.try_wait()?;
        if exited.is_none() {
            self.child.kill()?;
            self.child.wait()?;
        }
        self.join_pump()?;
        if let Some(status) = exited {
            eprintln!("stage=worker_exit pid={} status={status}", self.pid());
        }
        Ok(())
    }

    pub fn shutdown(mut self) -> Result<(), Error> {
        self.control(Op::Shutdown, 0, 0)?;
        let began = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.join_pump()?;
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

impl Drop for Worker {
    fn drop(&mut self) {
        if self.pump.is_some()
            && let Err(error) = self.terminate()
        {
            eprintln!("stage=reap error={error:?}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_result_rejects_truncation_inconsistent_counts_and_invalid_text() {
        for (count, text) in [
            (0_u16, vec![1]),
            (1, vec![]),
            (1, vec![0xff]),
            (1, vec![1; MAX_ATOM_BYTES + 1]),
            (u16::MAX, vec![1]),
        ] {
            let mut data = 1_u64.to_le_bytes().to_vec();
            data.extend_from_slice(&count.to_le_bytes());
            data.extend(text);
            assert!(matches!(decode_state(&data), Err(Error::Corrupt)));
        }
        for size in 0..10 {
            assert!(matches!(
                decode_state(&[0; 10][..size]),
                Err(Error::Corrupt)
            ));
        }
    }
}
