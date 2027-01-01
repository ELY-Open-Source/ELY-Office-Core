//! Acceptance flow A41: blocked pictures, a lost base, a lost link and closed views, over many rounds.

use std::num::NonZeroU64;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eoc::desk::{Basis, Command, Operation, Request};
use eoc::model::ObjectId;
use eoc::render::{Layout, Viewport};
use eoc::{Conformance, FileFormat};
use eoc_worker::{
    DOCUMENT_VIEWS, Delivery, DocumentHandle, ErrorCode, EventKind, Failure, Outcome,
    SessionHandle, Start, Surface, VIEW_FRAMES, Worker, local_handshake,
};

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
/// The credit of one stream: four chunks of 32 KiB.
const WINDOW: u64 = 128 * 1024;
/// More rounds than pictures or views fit, so nothing that stays occupied can hide.
const ROUNDS: u64 = (VIEW_FRAMES * DOCUMENT_VIEWS + 2) as u64;

struct Paper {
    worker: Worker,
    session: SessionHandle,
    document: DocumentHandle,
    revision: u64,
}

impl Paper {
    fn run(&mut self, view: u64, command: Command) -> Result<(), Failure> {
        let request = Request {
            basis: Basis::revision(self.revision),
            view: Some(view),
            command,
        };
        self.worker.apply(self.session, self.document, &request)?;
        Ok(())
    }

    fn attach(&mut self, view: u64) -> Result<(), Failure> {
        let side = NonZeroU64::new(19_050_000).unwrap();
        let layout = Layout {
            content_width_emu: side,
            content_height_emu: side,
        };
        self.run(view, Command::AttachView(layout))?;
        let viewport = Viewport::new(300, 300, 0.5, 1.).unwrap();
        self.run(view, Command::SetViewport(viewport))
    }

    /// The whole picture of a view that has shown nothing before.
    fn picture(&mut self, view: u64) -> Result<Vec<u8>, Failure> {
        self.attach(view)?;
        let mut surface = Surface::default();
        self.refresh(view, &mut surface)?;
        self.run(view, Command::DetachView)?;
        Ok(surface.pixels().to_vec())
    }

    fn refresh(&mut self, view: u64, surface: &mut Surface) -> Result<(), Failure> {
        let (session, document) = (self.session, self.document);
        let worker = &mut self.worker;
        let update = worker.paint(session, document, view, self.revision, surface)?;
        surface.apply(update)
    }
}

/// Puts a line above everything else, where each view sees it.
fn insert(revision: u64, before: Option<ObjectId>) -> Request {
    Request {
        basis: Basis::revision(revision),
        view: None,
        command: Command::Transaction(vec![Operation::InsertParagraph {
            before,
            text: revision.to_string(),
        }]),
    }
}

/// Revisions committed since the last call, taken from the event stream.
fn commits(worker: &mut Worker, session: SessionHandle, until: u64) -> Vec<u64> {
    let mut seen = Vec::new();
    while seen.last() != Some(&until) {
        match worker.next_event(session, Duration::from_secs(10)).unwrap() {
            Some(Delivery::Event { event, .. }) => {
                if let EventKind::Committed { .. } = event.kind {
                    seen.push(event.revision);
                }
            }
            other => panic!("{other:?}"),
        }
    }
    seen
}

#[test]
fn a41_blocked_pictures_never_block_input_and_every_round_frees_what_it_used() -> Result<(), Failure>
{
    let mut worker = Worker::start(
        Path::new(env!("CARGO_BIN_EXE_eoc-worker")),
        Start::OnDemand,
        local_handshake(),
    )?;
    let session = worker.open_session()?;
    let format = FileFormat::Docx(Conformance::Transitional);
    let document = worker.create_document(session, format)?;
    let font = worker.share(session, 1, 1, &Arc::new(LATN.to_vec()))?;
    worker.attach_font(session, document, &font)?;
    let mut paper = Paper {
        worker,
        session,
        document,
        revision: 0,
    };
    paper.attach(1)?;
    let mut shown = Surface::default();
    let mut last = Vec::new();
    let mut top = None;
    for round in 0..ROUNDS {
        // Nobody reads these pictures. The next one is refused by name and the queue stays bounded.
        let mut blocked = Vec::new();
        let refusal = loop {
            let view = 10 + blocked.len() as u64;
            paper.attach(view)?;
            let next =
                paper
                    .worker
                    .paint(session, document, view, paper.revision, &Surface::default());
            match next {
                Ok(update) => blocked.push(update),
                Err(failure) => {
                    paper.run(view, Command::DetachView)?;
                    break failure;
                }
            }
            assert!(blocked.len() < DOCUMENT_VIEWS, "round {round}");
        };
        assert_eq!(refusal.code, ErrorCode::ResourceLimit);
        assert!(!blocked.is_empty());

        // Input is accepted, and each write ends in exactly one commit.
        let mut tickets = Vec::new();
        for step in 1..=3 {
            let request = insert(paper.revision, top);
            let ticket = paper.worker.submit(session, document, &request)?;
            let update = paper.worker.wait(&ticket)?;
            paper.revision += 1;
            assert_eq!(update.version.revision, paper.revision, "write {step}");
            top = update.changes.unwrap().inserted.first().copied();
            tickets.push(ticket);
        }
        let first = paper.revision - 2;
        assert_eq!(
            commits(&mut paper.worker, session, paper.revision),
            (first..=paper.revision).collect::<Vec<_>>()
        );
        for update in &blocked {
            assert_eq!(update.transfer().buffered()?, WINDOW);
        }

        // One download is cancelled, the link breaks under the others, and the base is lost.
        let gone = blocked.pop().unwrap();
        let mut views = vec![gone.info.view];
        drop(gone);
        let lost = round % 2 == 0;
        if lost {
            paper.worker.disconnect()?;
            paper.worker.reconnect()?;
            // Events of a lost link are not repeated. The full state takes their place.
            let next = paper.worker.next_event(session, Duration::from_secs(10))?;
            let Some(Delivery::Snapshot(state)) = next else {
                panic!("{next:?}")
            };
            assert_eq!(state.documents[0].revision, paper.revision);
        }
        for (step, ticket) in tickets.iter().enumerate() {
            let Outcome::Finished(Ok(update)) = paper.worker.outcome(ticket)? else {
                panic!("round {round} write {step}")
            };
            assert_eq!(update.version.revision, first + step as u64);
            paper.worker.confirm(ticket)?;
        }
        for update in blocked {
            views.push(update.info.view);
            let mut late = Surface::default();
            let applied = late.apply(update);
            if lost {
                assert_eq!(applied.err().unwrap().code, ErrorCode::IoError);
                assert!(late.info().is_none() && late.pixels().is_empty());
            } else {
                applied?;
                assert_eq!(late.info().unwrap().revision, first - 1);
            }
        }
        for view in views {
            paper.run(view, Command::DetachView)?;
        }
        if round % 3 == 0 {
            shown.discard();
        }
        paper.refresh(1, &mut shown)?;
        let whole = paper.picture(2)?;
        assert!(shown.pixels() == whole, "round {round}");
        assert!(whole != last, "round {round}");
        last = whole;

        // An answer from before the edits cannot be written over the new state.
        let old = paper
            .worker
            .apply(session, document, &insert(first - 1, top));
        assert_eq!(old.unwrap_err().code, ErrorCode::StaleRevision);
    }
    paper.worker.close_session(session)?;
    let late = paper
        .worker
        .paint(session, document, 1, paper.revision, &shown);
    assert_eq!(late.err().unwrap().code, ErrorCode::InvalidHandle);
    paper.worker.shutdown()?;
    Ok(())
}
