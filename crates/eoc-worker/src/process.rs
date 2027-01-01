use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::num::NonZeroU64;
use std::sync::{Arc, Mutex};

use eoc::desk::{self as shared, Clipboard, Desk, Question, Request};
use eoc::model::memory::{self, Category, Priority};
use eoc::model::quota::{self, Exceeded, Limits, Quota, Report};
use eoc::model::tasks::Scheduler;
use eoc::model::{
    CellAddress, CellRange, DocumentId, Model, ModelError, ObjectId, SlideId, Snapshot,
};
use eoc::render::{EMU_PER_LOGICAL_PX, ImageError, RenderError};
use eoc::text::{LayoutError, TextStyle};
use eoc::{FileError, Layout, Session};

use crate::block::Block;
use crate::codec::{Body, Cause, Fields, encode_cause};
use crate::desk::{self, Message};
use crate::edits::{self, model_error};
use crate::events::{Event, EventKind, MAX_DOCUMENTS, Warning};
use crate::frames::{
    CLOSE_VIEW, Change, DOCUMENT_VIEWS, FrameInfo, Frames, MAX_FRAME_PIXEL_BYTES, pixel_bytes,
};
use crate::launch::random_id;
use crate::persist::{self, Kept};
use crate::playback::{PlayCommand, Playback};
use crate::priority::Background;
use crate::resources::{Part, ResourceRef, Resources};
use crate::sandbox::{self, Inbox};
use crate::typed::Wire;
use crate::wire::{Class, Frame, Op, Status};
use crate::{
    BATCH_REVISIONS, Checkpoint, Command, DocumentSummary, Error, Handshake, Inputs,
    MAX_ATOM_BYTES, MAX_ATOMS, Phase, Place, SessionSnapshot, tasks, typed,
};

struct Opened {
    id: DocumentId,
    font_changes: u64,
    views: BTreeMap<u64, Frames>,
    playback: Option<Playback>,
    scope: Option<memory::Scope>,
    kept: Kept,
    desk: Desk,
}

impl Opened {
    fn new(id: DocumentId, scope: Option<memory::Scope>) -> Self {
        let desk = Desk::default();
        if let Some(scope) = &scope {
            desk.fonts.set_scope(scope);
        }
        Self {
            id,
            scope,
            font_changes: 0,
            views: BTreeMap::new(),
            playback: None,
            kept: Kept::default(),
            desk,
        }
    }
}

struct Access {
    session: Session<'static>,
    clipboard: Clipboard,
    documents: BTreeMap<u64, Opened>,
    limits: Limits,
    /// What the last measured task used, and the limit that stopped it.
    report: Report,
}

/// The documents of one worker. Only the executing thread touches it.
pub(super) struct Process {
    pub generation: u128,
    pub background: Option<Background>,
    pub batch: bool,
    pub features: u64,
    pub resources: Arc<Mutex<Resources>>,
    pub inbox: Option<Inbox>,
    scheduler: Scheduler,
    opened_session: bool,
    created_document: bool,
    next_document: u64,
    next_frame: u64,
    sessions: HashMap<u128, Access>,
}

/// What a request produces besides its answer.
#[derive(Default)]
pub(super) struct Output {
    pub stream: Option<Arc<Block>>,
    pub events: Vec<Event>,
}

#[derive(Debug)]
pub(super) struct Refusal {
    pub error: Error,
    pub place: Option<Place>,
    pub quota: Option<Box<Exceeded>>,
    /// The operation of a transaction that failed.
    pub step: Option<u64>,
}

type Result<T> = std::result::Result<T, Refusal>;

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        Self {
            error,
            place: None,
            quota: None,
            step: None,
        }
    }
}

impl From<Exceeded> for Refusal {
    fn from(error: Exceeded) -> Self {
        Self {
            quota: Some(Box::new(error)),
            ..Error::ResourceLimit.into()
        }
    }
}

impl Refusal {
    pub(super) fn answer(&self, reply: &mut Frame) {
        reply.status = Status::of(&self.error);
        reply.payload = if reply.op.locates() {
            encode_cause(Cause {
                place: self.place,
                quota: self.quota.as_deref().copied(),
                step: self.step,
            })
        } else {
            Vec::new()
        };
    }
}

pub(super) fn object_place(model: &Model, id: ObjectId) -> Option<Place> {
    let index = model.order().iter().position(|&other| other == id)?;
    Some(Place::Object(index as u64))
}

pub(super) fn slide_place(model: &Model, id: SlideId) -> Option<Place> {
    let index = model.slides().iter().position(|&other| other == id)?;
    Some(Place::Slide(index as u64))
}

pub(super) fn model_refusal(error: ModelError, model: Option<&Model>) -> Refusal {
    let place = model.and_then(|model| match error {
        ModelError::MissingObject(id)
        | ModelError::SheetInUse(id)
        | ModelError::ObjectInUse { source: id, .. }
        | ModelError::SlideInUse { source: id, .. }
        | ModelError::Restricted {
            object: Some(id), ..
        } => object_place(model, id),
        ModelError::MissingSlide(id) => slide_place(model, id),
        ModelError::InvalidRange(CellRange {
            first_row: row,
            first_column: column,
            ..
        })
        | ModelError::UnconfirmedCell(CellAddress { row, column, .. })
        | ModelError::InvalidCell(CellAddress { row, column, .. })
        | ModelError::DuplicateCell(CellAddress { row, column, .. })
        | ModelError::InvalidNumber(CellAddress { row, column, .. }) => {
            Some(Place::Cell { row, column })
        }
        _ => None,
    });
    Refusal {
        place,
        ..model_error(error).into()
    }
}

