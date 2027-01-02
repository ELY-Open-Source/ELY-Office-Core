use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use eoc::desk::{
    Answer, Basis, Clipboard, Command, CopyReport, Desk, Query, Question, Request, Update,
};
use eoc::model::quota::{self, Limits};
use eoc::model::{DocumentId, Snapshot};
use eoc::{FileFormat, Session};

use crate::client::{DocumentHandle, Outcome, SessionHandle, Worker, WriteTicket, locate};
use crate::desk::{self, limited};
use crate::frames::pixel_bytes;
use crate::ledger::LEDGER_LIMIT;
use crate::process::{Refusal, file_refusal, font_error, model_error};
use crate::{Error, Failure, Subject, Surface};

struct Opened {
    id: DocumentId,
    desk: Desk,
}

/// What a view shows, in premultiplied sRGB RGBA8 without padding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// A session of this process under the limits and refusals of a worker.
#[derive(Default)]
struct Local {
    session: Session<'static>,
    clipboard: Clipboard,
    /// Boxed, because the map moves whole nodes of entries over the stack.
    documents: BTreeMap<u64, Box<Opened>>,
    limits: Limits,
    last: u64,
    /// Results of submitted requests until they are confirmed.
    results: BTreeMap<u64, Result<Update, Failure>>,
}

/// Numbers of submitted requests. No two hosts of this process share one.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

struct Remote {
    worker: Worker,
    session: SessionHandle,
    documents: BTreeMap<u64, DocumentHandle>,
    /// The last picture of each document and view, which the worker only has to update.
    surfaces: BTreeMap<(u64, u64), Surface>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Ticket {
    Local(u64),
    Remote(WriteTicket),
}

/// One request submitted to a host. It stays valid until it is confirmed or the worker ends.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostTicket(Ticket);

enum Side {
    Local(Box<Local>),
    Remote(Box<Remote>),
}

/// One session whose documents live in this process or in a worker. The same requests give the
/// same documents, versions and refusals on both sides.
pub struct Host(Side);

fn missing(document: u64) -> Failure {
    Error::InvalidHandle.at(Subject {
        document: Some(document),
        ..Subject::default()
    })
}

impl Local {
    fn add(
        &mut self,
        open: impl FnOnce(&mut Session<'static>) -> Result<DocumentId, eoc::FileError>,
    ) -> Result<u64, Failure> {
        let number = self.last.checked_add(1).ok_or(Error::ResourceLimit)?;
        let session = &mut self.session;
        let (opened, _) = limited(self.limits, || {
            let id = open(session).map_err(|error| file_refusal(error, None))?;
            // The document stays only when no quota was exceeded on the way.
            if let Err(error) = quota::poll() {
                session.close(id).map_err(model_error)?;
                return Err(error.into());
            }
            Ok(id)
        });
        let id = opened.map_err(|refusal| locate(refusal, None, None))?;
        let desk = Desk::default();
        self.documents.insert(number, Box::new(Opened { id, desk }));
        self.last = number;
        Ok(number)
    }

    fn apply(&mut self, document: u64, request: &Request) -> Result<Update, Failure> {
        let revision = request.basis.revision;
        self.run(
            document,
            revision,
            |session, (opened, clipboard), before| {
                let parts = (&mut opened.desk, clipboard);
                desk::apply(session, opened.id, parts, before, request)
            },
        )
    }

    fn submit(&mut self, document: u64, request: &Request) -> Result<u64, Failure> {
        if !self.documents.contains_key(&document) {
            return Err(missing(document));
        }
        if self.results.len() >= LEDGER_LIMIT {
            return Err(Error::ResourceLimit.into());
        }
        let number = NEXT_TICKET.fetch_add(1, Ordering::Relaxed);
        let result = self.apply(document, request);
        self.results.insert(number, result);
        Ok(number)
    }

    fn run<T>(
        &mut self,
        document: u64,
        revision: u64,
        task: impl FnOnce(&Session<'_>, (&mut Opened, &mut Clipboard), &Snapshot) -> Result<T, Refusal>,
    ) -> Result<T, Failure> {
        let opened = self
            .documents
            .get_mut(&document)
            .ok_or_else(|| missing(document))?;
        let (session, clipboard) = (&self.session, &mut self.clipboard);
        let (result, _) = limited(self.limits, || {
            let before = session
                .document(opened.id)
                .and_then(|document| document.snapshot())
                .map_err(model_error)?;
            task(session, (opened.as_mut(), clipboard), &before)
        });
        result.map_err(|refusal| locate(refusal, Some(document), Some(revision)))
    }
}

impl Remote {
    fn document(&self, number: u64) -> Result<DocumentHandle, Failure> {
        let handle = self.documents.get(&number).copied();
        handle.ok_or_else(|| missing(number))
    }

    fn add(&mut self, handle: DocumentHandle) -> u64 {
        self.documents.insert(handle.number(), handle);
        handle.number()
    }
}

impl Host {
    pub fn in_process() -> Self {
        Self(Side::Local(Box::default()))
    }

    pub fn in_worker(mut worker: Worker) -> Result<Self, Error> {
        let session = worker.open_session()?;
        Ok(Self(Side::Remote(Box::new(Remote {
            worker,
            session,
            documents: BTreeMap::new(),
            surfaces: BTreeMap::new(),
        }))))
    }

    /// The worker behind this host, for work that has no counterpart in this process.
    pub fn worker(&mut self) -> Option<(&mut Worker, SessionHandle)> {
        match &mut self.0 {
            Side::Local(_) => None,
            Side::Remote(remote) => Some((&mut remote.worker, remote.session)),
        }
    }

    pub fn set_limits(&mut self, limits: Limits) -> Result<(), Error> {
        match &mut self.0 {
            Side::Local(local) => {
                local.limits = limits;
                Ok(())
            }
            Side::Remote(remote) => remote.worker.set_limits(remote.session, limits),
        }
    }

    /// Starts an empty document and returns the number that names it in later calls.
    pub fn create(&mut self, format: FileFormat) -> Result<u64, Failure> {
        match &mut self.0 {
            Side::Local(local) => local.add(|session| session.create(format)),
            Side::Remote(remote) => {
                let handle = remote.worker.create_document(remote.session, format)?;
                Ok(remote.add(handle))
            }
        }
    }

    pub fn open(&mut self, bytes: &[u8]) -> Result<u64, Failure> {
        match &mut self.0 {
            Side::Local(local) => local.add(|session| session.open_bytes(bytes)),
            Side::Remote(remote) => {
                let handle = remote.worker.open_data(remote.session, bytes, None)?;
                Ok(remote.add(handle))
            }
        }
    }

    pub fn close(&mut self, document: u64) -> Result<(), Failure> {
        match &mut self.0 {
            Side::Local(local) => {
                let opened = local
                    .documents
                    .remove(&document)
                    .ok_or_else(|| missing(document))?;
                Ok(local.session.close(opened.id).map_err(model_error)?)
            }
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                remote.worker.close_document(remote.session, handle)?;
                remote.documents.remove(&document);
                remote.surfaces.retain(|&(owner, _), _| owner != document);
                Ok(())
            }
        }
    }

    pub fn apply(&mut self, document: u64, request: &Request) -> Result<Update, Failure> {
        match &mut self.0 {
            Side::Local(local) => local.apply(document, request),
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                remote.worker.apply(remote.session, handle, request)
            }
        }
    }

