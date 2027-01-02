//! Runs the SDK's requests on one open document and names what a refusal was about.

use std::cell::Cell;
use std::sync::Arc;

use eoc::desk::{Answer, Cause, Clipboard, Desk, Question, Refused, Request, Site, Update};
use eoc::model::quota::{self, Limits, Quota, Report};
use eoc::model::tasks::Watch;
use eoc::model::{ChangeSet, DocumentId, Model, ModelError, ObjectId, Snapshot, TableError};
use eoc::render::RenderError;
use eoc::table::pivot;
use eoc::{Credential, EditTarget, FileError, SaveTarget, Session};
use zeroize::Zeroizing;

use crate::client::{DocumentHandle, SessionHandle, Worker, locate};
use crate::codec::{Body, Fields};
use crate::events::EventKind;
use crate::link::{Bulk, Transfer};
use crate::process::{
    Refusal, file_refusal, font_error, model_refusal, object_index, object_place, slide_place,
};
use crate::resources::ResourceRef;
use crate::wire::{CHUNK_BYTES, Op};
use crate::{Error, Failure, Place, sandbox, typed};

/// Requests and answers up to this size travel in the frame itself.
pub(super) const INLINE_BYTES: usize = CHUNK_BYTES;

/// Resource number of requests that do not fit in a frame. The host's uploads never use it.
const MESSAGE_NUMBER: u64 = u64::MAX - 1;

/// Steps of one task between two measurements of its time and memory.
const STEPS: u32 = 64;

fn model_cause(error: ModelError, model: &Model) -> Refusal {
    let refusal = model_refusal(error, Some(model));
    let error = match (&refusal.error, error) {
        (_, ModelError::StaleComposition) => Error::StaleRevision,
        (Error::InternalError, ModelError::InternalError) => return refusal,
        // The request does not fit this version of the document.
        (Error::InternalError, _) => Error::Conflict,
        _ => return refusal,
    };
    Refusal { error, ..refusal }
}

fn refusal(refused: Refused, model: &Model) -> Refusal {
    let Refused { cause, step, site } = refused;
    if let Cause::Render(error) = cause
        && !matches!(error, RenderError::Model(_) | RenderError::StaleFrame)
    {
        eprintln!("stage=view error={error:?}");
    }
    let refusal = match cause {
        Cause::Model(error)
        | Cause::File(FileError::Model(error))
        | Cause::Render(RenderError::Model(error)) => model_cause(error, model),
        Cause::File(error) => file_refusal(error, Some(model)),
        Cause::Render(RenderError::ResourceLimit) => Error::ResourceLimit.into(),
        Cause::Render(RenderError::Memory(error)) => Error::from(error).into(),
        Cause::Render(RenderError::StaleFrame) => Error::StaleRevision.into(),
        Cause::Render(RenderError::Layout(error)) => font_error(error).into(),
        Cause::Render(RenderError::UnsupportedObject(_) | RenderError::UnsupportedGlyph(_)) => {
            Error::Unsupported.into()
        }
        Cause::Render(_) | Cause::InvalidPattern | Cause::ViewInUse => Error::Conflict.into(),
        Cause::MissingView | Cause::MissingClip => Error::InvalidHandle.into(),
        Cause::Calculation => Error::CalculationFailed.into(),
        Cause::Pivot(pivot::Error::Table(TableError::ResourceLimit)) => Error::ResourceLimit.into(),
        Cause::Pivot(pivot::Error::CacheUnavailable | pivot::Error::Kept { .. }) => {
            Error::Unsupported.into()
        }
        Cause::Pivot(error) => {
            eprintln!("stage=refresh_pivot error={error:?}");
            Error::Conflict.into()
        }
    };
    let place = || match site? {
        Site::Object(id) => object_place(model, id),
        Site::Slide(id) => slide_place(model, id),
        Site::Cell(at) => Some(Place::Cell {
            row: at.row,
            column: at.column,
        }),
    };
    Refusal {
        place: refusal.place.or_else(place),
        step: step.map(|step| step as u32),
        ..refusal
    }
}

