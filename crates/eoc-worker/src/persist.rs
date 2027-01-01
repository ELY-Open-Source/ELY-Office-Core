//! What a worker tells its host about a document whose file and recovery points the host keeps.

use std::collections::BTreeMap;
use std::sync::Arc;

use eoc::model::quota::{self, Quota};
use eoc::model::{DocumentId, Snapshot};
use eoc::recovery::{self, Capture, CursorScope, Earlier, Fault, Rebuilt, Sent};
use eoc::show::session::Checkpoint;
use eoc::{Credential, SaveTarget, Session, View};

use crate::client::{Awaited, DocumentHandle, SessionHandle, Worker, locate, with_credential};
use crate::codec::{Body, Fields};
use crate::edits::model_error;
use crate::link::Bulk;
use crate::process::{Refusal, file_refusal};
use crate::resources::ResourceRef;
use crate::wire::{Frame, Op};
use crate::{Error, Failure, MAX_RESOURCE_BYTES};

/// Every name a saved package can have, in the order of their numbers on the link.
const EXTENSIONS: [&str; 13] = [
    "docx", "xlsx", "pptx", "odt", "ods", "odp", "dotx", "xltx", "potx", "ott", "ots", "otp",
    "ppsx",
];

/// Parts of `MAX_RESOURCE_BYTES` in which one packed point travels.
pub(super) const MAX_PARTS: usize = crate::resources::SESSION_RESOURCE_BYTES / MAX_RESOURCE_BYTES;

/// Resource numbers the host's own uploads never use.
const PART_NUMBER: u64 = u64::MAX - 16;

/// The version a document is at and the version its file holds, in the numbers of its worker.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FileStatus {
    pub revision: u64,
    pub calculation: u64,
    pub external: u64,
    pub content: u64,
    pub saved_revision: u64,
    pub saved_calculation: u64,
    pub saved_external: u64,
    pub saved_content: u64,
    pub objects: u64,
    /// The user's content differs from the save point.
    pub edited: bool,
    /// Saving would change the file, if only by results of a calculation.
    pub needs_write: bool,
    pub read_only: bool,
}

/// Versions a worker keeps because its host may still refer to them.
#[derive(Default)]
pub(super) struct Kept {
    encoded: Option<Snapshot>,
    captures: BTreeMap<u64, (Capture, Sent)>,
    /// Progress of a show that was running when this document was lost.
    pub show: Option<Checkpoint>,
}

/// What came back with a rebuilt document besides its content.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Resumed {
    /// The first view that is attached starts with the recorded selection.
    pub cursor: CursorScope,
    /// Stored results whose cell no longer holds a formula.
    pub skipped_results: u64,
    /// A show can go on with `PlayCommand::Restore`.
    pub show: bool,
}

const SCOPES: [CursorScope; 3] = [
    CursorScope::Restored,
    CursorScope::NotRecorded,
    CursorScope::Unavailable,
];

impl Kept {
    pub(super) fn resume(&mut self, rebuilt: &Rebuilt) -> Vec<u8> {
        self.show = rebuilt.show().and_then(|show| {
            show.inspect_err(|error| eprintln!("stage=show_progress error={error:?}"))
                .ok()
        });
        let scope = SCOPES.iter().position(|&scope| scope == rebuilt.cursor());
        Body::default()
            .u64(scope.unwrap_or(SCOPES.len() - 1) as u64)
            .u64(rebuilt.skipped_results as u64)
            .u64(u64::from(self.show.is_some()))
            .finish()
    }
}

impl Resumed {
    fn decode(data: &[u8]) -> std::result::Result<Self, Error> {
        let mut fields = Fields(data);
        let resumed = Self {
            cursor: SCOPES[fields.count(SCOPES.len() - 1)?],
            skipped_results: fields.u64()?,
            show: fields.flag()?,
        };
        fields.end()?;
        Ok(resumed)
    }
}

type Result<T> = std::result::Result<T, Refusal>;
type Answer = (Vec<u8>, Option<Vec<u8>>);

pub(super) fn refusal(error: recovery::Error) -> Refusal {
    eprintln!("stage=recovery error={error:?}");
    match error {
        recovery::Error::File(error) => return file_refusal(error, None),
        recovery::Error::Unavailable(_) => Error::ProtectionUnavailable,
        recovery::Error::Fault(Fault::Io(kind)) | recovery::Error::Io { kind, .. } => {
            Error::Io(kind.into())
        }
        recovery::Error::Fault(Fault::Unsupported { .. }) => Error::Unsupported,
        recovery::Error::Fault(_) => Error::Corrupt,
        recovery::Error::Cancelled | recovery::Error::Closed => Error::Cancelled,
        recovery::Error::Capacity { .. } => Error::ResourceLimit,
        recovery::Error::WrongDocument => Error::InvalidHandle,
        _ => Error::InternalError,
    }
    .into()
}