    /// Hands a request over without waiting for the worker. Requests run in this order, and a
    /// document of this process runs them at once.
    pub fn submit(&mut self, document: u64, request: &Request) -> Result<HostTicket, Failure> {
        let ticket = match &mut self.0 {
            Side::Local(local) => Ticket::Local(local.submit(document, request)?),
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                Ticket::Remote(remote.worker.submit(remote.session, handle, request)?)
            }
        };
        Ok(HostTicket(ticket))
    }

    /// Waits for a submitted request. Its result stays available until it is confirmed.
    pub fn wait(&mut self, ticket: &HostTicket) -> Result<Update, Failure> {
        match (&mut self.0, &ticket.0) {
            (Side::Local(local), Ticket::Local(number)) => {
                let result = local.results.get(number).cloned();
                result.unwrap_or_else(|| Err(Error::CommitUnknown.into()))
            }
            (Side::Remote(remote), Ticket::Remote(ticket)) => remote.worker.wait(ticket),
            _ => Err(Error::CommitUnknown.into()),
        }
    }

    /// Reports what became of a request and never runs it.
    pub fn outcome(&mut self, ticket: &HostTicket) -> Result<Outcome, Error> {
        match (&mut self.0, &ticket.0) {
            (Side::Local(local), Ticket::Local(number)) => Ok(match local.results.get(number) {
                Some(result) => Outcome::Finished(result.clone().map(Box::new)),
                None => Outcome::Unknown,
            }),
            (Side::Remote(remote), Ticket::Remote(ticket)) => remote.worker.outcome(ticket),
            _ => Ok(Outcome::Unknown),
        }
    }

    /// Sends a request again that the worker may not have received. It still runs at most once.
    pub fn resend(&mut self, ticket: &mut HostTicket) -> Result<(), Error> {
        match (&mut self.0, &mut ticket.0) {
            (Side::Local(local), Ticket::Local(number)) if local.results.contains_key(number) => {
                Ok(())
            }
            (Side::Remote(remote), Ticket::Remote(ticket)) => remote.worker.resend(ticket),
            _ => Err(Error::CommitUnknown),
        }
    }

