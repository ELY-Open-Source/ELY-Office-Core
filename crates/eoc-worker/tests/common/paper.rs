//! Small text documents of a worker, without any host around it.

use std::num::NonZeroU64;

use eoc::desk::{Answer, Basis, Command, Operation, Query, Question, Request};
use eoc::render::Viewport;
use eoc::{Conformance, FileFormat, Layout};
use eoc_worker::{DocumentHandle, Error, ErrorCode, Failure, SessionHandle, Worker};

pub const DOCX: FileFormat = FileFormat::Docx(Conformance::Transitional);

pub fn create(worker: &mut Worker, session: SessionHandle) -> Result<DocumentHandle, Error> {
    let created = worker.create_document(session, DOCX);
    created.map_err(|failure| match failure.code {
        ErrorCode::InvalidHandle => Error::InvalidHandle,
        ErrorCode::ResourceLimit => Error::ResourceLimit,
        ErrorCode::Unsupported => Error::Unsupported,
        code => panic!("{code:?}"),
    })
}

pub fn request(revision: u64, command: Command) -> Request {
    Request {
        basis: Basis::revision(revision),
        view: None,
        command,
    }
}

pub fn write(revision: u64, text: &str) -> Request {
    let insert = Operation::InsertParagraph {
        before: None,
        text: text.to_owned(),
    };
    request(revision, Command::Transaction(vec![insert]))
}

/// Runs a request and returns the revision it led to.
pub fn run(
    worker: &mut Worker,
    session: SessionHandle,
    document: DocumentHandle,
    request: &Request,
) -> Result<u64, Failure> {
    let update = worker.apply(session, document, request)?;
    Ok(update.version.revision)
}

pub fn objects(
    worker: &mut Worker,
    session: SessionHandle,
    document: DocumentHandle,
    revision: u64,
) -> Result<u64, Failure> {
    let question = Question {
        basis: Basis::revision(revision),
        query: Query::Info,
    };
    match worker.ask(session, document, &question)? {
        Answer::Info(info) => Ok(info.objects as u64),
        other => panic!("{other:?}"),
    }
}

/// Gives a view a window in device pixels.
pub fn attach(
    worker: &mut Worker,
    session: SessionHandle,
    document: DocumentHandle,
    view: u64,
    (width, height): (u32, u32),
) -> Result<(), Failure> {
    let side = NonZeroU64::new(19_050_000).unwrap();
    let layout = Layout {
        content_width_emu: side,
        content_height_emu: side,
    };
    let viewport = Viewport::new(width, height, 1., 1.).unwrap();
    for command in [Command::AttachView(layout), Command::SetViewport(viewport)] {
        let request = Request {
            view: Some(view),
            ..request(0, command)
        };
        worker.apply(session, document, &request)?;
    }
    Ok(())
}

pub fn detach(
    worker: &mut Worker,
    session: SessionHandle,
    document: DocumentHandle,
    view: u64,
) -> Result<(), Failure> {
    let request = Request {
        view: Some(view),
        ..request(0, Command::DetachView)
    };
    worker.apply(session, document, &request)?;
    Ok(())
}