fn current(session: &Session<'_>, id: DocumentId, revision: u64) -> Result<Snapshot> {
    let snapshot = session
        .document(id)
        .and_then(|document| document.snapshot())
        .map_err(model_error)?;
    if snapshot.version().revision != revision {
        return Err(Error::StaleRevision.into());
    }
    Ok(snapshot)
}

pub(super) fn status(session: &Session<'_>, id: DocumentId) -> Result<Vec<u8>> {
    let document = session.document(id).map_err(model_error)?;
    let state = document.save_state().map_err(model_error)?;
    let snapshot = document.snapshot().map_err(model_error)?;
    let needs_write = document.needs_write(&snapshot).map_err(model_error)?;
    let status = FileStatus {
        revision: state.version.revision,
        calculation: state.version.calculation,
        external: state.version.external,
        content: state.content.generation(),
        saved_revision: state.saved.revision,
        saved_calculation: state.saved.calculation,
        saved_external: state.saved.external,
        saved_content: state.saved_content.generation(),
        objects: snapshot.model().order().len() as u64,
        edited: state.modified,
        needs_write,
        read_only: document.is_read_only(),
    };
    Ok(status.encode())
}

impl FileStatus {
    pub(super) fn encode(&self) -> Vec<u8> {
        let numbers = [
            self.revision,
            self.calculation,
            self.external,
            self.content,
            self.saved_revision,
            self.saved_calculation,
            self.saved_external,
            self.saved_content,
            self.objects,
        ];
        let flags = [self.edited, self.needs_write, self.read_only].map(u64::from);
        let values = numbers.into_iter().chain(flags);
        values.fold(Body::default(), Body::u64).finish()
    }

    pub(super) fn decode(data: &[u8]) -> std::result::Result<Self, Error> {
        let mut fields = Fields(data);
        let status = Self {
            revision: fields.u64()?,
            calculation: fields.u64()?,
            external: fields.u64()?,
            content: fields.u64()?,
            saved_revision: fields.u64()?,
            saved_calculation: fields.u64()?,
            saved_external: fields.u64()?,
            saved_content: fields.u64()?,
            objects: fields.u64()?,
            edited: fields.flag()?,
            needs_write: fields.flag()?,
            read_only: fields.flag()?,
        };
        fields.end()?;
        Ok(status)
    }
}

fn stream(revision: u64, data: Vec<u8>, extension: u64) -> Result<Answer> {
    quota::admit(Quota::ScratchBytes, data.len() as u64)?;
    quota::poll()?;
    let reply = Body::default().u64(revision).u64(data.len() as u64);
    Ok((reply.u64(extension).finish(), Some(data)))
}

/// Encode for a save. The version stays here until the host says that the file holds it.
pub(super) fn encode(
    session: &Session<'_>,
    id: DocumentId,
    kept: &mut Kept,
    payload: &[u8],
) -> Result<Answer> {
    let mut fields = Fields(payload);
    let revision = fields.u64()?;
    fields.end()?;
    let snapshot = current(session, id, revision)?;
    let (data, extension) = session
        .encode_for_host(&snapshot, SaveTarget::NewFile)
        .map_err(|error| file_refusal(error, Some(snapshot.model())))?;
    let extension = EXTENSIONS.iter().position(|&known| known == extension);
    let extension = extension.ok_or(Error::Unsupported)? as u64;
    let answer = stream(revision, data, extension)?;
    kept.encoded = Some(snapshot);
    Ok(answer)
}

pub(super) fn mark_saved(
    session: &Session<'_>,
    id: DocumentId,
    kept: &mut Kept,
    payload: &[u8],
) -> Result<Vec<u8>> {
    let mut fields = Fields(payload);
    let (revision, calculation) = (fields.u64()?, fields.u64()?);
    fields.end()?;
    let encoded = kept.encoded.take_if(|snapshot| {
        let version = snapshot.version();
        (version.revision, version.calculation) == (revision, calculation)
    });
    let encoded = encoded.ok_or(Error::StaleRevision)?;
    session
        .document(id)
        .and_then(|document| document.record_commit(&encoded))
        .map_err(model_error)?;
    status(session, id)
}

