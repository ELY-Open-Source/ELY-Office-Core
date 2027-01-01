use std::collections::BTreeMap;

use eoc::desk::{Answer, Clipboard, Desk, Question, Request, Update};
use eoc::model::quota::{self, Limits};
use eoc::model::{DocumentId, Snapshot};
use eoc::{FileFormat, Session};

use crate::client::{DocumentHandle, SessionHandle, Worker, locate};
use crate::desk::{self, limited};
use crate::edits::model_error;
use crate::frames::pixel_bytes;
use crate::process::{Refusal, file_refusal, font_error};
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
    documents: BTreeMap<u64, Opened>,
    limits: Limits,
    last: u64,
}

struct Remote {
    worker: Worker,
    session: SessionHandle,
    documents: BTreeMap<u64, DocumentHandle>,
    /// The last picture of each document and view, which the worker only has to update.
    surfaces: BTreeMap<(u64, u64), Surface>,
}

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
        self.documents.insert(number, Opened { id, desk });
        self.last = number;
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
            task(session, (opened, clipboard), &before)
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
                let handle = remote.worker.open_data(remote.session, bytes)?;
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
            Side::Local(local) => local.run(
                document,
                request.basis.revision,
                |session, (opened, clipboard), before| {
                    desk::apply(
                        session,
                        opened.id,
                        (&mut opened.desk, clipboard),
                        before,
                        request,
                    )
                },
            ),
            Side::Remote(remote) => {
                let handle = remote.document(document)?;
                remote.worker.apply(remote.session, handle, request)
            }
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
                let update = worker.paint(remote.session, handle, view, revision, surface)?;
                surface.apply(update)?;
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