    /// Drops or stops a request. Waiting tells how it ended.
    pub fn cancel(&mut self, ticket: &HostTicket) -> Result<(), Error> {
        match (&mut self.0, &ticket.0) {
            (Side::Local(local), Ticket::Local(number)) if local.results.contains_key(number) => {
                Ok(())
            }
            (Side::Remote(remote), Ticket::Remote(ticket)) => remote.worker.cancel(ticket),
            _ => Err(Error::CommitUnknown),
        }
    }

    /// Gives up the result of an answered request, whose ticket then expires.
    pub fn confirm(&mut self, ticket: &HostTicket) -> Result<(), Error> {
        match (&mut self.0, &ticket.0) {
            (Side::Local(local), Ticket::Local(number)) => {
                let known = local.results.remove(number);
                known.map(drop).ok_or(Error::CommitUnknown)
            }
            (Side::Remote(remote), Ticket::Remote(ticket)) => remote.worker.confirm(ticket),
            _ => Err(Error::CommitUnknown),
        }
    }

    pub fn ask(&mut self, document: u64, question: &Question) -> Result<Answer, Failure> {
        match &mut self.0 {
            Side::Local(local) => local.run(
                document,
                question.basis.revision,
                |session, (opened, clipboard), before| {
                    desk::ask(
                        session,
                        opened.id,
                        (&mut opened.desk, clipboard),
                        before,
                        question,
                    )
                },
            ),
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                remote.worker.ask(remote.session, handle, question)
            }
        }
    }

    /// A copied clip for another host, as bytes that also fit the system clipboard. Take it right
    /// after the copy, and neither closing the document nor losing its worker takes it away.
    pub fn take_clip(&mut self, document: u64, clip: u64) -> Result<Vec<u8>, Failure> {
        let question = Question {
            basis: Basis::revision(0),
            query: Query::ClipPackage(clip),
        };
        match self.ask(document, &question)? {
            Answer::ClipPackage(data) => Ok(data),
            _ => Err(Error::Corrupt.into()),
        }
    }

    /// Holds the clip of another host in the session of this document. Any program may have written
    /// the bytes.
    pub fn give_clip(&mut self, document: u64, data: Vec<u8>) -> Result<CopyReport, Failure> {
        let request = Request {
            basis: Basis::revision(0),
            view: None,
            command: Command::HoldClip(data),
        };
        let update = self.apply(document, &request)?;
        Ok(update.copied.ok_or(Error::Corrupt)?)
    }

    /// Adds a font for the text of one document. Its families stay those in the font.
    pub fn attach_font(&mut self, document: u64, font: &[u8]) -> Result<(), Failure> {
        match &mut self.0 {
            Side::Local(local) => {
                let opened = local
                    .documents
                    .get_mut(&document)
                    .ok_or_else(|| missing(document))?;
                opened.desk.add_font(font.into()).map_err(|error| {
                    let refusal = Refusal::from(font_error(error));
                    locate(refusal, Some(document), None)
                })
            }
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                remote.worker.font_data(remote.session, handle, font)
            }
        }
    }

    /// Draws an attached view at exactly this revision.
    pub fn paint(&mut self, document: u64, view: u64, revision: u64) -> Result<Picture, Failure> {
        match &mut self.0 {
            Side::Local(local) => local.run(document, revision, |session, (opened, _), before| {
                if before.version().revision != revision {
                    return Err(Error::StaleRevision.into());
                }
                let (width, height) = desk::window(&opened.desk, before, view)?;
                let mut pixels = vec![0; pixel_bytes(width, height)?];
                let target = (view, pixels.as_mut_slice());
                desk::paint(session, opened.id, &mut opened.desk, before, target)?;
                Ok(Picture {
                    width,
                    height,
                    pixels,
                })
            }),
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                let surface = remote.surfaces.entry((document, view)).or_default();
                let worker = &mut remote.worker;
                worker.refresh(remote.session, handle, (view, revision), surface)?;
                let info = surface.info().ok_or(Error::InternalError)?;
                Ok(Picture {
                    width: info.width,
                    height: info.height,
                    pixels: surface.pixels().to_vec(),
                })
            }
        }
    }

    /// Writes one revision in the document's own format.
    pub fn encode(&mut self, document: u64, revision: u64) -> Result<Vec<u8>, Failure> {
        match &mut self.0 {
            Side::Local(local) => local.run(document, revision, |session, _, before| {
                desk::encode(session, before, revision)
            }),
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                let file = remote.worker.export(remote.session, handle, revision)?;
                Ok(file.read_to_end()?)
            }
        }
    }

    pub fn shutdown(self) -> Result<(), Error> {
        match self.0 {
            Side::Local(_) => Ok(()),
            Side::Remote(remote) => remote.worker.shutdown(),
        }
    }
}