/// Capture for a recovery point, leaving out what the host already stored from an earlier capture.
pub(super) fn capture(
    session: &Session<'_>,
    id: DocumentId,
    kept: &mut Kept,
    (view, show): (Option<&View>, Option<&Checkpoint>),
    payload: &[u8],
) -> Result<Answer> {
    let mut fields = Fields(payload);
    let (revision, number) = (fields.u64()?, fields.u64()?);
    let (stored, sequence) = (fields.option()?, fields.u64()?);
    fields.end()?;
    current(session, id, revision)?;
    kept.captures.retain(|&held, _| Some(held) == stored);
    let earlier = kept
        .captures
        .values()
        .next()
        .map(|(capture, sent)| Earlier {
            sequence,
            capture,
            sent,
        });
    let Some(mut capture) = session
        .capture_for_host(id, view, earlier)
        .map_err(refusal)?
    else {
        return Ok((Body::default().u64(revision).u64(0).finish(), None));
    };
    if let Some(show) = show {
        capture = capture.with_show(show);
    }
    let (data, sent) = capture.encode(earlier).map_err(refusal)?;
    let answer = stream(revision, data, 0)?;
    kept.captures.insert(number, (capture, sent));
    Ok(answer)
}

/// Which capture the host stored last, and the number of the point that holds it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Stored {
    pub capture: u64,
    pub sequence: u64,
}

impl Worker {
    fn status_of(&mut self, op: Op, reply: &Frame) -> std::result::Result<FileStatus, Error> {
        FileStatus::decode(&reply.payload).map_err(|error| self.abandon(op, reply.request, error))
    }

    pub fn file_status(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
    ) -> std::result::Result<FileStatus, Error> {
        let (token, number) = self.target(session, document)?;
        let frame = self.frame(Op::FileStatus, token, number, Vec::new());
        let reply = self
            .read(frame, Bulk::None)
            .map_err(|refusal| refusal.error)?;
        self.status_of(Op::FileStatus, &reply)
    }

    /// Encodes one revision and checks the package. The host writes it to the file.
    pub(super) fn encode_file(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        revision: u64,
    ) -> std::result::Result<(Vec<u8>, &'static str), Failure> {
        let target = self.target(session, document)?;
        let payload = Body::default().u64(revision).finish();
        let (transfer, reply) = self.download(Op::Encode, target, payload, Some(revision))?;
        let mut fields = Fields(&reply.payload[16..]);
        let known = fields.count(EXTENSIONS.len() - 1);
        let index = known.map_err(|error| self.abandon(Op::Encode, reply.request, error))?;
        Ok((transfer.read_to_end()?, EXTENSIONS[index]))
    }

    /// Moves the save point to the version last encoded, once its file is in place.
    pub(super) fn mark_saved(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        revision: u64,
        calculation: u64,
    ) -> std::result::Result<FileStatus, Error> {
        let (token, number) = self.target(session, document)?;
        let payload = Body::default().u64(revision).u64(calculation).finish();
        let frame = self.frame(Op::MarkSaved, token, number, payload);
        let reply = self.write(frame).map_err(|refusal| refusal.error)?;
        self.status_of(Op::MarkSaved, &reply)
    }

    /// The answer is empty when the file already holds this revision.
    pub(super) fn request_capture(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        (revision, number): (u64, u64),
        stored: Option<Stored>,
    ) -> std::result::Result<Awaited, Error> {
        let target = self.target(session, document)?;
        let payload = Body::default()
            .u64(revision)
            .u64(number)
            .option(stored.map(|stored| stored.capture))
            .u64(stored.map_or(0, |stored| stored.sequence))
            .finish();
        self.request_download(Op::Capture, target, payload, revision)
    }

    /// Opens a packed recovery point as a document without a file.
    pub(super) fn rebuild(
        &mut self,
        session: SessionHandle,
        packed: &[u8],
        credential: Option<&Credential>,
    ) -> std::result::Result<(DocumentHandle, Resumed), Failure> {
        let parts = packed.chunks(MAX_RESOURCE_BYTES);
        if parts.len() > MAX_PARTS {
            return Err(Error::ResourceLimit.into());
        }
        let mut body = Body::default().u64(parts.len() as u64);
        let mut shared: Vec<ResourceRef> = Vec::new();
        for (number, part) in (PART_NUMBER..).zip(parts) {
            let part = self.share(session, number, 1, &Arc::new(part.to_vec()))?;
            body = part.encode(body);
            shared.push(part);
        }
        let token = self.authorize(session)?;
        let payload = with_credential(body, credential)?;
        let frame = self.frame(Op::Rebuild, token, 0, payload);
        let reply = self
            .write(frame)
            .map_err(|refusal| locate(refusal, None, None))?;
        for part in shared {
            self.withdraw(session, part.id, part.generation)?;
        }
        let resumed = Resumed::decode(&reply.payload)
            .map_err(|error| self.abandon(Op::Rebuild, reply.request, error))?;
        Ok((self.created(&reply), resumed))
    }
}