pub(super) fn file_refusal(error: FileError, model: Option<&Model>) -> Refusal {
    eprintln!("stage=file error={error:?}");
    let refused = match error {
        FileError::Model(error) => return model_refusal(error, model),
        FileError::InvalidTextCell { row, column } => {
            return Refusal {
                place: Some(Place::Cell { row, column }),
                ..Error::Corrupt.into()
            };
        }
        FileError::UnsupportedTransition(id) | FileError::UnsupportedAnimation(id) => {
            return Refusal {
                error: Error::Unsupported,
                ..model_refusal(ModelError::MissingSlide(id), model)
            };
        }
        FileError::Cancelled => Error::Cancelled,
        FileError::CredentialRequired => Error::PasswordRequired,
        FileError::InvalidCredential => Error::InvalidPassword,
        FileError::ProtectionRequired => Error::ProtectionUnavailable,
        FileError::Limit | FileError::ShowCommentLimit => Error::ResourceLimit,
        FileError::Memory(error) | FileError::Image(ImageError::Memory(error)) => error.into(),
        FileError::Unsupported | FileError::Unrepresentable => Error::Unsupported,
        FileError::ReadOnly => Error::ReadOnly,
        FileError::NeedsNewFile | FileError::ConfirmationRequired => Error::LossySave,
        FileError::SourceChanged | FileError::StaleLoad => Error::StaleRevision,
        FileError::ShowCommentConflict | FileError::Incomplete => Error::Conflict,
        FileError::SourceLockPoisoned => Error::InternalError,
        FileError::Io(kind) => Error::Io(kind.into()),
        FileError::Image(ImageError::ResourceLimit) => Error::ResourceLimit,
        FileError::Image(ImageError::Unsupported) => Error::Unsupported,
        FileError::Integrity
        | FileError::InvalidXml
        | FileError::InvalidShowComment
        | FileError::InvalidSlideIndex
        | FileError::InvalidPackage
        | FileError::InvalidRange
        | FileError::Table(_)
        | FileError::Image(_) => Error::Corrupt,
    };
    refused.into()
}

pub(super) fn font_error(error: LayoutError) -> Error {
    match error {
        LayoutError::ResourceLimit => Error::ResourceLimit,
        LayoutError::Memory(error) => error.into(),
        LayoutError::Io(kind) => Error::Io(kind.into()),
        LayoutError::MissingFont => Error::Unsupported,
        LayoutError::FontChanged => Error::StaleRevision,
        LayoutError::InvalidFont
        | LayoutError::InvalidRange
        | LayoutError::InvalidMetric
        | LayoutError::InvalidStyle => Error::Corrupt,
    }
}

fn render_refusal(error: RenderError, model: &Model, object: ObjectId) -> Refusal {
    let error = match error {
        RenderError::Model(error) => return model_refusal(error, Some(model)),
        RenderError::Layout(error) => font_error(error),
        RenderError::ResourceLimit => Error::ResourceLimit,
        RenderError::Memory(error) => error.into(),
        RenderError::UnsupportedObject(_) | RenderError::UnsupportedGlyph(_) => Error::Unsupported,
        RenderError::StaleFrame => Error::StaleRevision,
        _ => {
            eprintln!("stage=render error={error:?}");
            Error::InternalError
        }
    };
    Refusal {
        place: object_place(model, object),
        ..error.into()
    }
}

fn atom(bytes: &[u8]) -> std::result::Result<String, Error> {
    if bytes.len() > MAX_ATOM_BYTES {
        return Err(Error::ResourceLimit);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| Error::Corrupt)?;
    let mut value = String::new();
    value
        .try_reserve_exact(text.len())
        .map_err(|_| Error::ResourceLimit)?;
    value.push_str(text);
    Ok(value)
}

fn read_size(bytes: &mut &[u8]) -> std::result::Result<usize, Error> {
    let (size, rest) = bytes.split_first_chunk().ok_or(Error::Corrupt)?;
    *bytes = rest;
    Ok(usize::from(u16::from_le_bytes(*size)))
}

fn decode_checkpoint(revision: u64, mut bytes: &[u8]) -> std::result::Result<Checkpoint, Error> {
    let cursor = read_size(&mut bytes)?;
    let count = read_size(&mut bytes)?;
    if count > MAX_ATOMS {
        return Err(Error::ResourceLimit);
    }
    if cursor > count {
        return Err(Error::Corrupt);
    }
    let mut atoms = Vec::new();
    atoms
        .try_reserve_exact(count)
        .map_err(|_| Error::ResourceLimit)?;
    for _ in 0..count {
        let size = read_size(&mut bytes)?;
        if size == 0 {
            return Err(Error::Corrupt);
        }
        let (value, rest) = bytes.split_at_checked(size).ok_or(Error::Corrupt)?;
        atoms.push(atom(value)?);
        bytes = rest;
    }
    if !bytes.is_empty() {
        return Err(Error::Corrupt);
    }
    Ok(Checkpoint {
        revision,
        cursor,
        atoms,
    })
}