/// Runs one task under these limits. A limit that was passed refuses it, whatever it returned.
pub(super) fn limited<T>(
    limits: Limits,
    task: impl FnOnce() -> Result<T, Refusal>,
) -> (Result<T, Refusal>, Report) {
    let (result, report) = quota::measure(limits, sandbox::memory, task);
    let result = match (result, report.exceeded) {
        // Format probes may have replaced the refusal with a less exact error.
        (Err(refusal), Some(quota)) => Err(Refusal {
            error: Error::ResourceLimit,
            quota: Some(Box::new(quota)),
            ..refusal
        }),
        (result, _) => result,
    };
    (result, report)
}

/// Writes one revision as a new file within the output limit.
pub(super) fn encode(
    session: &Session<'_>,
    snapshot: &Snapshot,
    revision: u64,
) -> Result<Vec<u8>, Refusal> {
    if snapshot.version().revision != revision {
        return Err(Error::StaleRevision.into());
    }
    let data = session
        .encode(snapshot, SaveTarget::NewFile)
        .map_err(|error| file_refusal(error, Some(snapshot.model())))?;
    quota::admit(Quota::ScratchBytes, data.len() as u64)?;
    quota::poll()?;
    Ok(data)
}

/// Runs `task` with a check that notices a limit at once and measures only now and then.
fn stoppable<T>(watch: &Watch, task: impl FnOnce(&dyn Fn() -> bool) -> T) -> T {
    let steps = Cell::new(0);
    task(&|| {
        steps.set((steps.get() + 1) % STEPS);
        watch.cancelled() || quota::tripped() || (steps.get() == 1 && quota::poll().is_err())
    })
}

pub(super) fn apply(
    session: &Session<'_>,
    id: DocumentId,
    (desk, clipboard): (&mut Desk, &mut Clipboard),
    before: &Snapshot,
    request: &Request,
) -> Result<Update, Refusal> {
    quota::poll()?;
    let watch = Arc::clone(&desk.watch);
    stoppable(&watch, |cancelled| {
        desk.apply(session, id, clipboard, request, cancelled)
    })
    .map_err(|refused| refusal(refused, before.model()))
}

pub(super) fn ask(
    session: &Session<'_>,
    id: DocumentId,
    (desk, clipboard): (&mut Desk, &Clipboard),
    before: &Snapshot,
    question: &Question,
) -> Result<Answer, Refusal> {
    let watch = Arc::clone(&desk.watch);
    let answer = stoppable(&watch, |cancelled| {
        desk.ask(session, id, clipboard, question, cancelled)
    })
    .map_err(|refused| refusal(refused, before.model()))?;
    quota::poll()?;
    Ok(answer)
}

/// Draws a view into cleared pixels of its window and reports whether a font was replaced.
pub(super) fn paint(
    session: &Session<'_>,
    id: DocumentId,
    desk: &mut Desk,
    before: &Snapshot,
    (view, pixels): (u64, &mut [u8]),
) -> Result<bool, Refusal> {
    let watch = Arc::clone(&desk.watch);
    let replaced = stoppable(&watch, |cancelled| {
        desk.paint(session, id, view, pixels, cancelled)
    })
    .map_err(|refused| refusal(refused, before.model()))?;
    quota::poll()?;
    Ok(replaced)
}

/// The window of a view in device pixels, within the limits of one picture.
pub(super) fn window(desk: &Desk, before: &Snapshot, view: u64) -> Result<(u32, u32), Refusal> {
    let size = desk.window(view);
    let (width, height) = size.map_err(|refused| refusal(refused, before.model()))?;
    quota::admit(Quota::ImagePixels, u64::from(width) * u64::from(height))?;
    Ok((width, height))
}

