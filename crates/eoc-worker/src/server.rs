use std::collections::HashMap;
use std::io::{self, IsTerminal, Read, Write};
use std::process::ExitCode;
use std::time::Instant;

use eoc::model::{DocumentId, Equation, Model, ModelError, Object};
use eoc::{NegotiationError, Session};

use crate::launch::random_id;
use crate::priority::Background;
#[cfg(unix)]
use crate::unix::inherited;
use crate::wire::{CONTROL_BYTES, Frame, Op, Status};
use crate::{Error, Handshake, local_handshake};

#[derive(Default)]
struct Access {
    session: Session<'static>,
    documents: HashMap<u64, DocumentId>,
}

struct Process {
    generation: u128,
    background: Option<Background>,
    features: u64,
    last_request: u64,
    sessions: HashMap<u128, Access>,
}

fn model_status(error: ModelError) -> Status {
    eprintln!("stage=model error={error:?}");
    match error {
        ModelError::WrongDocument => Status::InvalidHandle,
        ModelError::ResourceLimit | ModelError::IdExhausted => Status::ResourceLimit,
        _ => Status::InternalError,
    }
}

fn self_check() -> Result<(), ModelError> {
    let mut session = Session::default();
    let id = session.add_document(Model::default(), None)?;
    let document = session.document(id)?;
    let empty = document.snapshot()?;
    let edit = document.edit(empty.version(), |draft| {
        draft.insert(Object::Equation(Equation::Atom("1".into())))?;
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
        || request.generation != 0
        || request.document != 0
    {
        return Err(Status::Corrupt);
    }
    let offer = request.hello.ok_or(Status::Corrupt)?;
    let agreed = local_handshake().negotiate(offer).map_err(|e| match e {
        NegotiationError::VersionMismatch => Status::VersionMismatch,
        NegotiationError::ResourceLimit => Status::ResourceLimit,
    })?;
    if agreed.max_message_bytes < CONTROL_BYTES as u32 {
        return Err(Status::ResourceLimit);
    }
    if request.op == Op::Standby && agreed.features & Handshake::TAKEOVER == 0 {
        return Err(Status::Unsupported);
    }
    Ok(agreed)
}

fn priority_error(error: io::Error) -> Status {
    eprintln!(
        "stage=priority kind={:?} os={:?}",
        error.kind(),
        error.raw_os_error()
    );
    Status::InternalError
}

fn initialize(first: &Frame, key: u128) -> Result<(Handshake, Option<Background>), Status> {
    let agreed = negotiate(first, key)?;
    let background = if first.op == Op::Standby {
        Some(Background::enter().map_err(priority_error)?)
    } else {
        None
    };
    self_check().map_err(model_status)?;
    Ok((agreed, background))
}

impl Process {
    fn handle(&mut self, frame: &Frame, reply: &mut Frame) -> Result<(), Status> {
        if frame.generation != self.generation {
            return Err(Status::InvalidHandle);
        }
        if self.last_request.checked_add(1) != Some(frame.request) {
            return Err(Status::Conflict);
        }
        self.last_request = frame.request;
        let needs_session = matches!(
            frame.op,
            Op::NewDocument | Op::CloseDocument | Op::CloseSession
        );
        if frame.status != Status::Success
            || frame.op.greeting()
            || (frame.session != 0) != needs_session
            || (frame.document != 0) != (frame.op == Op::CloseDocument)
        {
            return Err(Status::Corrupt);
        }
        if frame.op == Op::Shutdown {
            self.sessions.clear();
            return Ok(());
        }
        if frame.op == Op::Takeover {
            let background = self.background.as_ref().ok_or(Status::Conflict)?;
            background.restore().map_err(priority_error)?;
            self.background = None;
            return Ok(());
        }
        if self.background.is_some() {
            return Err(Status::Conflict);
        }
        if self.features & Handshake::SESSIONS == 0 {
            return Err(Status::Unsupported);
        }
        match frame.op {
            Op::OpenSession => {
                let token = random_id().map_err(|error| {
                    eprintln!("stage=session_key error={error:?}");
                    Status::InternalError
                })?;
                if self.sessions.contains_key(&token) {
                    return Err(Status::InternalError);
                }
                self.sessions
                    .try_reserve(1)
                    .map_err(|_| Status::ResourceLimit)?;
                self.sessions.insert(token, Access::default());
                reply.session = token;
            }
            Op::CloseSession => {
                self.sessions
                    .remove(&frame.session)
                    .ok_or(Status::InvalidHandle)?;
            }
            Op::NewDocument | Op::CloseDocument => {
                if self.features & Handshake::BLANK_DOCUMENTS == 0 {
                    return Err(Status::Unsupported);
                }
                let access = self
                    .sessions
                    .get_mut(&frame.session)
                    .ok_or(Status::InvalidHandle)?;
                if frame.op == Op::NewDocument {
                    access
                        .documents
                        .try_reserve(1)
                        .map_err(|_| Status::ResourceLimit)?;
                    let id = access
                        .session
                        .add_document(Model::default(), None)
                        .map_err(model_status)?;
                    access.documents.insert(frame.request, id);
                    reply.document = frame.request;
                } else {
                    let id = access
                        .documents
                        .get(&frame.document)
                        .ok_or(Status::InvalidHandle)?;
                    access.session.close(*id).map_err(model_status)?;
                    access.documents.remove(&frame.document);
                }
            }
            _ => return Err(Status::Corrupt),
        }
        Ok(())
    }
}

fn serve(mut channel: impl Read + Write, key: u128) -> Result<Status, Error> {
    let started = Instant::now();
    let first = Frame::read(&mut channel, true)?;
    let mut response = Frame::new(first.op, first.request, 0);
    let (agreed, background) = match initialize(&first, key) {
        Ok(hello) => hello,
        Err(status) => {
            response.status = status;
            response.hello = Some(local_handshake());
            response.write(&mut channel)?;
            return Ok(status);
        }
    };
    let mut process = Process {
        generation: random_id()?,
        features: agreed.features,
        background,
        last_request: first.request,
        sessions: HashMap::new(),
    };
    response.hello = Some(agreed);
    response.generation = process.generation;
    response.write(&mut channel)?;
    eprintln!("stage=ready elapsed_us={}", started.elapsed().as_micros());
    loop {
        let frame = Frame::read(&mut channel, false)?;
        let mut reply = Frame::new(frame.op, frame.request, process.generation);
        if let Err(status) = process.handle(&frame, &mut reply) {
            reply.status = status;
        }
        reply.write(&mut channel)?;
        if reply.status != Status::Success {
            eprintln!("stage={:?} status={:?}", frame.op, reply.status);
        } else if frame.op == Op::Shutdown {
            return Ok(Status::Success);
        }
    }
}

#[cfg(windows)]
fn inherited(parent_pid: u32) -> io::Result<std::fs::File> {
    use std::fs::File;
    use std::os::windows::io::AsHandle;

    let client = File::from(io::stdout().as_handle().try_clone_to_owned()?);
    crate::windows::verify_client(&client, parent_pid)?;
    Ok(client)
}

fn bootstrap() -> Result<Status, Error> {
    if std::env::args_os().len() != 1 || io::stdin().is_terminal() || io::stdout().is_terminal() {
        return Err(Error::Unauthorized);
    }
    let mut input = io::stdin().lock();
    let mut pid = [0; 4];
    let mut key = [0; 16];
    input.read_exact(&mut pid)?;
    input.read_exact(&mut key)?;
    drop(input);
    let channel = inherited(u32::from_le_bytes(pid))?;
    serve(channel, u128::from_le_bytes(key))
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
        Err(error) => {
            eprintln!("stage=bootstrap error={error:?}");
            Status::InternalError
        }
    };
    eprintln!("stage=exit status={status:?}");
    ExitCode::from(status as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn invalid_requests_never_create_documents_or_revoke_access() {
        let mut process = Process {
            generation: 9,
            background: None,
            features: local_handshake().features,
            last_request: 1,
            sessions: HashMap::from([(7, Access::default())]),
        };
        let mut create = Frame::new(Op::NewDocument, 2, 8);
        create.session = 7;
        let mut reply = Frame::new(create.op, 2, 9);
        assert_eq!(
            process.handle(&create, &mut reply),
            Err(Status::InvalidHandle)
        );
        assert_eq!(process.last_request, 1);
        create.generation = 9;
        create.session = 6;
        assert_eq!(
            process.handle(&create, &mut reply),
            Err(Status::InvalidHandle)
        );
        assert_eq!(reply.document, 0);
        assert!(process.sessions[&7].documents.is_empty());
        create.session = 7;
        create.request = 4;
        assert_eq!(process.handle(&create, &mut reply), Err(Status::Conflict));
        create.request = 3;
        reply.request = 3;
        process.handle(&create, &mut reply).unwrap();
        assert_eq!(reply.document, 3);
        assert_eq!(process.handle(&create, &mut reply), Err(Status::Conflict));
        let mut close = Frame::new(Op::CloseSession, 3, 9);
        close.session = 7;
        assert_eq!(process.handle(&close, &mut reply), Err(Status::Conflict));
        close.request = 4;
        close.document = 3;
        assert_eq!(process.handle(&close, &mut reply), Err(Status::Corrupt));
        let access = &process.sessions[&7];
        assert_eq!(access.documents.len(), 1);
        assert!(access.session.document(access.documents[&3]).is_ok());
    }
}