fn edit(
    access: &Access,
    opened: &Opened,
    frame: &Frame,
    batch: bool,
    output: &mut Output,
) -> Result<Vec<u8>> {
    let document = access
        .session
        .document(opened.id)
        .map_err(|error| model_refusal(error, None))?;
    let before = document.snapshot().map_err(model_error)?;
    let mut fields = Fields(&frame.payload);
    let revision = fields.u64()?;
    let mut body = Vec::new();
    body.try_reserve_exact(10 + MAX_ATOM_BYTES)
        .map_err(|_| Error::ResourceLimit)?;
    let state = if frame.op == Op::Restore {
        if batch {
            return Err(Error::Unsupported.into());
        }
        edits::restore(document, &decode_checkpoint(revision, fields.0)?)?
    } else {
        let inputs = match (fields.flag()?, fields.u64()?, fields.u64()?) {
            (true, calculation, external) => Some(Inputs {
                calculation,
                external,
            }),
            (false, 0, 0) => None,
            _ => return Err(Error::Corrupt.into()),
        };
        let rest = fields.0;
        let command = match frame.op {
            Op::InsertAtom => Command::InsertAtom(atom(rest)?),
            Op::Undo if rest.is_empty() => Command::Undo,
            Op::Redo if rest.is_empty() => Command::Redo,
            Op::Inspect if rest.is_empty() => Command::Inspect,
            _ => return Err(Error::Corrupt.into()),
        };
        edits::check_inputs(document, inputs)?;
        edits::execute(document, revision, &command, batch)?
    };
    if frame.op != Op::Inspect {
        let (old, new) = (before.model().order().len(), state.count);
        let (from, to) = (old.min(new) as u64, old.max(new) as u64);
        for kind in [
            EventKind::Committed { from, to },
            EventKind::Invalidated { from, to },
        ] {
            output.events.push(Event {
                document: frame.document,
                revision: state.revision,
                kind,
            });
        }
    }
    body.extend_from_slice(&state.revision.to_le_bytes());
    body.extend_from_slice(&(state.count as u16).to_le_bytes());
    if let Some(last) = state.last {
        body.extend_from_slice(last.as_bytes());
    }
    Ok(body)
}

/// Draws one equation per line, black on transparency, and reports substituted glyphs.
fn paint(
    session: &Session<'_>,
    opened: &mut Opened,
    snapshot: &Snapshot,
    (width, height): (u32, u32),
    scale: f64,
    scroll: i64,
    pixels: &mut [u8],
) -> Result<bool> {
    let side = |size: u32| {
        NonZeroU64::new((f64::from(size) * EMU_PER_LOGICAL_PX as f64 / scale) as u64)
            .ok_or(Error::Conflict)
    };
    let layout = Layout {
        content_width_emu: side(width)?,
        content_height_emu: side(height)?,
    };
    let bound = session.bind(opened.id, layout).map_err(model_error)?;
    let style = TextStyle::default();
    let mut substituted = false;
    let mut top = -scroll;
    for &id in snapshot.model().order() {
        if top >= i64::from(height) {
            break;
        }
        let refuse = |error| render_refusal(error, snapshot.model(), id);
        let line = bound
            .layout_equation(id, &mut opened.desk.fonts, &style)
            .map_err(refuse)?;
        let device = |emu: i64| (emu as f64 * scale / EMU_PER_LOGICAL_PX as f64).ceil();
        let (columns, rows) = (device(line.width_emu()), device(line.height_emu()));
        if columns < 1. || rows < 1. {
            continue;
        }
        if columns > f64::from(u32::MAX) || rows > f64::from(u32::MAX) {
            return Err(refuse(RenderError::ResourceLimit));
        }
        let start = top;
        top += rows as i64;
        if top <= 0 {
            continue;
        }
        substituted |= !line.font_issues().is_empty();
        let (image, _room) =
            memory::collect(|| line.paint(columns as u32, rows as u32, [0, 0, 0, 255]));
        let image = image.map_err(refuse)?;
        let visible = width.min(image.width) as usize * 4;
        for (row, source) in image
            .rgba
            .chunks_exact(image.width as usize * 4)
            .enumerate()
        {
            let y = start + row as i64;
            if (0..i64::from(height)).contains(&y) {
                let at = y as usize * width as usize * 4;
                pixels[at..at + visible].copy_from_slice(&source[..visible]);
            }
        }
    }
    Ok(substituted)
}

impl Process {
    pub(super) fn new(
        generation: u128,
        features: u64,
        batch: bool,
        background: Option<Background>,
        resources: Arc<Mutex<Resources>>,
        scheduler: Scheduler,
    ) -> Self {
        Self {
            generation,
            background,
            batch,
            features,
            resources,
            inbox: None,
            scheduler,
            opened_session: false,
            created_document: false,
            next_document: 0,
            next_frame: 0,
            sessions: HashMap::new(),
        }
    }