/// Positions of the first and behind the last of the body objects that are or hold these.
fn span<'a>(model: &Model, ids: impl Iterator<Item = &'a ObjectId>) -> Option<(usize, usize)> {
    ids.filter_map(|&id| object_index(model, id))
        .fold(None, |span, at| {
            let (from, to) = span.unwrap_or((at, at + 1));
            Some((from.min(at), to.max(at + 1)))
        })
}

/// The object range an edit touched. Moves and removals reach to the end of the document.
fn touched(changes: &ChangeSet, before: &Model, after: &Model) -> (u64, u64) {
    let end = before.order().len().max(after.order().len());
    let named = changes.inserted.len() + changes.updated.len() + changes.removed.len();
    let spread = !changes.styles.is_empty() || changes.theme || changes.workbook;
    if spread || named == 0 || named > STEPS as usize || !changes.reordered.is_empty() {
        return (0, end as u64);
    }
    let kept = span(after, changes.inserted.iter().chain(&changes.updated));
    let gone = span(before, changes.removed.iter());
    let (from, to) = match (kept, gone) {
        (Some((from, _)), Some((other, _))) => (from.min(other), end),
        (Some((from, _)), None) if !changes.inserted.is_empty() => (from, end),
        (Some(kept), None) => kept,
        (None, Some((from, _))) => (from, end),
        (None, None) => (0, end),
    };
    (from as u64, to as u64)
}

pub(super) fn events(
    request: &Request,
    update: &Update,
    before: &Snapshot,
    after: &Snapshot,
) -> Vec<EventKind> {
    use eoc::desk::Command::*;

    let mut events = Vec::new();
    if update.version.revision != before.version().revision {
        let (from, to) = touched(after.changes(), before.model(), after.model());
        events.push(EventKind::Committed { from, to });
        events.push(EventKind::Invalidated { from, to });
    }
    let (old, new) = (before.version().calculation, update.version.calculation);
    if old != new {
        let (from, to) = touched(after.changes(), before.model(), after.model());
        events.push(EventKind::Calculated {
            round: new,
            from,
            to,
        });
        events.push(EventKind::Invalidated { from, to });
    }
    match request.command {
        BeginComposition | UpdateComposition { .. } => {
            events.push(EventKind::Composition { active: true });
        }
        CancelComposition(_) | CommitComposition { .. } => {
            events.push(EventKind::Composition { active: false });
        }
        SelectTargets(_)
        | SelectTarget { .. }
        | SelectText { .. }
        | MoveCaret { .. }
        | GoBack
        | SelectPoint { .. } => {
            let targets = update.view.iter().flat_map(|view| &view.targets);
            let ids: Vec<_> = targets.map(|target: &EditTarget| target.object()).collect();
            let (from, to) = span(after.model(), ids.iter()).unwrap_or_default();
            events.push(EventKind::Selection {
                from: from as u64,
                to: to as u64,
            });
        }
        _ => {}
    }
    events
}

/// A request that travels in its frame, or the resource that holds it.
pub(super) enum Message<'a> {
    Inline(&'a [u8]),
    Shared(ResourceRef),
}

impl<'a> Message<'a> {
    pub(super) fn read(payload: &'a [u8]) -> Result<Self, Error> {
        let mut fields = Fields(payload);
        if !fields.flag()? {
            return Ok(Self::Inline(fields.0));
        }
        let shared = ResourceRef::decode(&mut fields)?;
        fields.end()?;
        Ok(Self::Shared(shared))
    }
}

impl Worker {
    pub(super) fn message(
        &mut self,
        session: SessionHandle,
        data: Zeroizing<Vec<u8>>,
    ) -> Result<(Vec<u8>, Option<ResourceRef>), Error> {
        if data.len() <= INLINE_BYTES {
            return Ok((Body::cleared().u64(0).bytes(&data).finish(), None));
        }
        self.messages = self.messages.checked_add(1).ok_or(Error::ResourceLimit)?;
        let shared = self.upload(session, MESSAGE_NUMBER, self.messages, Arc::new(data))?;
        let payload = shared.encode(Body::default().u64(1)).finish();
        Ok((payload, Some(shared)))
    }

