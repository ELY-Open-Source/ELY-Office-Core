//! Acceptance flow A41: blocked pictures, a lost base, a lost link and closed views, over many rounds.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eoc_worker::Command::{InsertAtom, Inspect};
use eoc_worker::{
    DOCUMENT_VIEWS, Delivery, DocumentHandle, Error, ErrorCode, EventKind, Failure, Outcome,
    SessionHandle, Start, Surface, VIEW_FRAMES, ViewRequest, Worker, local_handshake,
};

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
/// The credit of one stream: four chunks of 32 KiB.
const WINDOW: u64 = 128 * 1024;
/// More rounds than pictures or views fit, so nothing that stays occupied can hide.
const ROUNDS: u64 = (VIEW_FRAMES * DOCUMENT_VIEWS + 2) as u64;

fn request(view: u64, revision: u64) -> ViewRequest {
    ViewRequest {
        view,
        revision,
        width: 300,
        height: 300,
        scale: 1.,
        scroll: 0,
    }
}

fn insert(text: &str) -> eoc_worker::Command {
    InsertAtom(text.into())
}

/// Revisions committed since the last call, taken from the event stream.
fn commits(worker: &mut Worker, session: SessionHandle, until: u64) -> Vec<u64> {
    let mut seen = Vec::new();
    while seen.last() != Some(&until) {
        match worker.next_event(session, Duration::from_secs(10)).unwrap() {
            Some(Delivery::Event { event, .. }) => {
                if let EventKind::Committed { to, .. } = event.kind {
                    seen.push(to);
                }
            }
            other => panic!("{other:?}"),
        }
    }
    seen
}

fn picture(
    worker: &mut Worker,
    session: SessionHandle,
    document: DocumentHandle,
    request: &ViewRequest,
) -> Result<Vec<u8>, Failure> {
    let mut surface = Surface::default();
    worker.refresh(session, document, request, &mut surface)?;
    worker.close_view(session, document, request.view)?;
    Ok(surface.pixels().to_vec())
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
    let document = worker.new_document(session)?;
    let font = worker.share(session, 1, 1, &Arc::new(LATN.to_vec()))?;
    worker.attach_font(session, document, &font)?;
    let mut revision = 0;
    let mut shown = Surface::default();
    for round in 0..ROUNDS {
        // Nobody reads these pictures. The next one is refused by name and the queue stays bounded.
        let mut blocked = Vec::new();
        let refusal = loop {
            let view = 10 + blocked.len() as u64;
            let next = worker.render(
                session,
                document,
                &request(view, revision),
                &Surface::default(),
            );
            match next {
                Ok(update) => blocked.push(update),
                Err(failure) => break failure,
            }
            assert!(blocked.len() <= DOCUMENT_VIEWS, "round {round}");
        };
        assert_eq!(refusal.code, ErrorCode::ResourceLimit);
        assert!(!blocked.is_empty());

        // Input is accepted, and each write ends in exactly one commit.
        let mut tickets = Vec::new();
        for step in 0..3 {
            let ticket = worker.submit(session, document, revision + step, &insert("e"), None)?;
            assert_eq!(worker.wait(ticket)?.revision, revision + step + 1);
            tickets.push(ticket);
        }
        let first = revision + 1;
        revision += 3;
        assert_eq!(
            commits(&mut worker, session, revision),
            (first..=revision).collect::<Vec<_>>()
        );
        for update in &blocked {
            assert_eq!(update.transfer().buffered()?, WINDOW);
        }

        // One download is cancelled, the link breaks under the others, and the base is lost.
        blocked.pop();
        let lost = round % 2 == 0;
        if lost {
            worker.disconnect()?;
            worker.reconnect()?;
            // Events of a lost link are not repeated. The full state takes their place.
            let next = worker.next_event(session, Duration::from_secs(10))?;
            let Some(Delivery::Snapshot(state)) = next else {
                panic!("{next:?}")
            };
            assert_eq!(state.documents[0].revision, revision);
        }
        for (step, ticket) in tickets.iter().enumerate() {
            let Outcome::Finished(Ok(state)) = worker.outcome(*ticket)? else {
                panic!("round {round} write {step}")
            };
            assert_eq!(state.revision, first + step as u64);
            worker.confirm(*ticket)?;
        }
        for update in blocked {
            let view = update.info.view;
            let mut late = Surface::default();
            let applied = late.apply(update);
            if lost {
                assert_eq!(applied.err().unwrap().code, ErrorCode::IoError);
                assert!(late.info().is_none() && late.pixels().is_empty());
            } else {
                applied?;
                assert_eq!(late.info().unwrap().revision, first - 1);
            }
            worker.close_view(session, document, view)?;
        }
        if round % 3 == 0 {
            shown.discard();
        }
        worker.refresh(session, document, &request(1, revision), &mut shown)?;
        let whole = picture(&mut worker, session, document, &request(2, revision))?;
        assert!(shown.pixels() == whole, "round {round}");
        assert!(whole.iter().any(|&byte| byte != 0));

        // An answer from before the edits cannot be written over the new state.
        assert!(matches!(
            worker.execute(session, document, first - 1, &insert("old")),
            Err(Error::StaleRevision)
        ));
        let state = worker.execute(session, document, revision, &Inspect)?;
        assert_eq!((state.revision, state.count as u64), (revision, revision));
    }
    worker.close_session(session)?;
    let late = worker.render(session, document, &request(1, revision), &shown);
    assert_eq!(late.err().unwrap().code, ErrorCode::InvalidHandle);
    worker.shutdown()?;
    Ok(())
}