    fn require(&self, feature: u64) -> Result<()> {
        if self.features & feature == 0 {
            return Err(Error::Unsupported.into());
        }
        Ok(())
    }

    /// The host starts from whole pictures after a lost link, so nothing stays reserved for it.
    pub(super) fn forget_frames(&mut self) {
        for opened in self
            .sessions
            .values_mut()
            .flat_map(|access| access.documents.values_mut())
        {
            for frames in opened.views.values_mut() {
                frames.release_all();
            }
        }
    }

    pub(super) fn release(&mut self, frame: &Frame, view: u64, picture: u64) {
        let Some(opened) = self
            .sessions
            .get_mut(&frame.session)
            .and_then(|access| access.documents.get_mut(&frame.document))
        else {
            return;
        };
        if picture == CLOSE_VIEW {
            opened.views.remove(&view);
        } else if let Some(frames) = opened.views.get_mut(&view) {
            frames.release(picture);
        }
    }

    fn resource(&self, session: u128, fields: &mut Fields<'_>) -> Result<Part> {
        self.require(Handshake::RESOURCES)?;
        let wanted = ResourceRef::decode(fields)?;
        let held = self.resources.lock().map_err(|_| Error::InternalError)?;
        Ok(held.get(session, &wanted)?)
    }

    fn open_session(&mut self) -> Result<u128> {
        if self.batch && self.opened_session {
            return Err(Error::ResourceLimit.into());
        }
        let token = random_id().map_err(|error| {
            eprintln!("stage=session_key error={error:?}");
            Error::InternalError
        })?;
        if self.sessions.contains_key(&token) {
            return Err(Error::InternalError.into());
        }
        self.sessions
            .try_reserve(1)
            .map_err(|_| Error::ResourceLimit)?;
        let access = Access {
            session: Session::with_scheduler(self.scheduler.clone()),
            clipboard: Clipboard::default(),
            documents: BTreeMap::new(),
            limits: Limits::default(),
            report: Report::default(),
        };
        self.sessions.insert(token, access);
        self.opened_session = true;
        Ok(token)
    }

    fn open_document(
        &mut self,
        frame: &Frame,
        granted: Option<File>,
        reply: &mut Frame,
        output: &mut Output,
    ) -> Result<u64> {
        self.require(Handshake::BLANK_DOCUMENTS)?;
        if self.batch && self.created_document {
            return Err(Error::ResourceLimit.into());
        }
        let (shared, read);
        let mut credential: &[u8] = &[];
        let source: Option<&[u8]> = match frame.op {
            Op::OpenResource => {
                let mut fields = Fields(&frame.payload);
                shared = self.resource(frame.session, &mut fields)?;
                credential = fields.0;
                Some(&shared)
            }
            Op::OpenFile => {
                self.require(Handshake::GRANTED_FILES)?;
                let scope = self.scheduler.ledger().scope(Priority::Ordinary);
                read = tasks::read(&granted.ok_or(Error::Corrupt)?, &scope)?;
                (credential, _) = frame
                    .payload
                    .split_last_chunk::<8>()
                    .ok_or(Error::Corrupt)?;
                Some(&read)
            }
            _ => None,
        };
        let packed = if frame.op == Op::Rebuild {
            self.require(Handshake::KEPT_DOCUMENTS)?;
            let packed;
            (packed, credential) = self.packed(frame)?;
            Some(packed)
        } else {
            None
        };
        let credential = (!credential.is_empty()).then_some(credential);
        let mut rebuilt = None;
        let number = self
            .next_document
            .checked_add(1)
            .ok_or(Error::ResourceLimit)?;
        let access = self
            .sessions
            .get_mut(&frame.session)
            .ok_or(Error::InvalidHandle)?;
        if access.documents.len() >= MAX_DOCUMENTS {
            return Err(Error::ResourceLimit.into());
        }
        if source.is_some() || packed.is_some() {
            tasks::check_process(sandbox::memory())?;
        }
        let id = match (source, &packed) {
            (_, Some(packed)) => {
                let made = access.session.restore_packed(packed, credential);
                rebuilt.insert(made.map_err(persist::refusal)?).document
            }
            (Some(bytes), _) => match credential {
                Some(credential) => access.session.open_encrypted_bytes(bytes, credential),
                None => access.session.open_bytes(bytes),
            }
            .map_err(|error| file_refusal(error, None))?,
            (None, None) if frame.op == Op::CreateDocument => access
                .session
                .create(typed::decode(&frame.payload)?)
                .map_err(|error| file_refusal(error, None))?,
            (None, None) => access
                .session
                .add_document(Model::default(), None)
                .map_err(model_error)?,
        };
        if source.is_some() || packed.is_some() {
            // The document is published only when no quota was exceeded on the way.
            let checked = quota::poll().and_then(|()| tasks::check_process(sandbox::memory()));
            if let Err(error) = checked {
                access.session.close(id).map_err(model_error)?;
                return Err(error.into());
            }
            let progress = access
                .session
                .load_progress(id)
                .map_err(|error| file_refusal(error, None))?
                .body;
            let snapshot = access
                .session
                .document(id)
                .and_then(|document| document.snapshot())
                .map_err(model_error)?;
            output.events.push(Event {
                document: number,
                revision: snapshot.version().revision,
                kind: EventKind::Loading {
                    done: progress.loaded as u64,
                    total: progress.total as u64,
                },
            });
        }
        let scope = access
            .session
            .document(id)
            .and_then(|document| document.scope())
            .map_err(model_error)?;
        let mut opened = Opened::new(id, scope);
        if let Some(rebuilt) = &rebuilt {
            let document = access.session.document(id).map_err(model_error)?;
            let version = document.snapshot().map_err(model_error)?.version();
            opened.desk.resume(version, rebuilt);
            reply.payload = opened.kept.resume(rebuilt);
        }
        access.documents.insert(number, opened);
        self.next_document = number;
        self.created_document = true;
        Ok(number)
    }