    fn forget(&mut self, session: SessionHandle, shared: Option<ResourceRef>) -> Result<(), Error> {
        shared.map_or(Ok(()), |shared| {
            self.withdraw(session, shared.id, shared.generation)
        })
    }

    /// Drops a request that has been answered. Until then the worker could still read it.
    pub(super) fn drop_message(&mut self, session: SessionHandle, shared: Option<ResourceRef>) {
        if let Err(error) = self.forget(session, shared) {
            eprintln!("stage=withdraw error={error:?}");
        }
    }

    /// Attaches a font that only this call shares.
    pub(super) fn font_data(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        data: &[u8],
    ) -> Result<(), Failure> {
        self.messages = self.messages.checked_add(1).ok_or(Error::ResourceLimit)?;
        let data = data.to_vec().into();
        let font = self.share(session, MESSAGE_NUMBER, self.messages, &data)?;
        let attached = self.attach_font(session, document, &font);
        self.forget(session, Some(font))?;
        attached
    }

    /// Opens bytes that only this call shares.
    pub(super) fn open_data(
        &mut self,
        session: SessionHandle,
        data: &[u8],
        credential: Option<&Credential>,
    ) -> Result<DocumentHandle, Failure> {
        self.messages = self.messages.checked_add(1).ok_or(Error::ResourceLimit)?;
        let source = self.share(
            session,
            MESSAGE_NUMBER,
            self.messages,
            &data.to_vec().into(),
        )?;
        let opened = self.open_shared(session, &source, credential);
        self.forget(session, Some(source))?;
        opened
    }

    /// Runs one command on a document or one of its views, at most once.
    pub fn apply(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        request: &Request,
    ) -> Result<Update, Failure> {
        let (token, number) = self.target(session, document)?;
        let revision = Some(request.basis.revision);
        let (payload, shared) = self.message(session, typed::encode_cleared(request))?;
        let reply = self.write(self.frame(Op::Apply, token, number, payload));
        self.drop_message(session, shared);
        let reply = reply.map_err(|refusal| locate(refusal, Some(number), revision))?;
        typed::decode(&reply.payload)
            .map_err(|error| self.abandon(Op::Apply, reply.request, error).into())
    }

