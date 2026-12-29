use std::io::Write;
use std::path::Path;
use std::process::{self, Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::wire::{CONTROL_BYTES, Frame, Op, Status};
use crate::{Error, Handshake, Start, platform, random_id};

const TIMEOUT: Duration = Duration::from_secs(10);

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
}

impl Worker {
    pub fn start(program: &Path, start: Start, offer: Handshake) -> Result<Self, Error> {
        let began = Instant::now();
        let program = program.canonicalize()?;
        let key = random_id()?;
        let (mut channel, stdout) = platform::pair(random_id()?.to_le_bytes())?;
        let mut command = Command::new(program);
        command.env_clear().stdin(Stdio::piped()).stdout(stdout);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            use windows_sys::Win32::System::Threading::DETACHED_PROCESS;
            command.creation_flags(DETACHED_PROCESS);
        }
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
        };
        let mut input = worker.child.stdin.take().ok_or(Error::InternalError)?;
        input.write_all(&process::id().to_le_bytes())?;
        input.write_all(&key.to_le_bytes())?;
        drop(input);

        let op = if start == Start::OnDemand {
            Op::Start
        } else {
            Op::Standby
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
            || actual.max_message_bytes < CONTROL_BYTES as u32
            || (op == Op::Standby && actual.features & Handshake::TAKEOVER == 0)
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
        let id = self
            .last_request
            .checked_add(1)
            .ok_or(Error::ResourceLimit)?;
        let mut frame = Frame::new(op, id, self.generation);
        frame.session = session;
        frame.document = document;
        let result = self.exchange(frame).and_then(|reply| {
            let ok = reply.status == Status::Success;
            if reply.generation != self.generation
                || (reply.session != 0) != (ok && op == Op::OpenSession)
                || reply.document != if ok && op == Op::NewDocument { id } else { 0 }
            {
                return Err(Error::Corrupt);
            }
            Ok(reply)
        });
        let reply = match result {
            Ok(reply) => reply,
            Err(error) => {
                if let Err(cleanup) = self.terminate() {
                    eprintln!("stage=reap error={cleanup:?}");
                }
                return Err(error);
            }
        };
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
        if session.generation != self.generation {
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

    fn terminate(&mut self) -> Result<(), Error> {
        self.requests.take();
        if self.child.try_wait()?.is_none() {
            self.child.kill()?;
        }
        self.child.wait()?;
        self.join_pump()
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