    /// Joins the parts of one packed recovery point.
    fn packed<'f>(&self, frame: &'f Frame) -> Result<(Vec<u8>, &'f [u8])> {
        let mut fields = Fields(&frame.payload);
        let mut data = Vec::new();
        for _ in 0..fields.count(persist::MAX_PARTS)? {
            let part = self.resource(frame.session, &mut fields)?;
            data.try_reserve(part.len())
                .map_err(|_| Error::ResourceLimit)?;
            data.extend_from_slice(&part);
        }
        Ok((data, fields.0))
    }

    fn kept(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        self.require(Handshake::KEPT_DOCUMENTS)?;
        let (access, _) = self.find(frame)?;
        let opened = access
            .documents
            .get_mut(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        let (session, id, kept) = (&access.session, opened.id, &mut opened.kept);
        let (reply, data) = match frame.op {
            Op::FileStatus => (persist::status(session, id)?, None),
            Op::Encode => persist::encode(session, id, kept, &frame.payload)?,
            Op::MarkSaved => (
                persist::mark_saved(session, id, kept, &frame.payload)?,
                None,
            ),
            Op::Capture => {
                // A recovered show that has not gone on yet keeps the progress it came with.
                let show = match &opened.playback {
                    Some(playback) => playback.progress(),
                    None => kept.show.clone(),
                };
                let place = (opened.desk.active_view(), show.as_ref());
                persist::capture(session, id, kept, place, &frame.payload)?
            }
            _ => return Err(Error::Corrupt.into()),
        };
        if let Some(data) = data {
            // A save or a recovery point may use the reserve on its way out.
            let scope = opened.scope.clone();
            let scope = scope.map(|scope| scope.with_priority(Priority::Essential));
            let data = Block::adopt(scope.as_ref(), Category::Queue, data)?;
            output.stream = Some(Arc::new(data));
        }
        Ok(reply)
    }

    fn attach_font(&mut self, frame: &Frame, output: &mut Output) -> Result<()> {
        let mut fields = Fields(&frame.payload);
        let data = self.resource(frame.session, &mut fields)?;
        fields.end()?;
        let (access, _) = self.find(frame)?;
        let opened = access
            .documents
            .get_mut(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        let snapshot = access
            .session
            .document(opened.id)
            .and_then(|document| document.snapshot())
            .map_err(model_error)?;
        opened
            .desk
            .add_font(Arc::clone(&data.data))
            .map_err(font_error)?;
        opened.font_changes += 1;
        output.events.push(Event {
            document: frame.document,
            revision: snapshot.version().revision,
            kind: EventKind::Invalidated {
                from: 0,
                to: snapshot.model().order().len() as u64,
            },
        });
        Ok(())
    }

    fn find(&mut self, frame: &Frame) -> Result<(&mut Access, Snapshot)> {
        let access = self
            .sessions
            .get_mut(&frame.session)
            .ok_or(Error::InvalidHandle)?;
        let opened = access
            .documents
            .get(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        let snapshot = access
            .session
            .document(opened.id)
            .and_then(|document| document.snapshot())
            .map_err(model_error)?;
        Ok((access, snapshot))
    }

    /// Decodes a request that came in its frame or as a shared resource.
    fn message<T: Wire>(&self, frame: &Frame) -> Result<T> {
        let shared;
        let bytes = match Message::read(&frame.payload)? {
            Message::Inline(bytes) => bytes,
            Message::Shared(wanted) => {
                let held = self.resources.lock().map_err(|_| Error::InternalError)?;
                shared = held.get(frame.session, &wanted)?;
                &shared
            }
        };
        Ok(typed::decode(bytes)?)
    }

    fn apply(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        self.require(Handshake::DOCUMENT_EDITS)?;
        let request: Request = self.message(frame)?;
        if self.batch && request.command.edits() && request.basis.revision >= BATCH_REVISIONS {
            return Err(Error::ResourceLimit.into());
        }
        let (access, before) = self.find(frame)?;
        let opened = access
            .documents
            .get_mut(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        let (session, id) = (&access.session, opened.id);
        let desk = (&mut opened.desk, &mut access.clipboard);
        let update = desk::apply(session, id, desk, &before, &request)?;
        if let (shared::Command::DetachView, Some(view)) = (&request.command, request.view) {
            opened.views.remove(&view);
        }
        let after = session
            .document(id)
            .and_then(|document| document.snapshot())
            .map_err(model_error)?;
        let revision = update.version.revision;
        let events = desk::events(&request, &update, &before, &after);
        output.events.extend(events.into_iter().map(|kind| Event {
            document: frame.document,
            revision,
            kind,
        }));
        Ok(typed::encode(&update))
    }

    fn ask(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        self.require(Handshake::DOCUMENT_EDITS)?;
        let question: Question = self.message(frame)?;
        let (access, before) = self.find(frame)?;
        let opened = access
            .documents
            .get_mut(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        let answer = desk::ask(
            &access.session,
            opened.id,
            (&mut opened.desk, &access.clipboard),
            &before,
            &question,
        )?;
        let data = typed::encode(&answer);
        if data.len() <= desk::INLINE_BYTES {
            return Ok(Body::default().u64(0).bytes(&data).finish());
        }
        quota::admit(Quota::ScratchBytes, data.len() as u64)?;
        let reply = Body::default().u64(1).u64(data.len() as u64).finish();
        let data = Block::adopt(opened.scope.as_ref(), Category::Queue, data)?;
        output.stream = Some(Arc::new(data));
        Ok(reply)
    }

    fn render(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        self.require(Handshake::FRAMES)?;
        let mut fields = Fields(&frame.payload);
        let view = fields.u64()?;
        let revision = fields.u64()?;
        let base = fields.option()?;
        // Without a window of its own the request shows the view as its commands left it.
        let attached = fields.0.is_empty();
        let (width, height, scale, scroll) = if attached {
            let (access, before) = self.find(frame)?;
            let desk = &access.documents[&frame.document].desk;
            let (width, height) = desk::window(desk, &before, view)?;
            (width, height, 1., 0)
        } else {
            (
                u32::try_from(fields.u64()?).map_err(|_| Error::Corrupt)?,
                u32::try_from(fields.u64()?).map_err(|_| Error::Corrupt)?,
                f64::from_bits(fields.u64()?),
                i64::try_from(fields.u64()?).map_err(|_| Error::Corrupt)?,
            )
        };
        fields.end()?;
        if !scale.is_finite() || !(0.01..=64.).contains(&scale) {
            return Err(Error::Conflict.into());
        }
        let pixels = u64::from(width) * u64::from(height);
        let bytes = pixel_bytes(width, height).map_err(|error| match error {
            Error::ResourceLimit => Exceeded {
                quota: Quota::ImagePixels,
                limit: MAX_FRAME_PIXEL_BYTES as u64 / 4,
                requested: pixels,
            }
            .into(),
            error => Refusal::from(error),
        })?;
        quota::admit(Quota::ImagePixels, pixels)?;
        let number = self.next_frame.checked_add(1).ok_or(Error::ResourceLimit)?;
        let (access, snapshot) = self.find(frame)?;
        let version = snapshot.version();
        if revision != version.revision {
            return Err(Error::StaleRevision.into());
        }
        let Access {
            session, documents, ..
        } = access;
        let opened = documents
            .get_mut(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        if !opened.views.contains_key(&view) && opened.views.len() >= DOCUMENT_VIEWS {
            return Err(Error::ResourceLimit.into());
        }
        let scope = opened.scope.clone();
        let mut pixels = opened
            .views
            .entry(view)
            .or_insert_with(|| Frames::new(scope.clone()))
            .buffer(bytes)?;
        let painted = memory::on_behalf(scope.as_ref(), || {
            if attached {
                let (id, desk) = (opened.id, &mut opened.desk);
                return desk::paint(session, id, desk, &snapshot, (view, &mut pixels));
            }
            paint(
                session,
                opened,
                &snapshot,
                (width, height),
                scale,
                scroll,
                &mut pixels,
            )
        });
        let resources = opened.font_changes;
        let frames = opened.views.get_mut(&view).ok_or(Error::InternalError)?;
        let painted = painted.and_then(|substituted| {
            quota::poll()?;
            Ok(substituted)
        });
        let substituted = match painted {
            Ok(substituted) => substituted,
            Err(refusal) => {
                frames.recycle(pixels);
                return Err(refusal);
            }
        };
        let Change { base, areas, data } = frames.publish(number, base, (width, height), pixels)?;
        self.next_frame = number;
        if substituted {
            output.events.push(Event {
                document: frame.document,
                revision,
                kind: EventKind::Warning(Warning::FontSubstituted),
            });
        }
        output.stream = Some(data);
        Ok(FrameInfo {
            view,
            frame: number,
            base,
            revision,
            calculation: version.calculation,
            external: version.external,
            resources,
            width,
            height,
            areas,
        }
        .encode())
    }

    /// Encodes one revision within the output limit. Nothing has left the worker yet.
    fn encode(&mut self, frame: &Frame, revision: u64) -> Result<Block> {
        let (access, snapshot) = self.find(frame)?;
        let data = desk::encode(&access.session, &snapshot, revision)?;
        // A copy of unsaved work may use the reserve on its way out.
        let scope = snapshot
            .scope()
            .map(|scope| scope.with_priority(Priority::Essential));
        let data = Block::adopt(scope.as_ref(), Category::Queue, data)?;
        Ok(data)
    }

    fn save(&mut self, frame: &Frame, granted: Option<File>) -> Result<Vec<u8>> {
        self.require(Handshake::GRANTED_FILES)?;
        let mut fields = Fields(&frame.payload);
        let (revision, _) = (fields.u64()?, fields.u64()?);
        fields.end()?;
        let file = granted.ok_or(Error::Corrupt)?;
        let data = self.encode(frame, revision)?;
        tasks::save(&file, &data)?;
        Ok(Body::default().u64(data.len() as u64).finish())
    }

    fn export(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        let mut fields = Fields(&frame.payload);
        let revision = fields.u64()?;
        fields.end()?;
        let data = self.encode(frame, revision)?;
        let reply = Body::default()
            .u64(revision)
            .u64(data.len() as u64)
            .finish();
        output.stream = Some(Arc::new(data));
        Ok(reply)
    }

    fn play(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        self.require(Handshake::PLAYBACK)?;
        let mut fields = Fields(&frame.payload);
        let now_ms = fields.u64()?;
        let expected = fields.u64()?;
        let command = PlayCommand::decode(fields)?;
        let (access, snapshot) = self.find(frame)?;
        let opened = access
            .documents
            .get_mut(&frame.document)
            .ok_or(Error::InvalidHandle)?;
        let mut events = Vec::new();
        let result = if let PlayCommand::Start { slide, target } = command {
            if snapshot.version().revision != expected {
                return Err(Error::StaleRevision.into());
            }
            let issued = opened.playback.as_ref().map_or(0, Playback::issued);
            let playback = Playback::start(&snapshot, slide, target, now_ms, issued)?;
            for phase in [Phase::Accepted, Phase::FrameReady] {
                events.push(playback.event(phase, None)?);
            }
            opened.playback = Some(playback);
            Ok(())
        } else if let PlayCommand::Restore { target } = command {
            if snapshot.version().revision != expected {
                return Err(Error::StaleRevision.into());
            }
            let record = opened.kept.show.as_ref().ok_or(Error::InvalidHandle)?;
            let issued = opened.playback.as_ref().map_or(0, Playback::issued);
            let playback = Playback::restore(&snapshot, record, target, now_ms, issued)?;
            for phase in [Phase::Accepted, Phase::FrameReady] {
                events.push(playback.event(phase, None)?);
            }
            opened.playback = Some(playback);
            opened.kept.show = None;
            Ok(())
        } else {
            let playback = opened.playback.as_mut().ok_or(Error::InvalidHandle)?;
            if playback.revision() != expected {
                return Err(Error::StaleRevision.into());
            }
            playback.command(command, now_ms, &mut events)
        };
        output.events.extend(events.into_iter().map(|event| Event {
            document: frame.document,
            revision: expected,
            kind: EventKind::Playback(event),
        }));
        result?;
        let playback = opened.playback.as_ref().ok_or(Error::InternalError)?;
        Ok(playback.state()?.encode(Body::default()).finish())
    }

    fn media(&mut self, frame: &Frame, output: &mut Output) -> Result<Vec<u8>> {
        self.require(Handshake::PLAYBACK)?;
        let mut fields = Fields(&frame.payload);
        let (instance, generation) = (fields.u64()?, fields.u64()?);
        fields.end()?;
        let (access, _) = self.find(frame)?;
        let playback = access.documents[&frame.document]
            .playback
            .as_ref()
            .ok_or(Error::InvalidHandle)?;
        let source = playback.media_bytes(instance, generation)?;
        let scope = access.documents[&frame.document].scope.as_ref();
        let mut data = Block::with_capacity(scope, Category::Queue, source.len())?;
        data.append(source);
        let reply = Body::default()
            .u64(generation)
            .u64(data.len() as u64)
            .finish();
        output.stream = Some(Arc::new(data));
        Ok(reply)
    }

    fn snapshot(&self, session: u128) -> Result<Vec<u8>> {
        self.require(Handshake::EVENTS)?;
        let access = self.sessions.get(&session).ok_or(Error::InvalidHandle)?;
        let mut state = SessionSnapshot::default();
        for (&document, opened) in &access.documents {
            let snapshot = access
                .session
                .document(opened.id)
                .and_then(|document| document.snapshot())
                .map_err(model_error)?;
            let version = snapshot.version();
            state.documents.push(DocumentSummary {
                document,
                revision: version.revision,
                calculation: version.calculation,
                external: version.external,
                objects: snapshot.model().order().len() as u64,
                playback: opened.playback.as_ref().map(Playback::state).transpose()?,
            });
        }
        Ok(state.encode())
    }

    /// Runs one task under the limits of its session and keeps what it used.
    fn measure(
        &mut self,
        frame: &Frame,
        granted: Option<File>,
        reply: &mut Frame,
        output: &mut Output,
    ) -> Result<()> {
        let access = self
            .sessions
            .get(&frame.session)
            .ok_or(Error::InvalidHandle)?;
        let (result, report) =
            desk::limited(access.limits, || self.work(frame, granted, reply, output));
        if let Some(access) = self.sessions.get_mut(&frame.session) {
            access.report = report;
        }
        if let Some(error) = report.exceeded {
            eprintln!(
                "stage=quota op={:?} kind={:?} limit={} requested={}",
                frame.op, error.quota, error.limit, error.requested
            );
        }
        result
    }

    fn work(
        &mut self,
        frame: &Frame,
        granted: Option<File>,
        reply: &mut Frame,
        output: &mut Output,
    ) -> Result<()> {
        match frame.op {
            Op::OpenResource | Op::OpenFile | Op::Rebuild | Op::CreateDocument => {
                reply.document = self.open_document(frame, granted, reply, output)?;
            }
            Op::SaveFile => reply.payload = self.save(frame, granted)?,
            Op::Encode | Op::Capture => reply.payload = self.kept(frame, output)?,
            Op::Apply => reply.payload = self.apply(frame, output)?,
            Op::Ask => reply.payload = self.ask(frame, output)?,
            Op::AttachFont => self.attach_font(frame, output)?,
            Op::Render => reply.payload = self.render(frame, output)?,
            Op::Export => reply.payload = self.export(frame, output)?,
            Op::Play => reply.payload = self.play(frame, output)?,
            Op::Media => reply.payload = self.media(frame, output)?,
            op if op.edits() => {
                self.require(Handshake::DOCUMENT_EDITS)?;
                let access = self
                    .sessions
                    .get(&frame.session)
                    .ok_or(Error::InvalidHandle)?;
                let opened = access
                    .documents
                    .get(&frame.document)
                    .ok_or(Error::InvalidHandle)?;
                reply.payload = quota::commit(|| edit(access, opened, frame, self.batch, output))??;
            }
            _ => return Err(Error::Corrupt.into()),
        }
        Ok(())
    }

    fn quotas(&mut self, frame: &Frame) -> Result<Vec<u8>> {
        let access = self
            .sessions
            .get_mut(&frame.session)
            .ok_or(Error::InvalidHandle)?;
        if frame.op == Op::SetLimits {
            access.limits = tasks::decode_limits(&frame.payload)?;
            return Ok(Vec::new());
        }
        Fields(&frame.payload).end()?;
        Ok(tasks::encode_report(&access.limits, &access.report))
    }

    /// Takes the file before any check, so that a refused request also closes it.
    fn take_file(&mut self, frame: &Frame) -> Result<Option<File>> {
        if !frame.op.takes_file() {
            return Ok(None);
        }
        let granted = frame.payload.last_chunk().ok_or(Error::Corrupt)?;
        let inbox = self.inbox.as_ref().ok_or(Error::Unsupported)?;
        let file = inbox.accept(u64::from_le_bytes(*granted));
        Ok(Some(file.map_err(tasks::failed("grant"))?))
    }

    /// Runs one accepted request. Numbering and repeats were settled before.
    pub(super) fn handle(
        &mut self,
        frame: &Frame,
        reply: &mut Frame,
        output: &mut Output,
    ) -> Result<()> {
        let granted = self.take_file(frame)?;
        let needs_document = frame.op.needs_document();
        let needs_session = needs_document || frame.op.needs_session();
        if (frame.session != 0) != needs_session || (frame.document != 0) != needs_document {
            return Err(Error::Corrupt.into());
        }
        match frame.op {
            Op::Shutdown => {
                self.sessions.clear();
                return Ok(());
            }
            Op::Takeover => {
                let background = self.background.as_ref().ok_or(Error::Conflict)?;
                background.restore().map_err(|error| {
                    eprintln!(
                        "stage=priority kind={:?} os={:?}",
                        error.kind(),
                        error.raw_os_error()
                    );
                    Error::InternalError
                })?;
                self.background = None;
                return Ok(());
            }
            _ => {}
        }
        if self.background.is_some() {
            return Err(Error::Conflict.into());
        }
        self.require(Handshake::SESSIONS)?;
        if frame.op.class() != Class::Process && !self.sessions.contains_key(&frame.session) {
            return Err(Error::InvalidHandle.into());
        }
        match frame.op {
            Op::OpenSession => reply.session = self.open_session()?,
            Op::CloseSession => {
                self.sessions
                    .remove(&frame.session)
                    .ok_or(Error::InvalidHandle)?;
            }
            Op::NewDocument => reply.document = self.open_document(frame, None, reply, output)?,
            Op::CloseDocument => {
                self.require(Handshake::BLANK_DOCUMENTS)?;
                let (access, _) = self.find(frame)?;
                let id = access.documents[&frame.document].id;
                access.session.close(id).map_err(model_error)?;
                access.documents.remove(&frame.document);
            }
            Op::FileStatus | Op::MarkSaved => reply.payload = self.kept(frame, output)?,
            Op::Sync => reply.payload = self.snapshot(frame.session)?,
            Op::SetLimits | Op::Quotas => reply.payload = self.quotas(frame)?,
            #[cfg(feature = "isolation-probe")]
            Op::Probe => reply.payload = crate::probe::answer(&frame.payload)?,
            op if op.measured() => self.measure(frame, granted, reply, output)?,
            _ => return Err(Error::Corrupt.into()),
        }
        Ok(())
    }
}