    /// Reads one version of a document. The question changes nothing and may be asked again.
    pub fn ask(
        &mut self,
        session: SessionHandle,
        document: DocumentHandle,
        question: &Question,
    ) -> Result<Answer, Failure> {
        let (token, number) = self.target(session, document)?;
        let revision = Some(question.basis.revision);
        let (payload, shared) = self.message(session, typed::encode_cleared(question))?;
        let reply = self.read(self.frame(Op::Ask, token, number, payload), Bulk::Download);
        self.forget(session, shared)?;
        let reply = reply.map_err(|refusal| locate(refusal, Some(number), revision))?;
        let mut fields = Fields(&reply.payload);
        let total = if fields.flag()? { fields.u64()? } else { 0 };
        let key = (token, reply.request);
        let transfer = Transfer::new(self.link(), self.generation(), key, total)?;
        let streamed = transfer.read_to_end()?;
        let data = if total == 0 { fields.0 } else { &streamed };
        typed::decode(data).map_err(|error| self.abandon(Op::Ask, reply.request, error).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eoc::desk::{Basis, Command, ObjectInfo, ObjectKind, Operation, Query};
    use eoc::model::{Cell as TableCell, CellAddress, Document, Object, Table};

    /// "0", a table whose only cell owns "A", and "1".
    fn sample() -> (Document, [ObjectId; 3], CellAddress) {
        let mut model = Model::default();
        model.insert(Object::Paragraph("0".into())).unwrap();
        let mut table = Table::new(1, 1).unwrap();
        let text = TableCell {
            text: "A".into(),
            ..TableCell::default()
        };
        table.set(0, 0, text).unwrap();
        let table = model.insert(Object::Table(table)).unwrap();
        let last = model.insert(Object::Paragraph("1".into())).unwrap();
        model.adopt_cells(table).unwrap();
        let cell = CellAddress {
            table,
            row: 0,
            column: 0,
        };
        let block = model.story(cell).unwrap()[0];
        (Document::new(model).unwrap(), [table, block, last], cell)
    }

    #[test]
    fn a_change_in_a_cell_is_reported_at_the_position_of_its_outer_table() {
        let (document, [table, block, last], cell) = sample();
        let base = document.snapshot().unwrap();
        for (id, index) in [(table, 1), (block, 1), (last, 2)] {
            assert_eq!(object_place(base.model(), id), Some(Place::Object(index)));
        }
        let typed = document
            .edit(base.version(), |tx| {
                tx.replace_utf8(EditTarget::Object(block), &[(0..1, "B")])
            })
            .unwrap();
        let range = touched(typed.changes(), base.model(), typed.model());
        assert_eq!(range, (1, 2));
        let grown = document
            .edit(typed.version(), |tx| {
                let text = Object::Paragraph("C".into());
                tx.insert_in_cell(cell, 1, text).map(drop)
            })
            .unwrap();
        let range = touched(grown.changes(), typed.model(), grown.model());
        assert_eq!(range, (1, 3));
        let error = ModelError::CellContent(cell);
        assert_eq!(
            model_cause(error, grown.model()).place,
            Some(Place::Cell { row: 0, column: 0 })
        );
    }

    #[test]
    fn questions_and_answers_about_blocks_keep_their_cell() {
        let (_, [table, block, _], cell) = sample();
        for query in [Query::Object(block), Query::Blocks(cell)] {
            let question = Question {
                basis: Basis::revision(1),
                query,
            };
            let bytes = typed::encode(&question);
            assert_eq!(typed::decode::<Question>(&bytes).unwrap(), question);
        }
        let info = |id, cell, kind| ObjectInfo {
            id,
            slide: None,
            cell,
            kind,
        };
        let answer = Answer::Objects(vec![
            info(block, Some(cell), ObjectKind::Paragraph { bytes: 1 }),
            info(table, None, ObjectKind::Chart),
        ]);
        let bytes = typed::encode(&answer);
        assert_eq!(typed::decode::<Answer>(&bytes).unwrap(), answer);
    }

    #[test]
    fn a_request_names_the_calculation_and_the_linked_book_it_read() {
        let mut model = Model::default();
        let key = model.record_external(None).unwrap();
        let mut session = Session::default();
        let id = session.add_document(model, None).unwrap();
        let (mut desk, mut clipboard) = (Desk::default(), Clipboard::default());
        let document = session.document(id).unwrap();
        let mut insert = |basis| {
            let before = document.snapshot().unwrap();
            let request = Request {
                basis,
                view: None,
                command: Command::Transaction(vec![Operation::InsertParagraph {
                    before: None,
                    text: "x".to_owned(),
                }]),
            };
            let parts = (&mut desk, &mut clipboard);
            apply(&session, id, parts, &before, &request).map_err(|refusal| refusal.error)
        };
        let first = document.snapshot().unwrap().version();
        let linked = document
            .update_external(first, &key, vec![1].into())
            .unwrap()
            .version();
        let round = document.begin_calculation(linked).unwrap();
        let computed = document.publish_calculation(round, []).unwrap().version();
        for old in [first, linked] {
            let basis = Basis {
                revision: computed.revision,
                ..eoc::desk::Revision::from(old).into()
            };
            assert!(matches!(insert(basis), Err(Error::StaleRevision)));
        }
        let read = insert(eoc::desk::Revision::from(computed).into()).unwrap();
        insert(Basis::revision(read.version.revision)).unwrap();
    }
}
