mod common;
#[allow(dead_code)]
#[path = "common/paper.rs"]
mod paper;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::stop_own_child;
use eoc::desk::{Answer, Basis, Command, Inputs, Operation, Query, Question, Request, Scope};
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Drawing, MediaKind, MediaSource,
    MediaTrack, Shape, SlideMedia, SlideSize,
};
use eoc::{Conformance, EditTarget, FileFormat, SaveTarget, Session};
use eoc_worker::{
    Action, CommitState, DOCUMENT_VIEWS, Delivery, DocumentHandle, Error, ErrorCode, EventKind,
    Failure, Handshake, MediaPhase, Outcome, Phase, Place, PlayCommand, PlaybackEvent, ResourceRef,
    SessionHandle, SessionSnapshot, Start, Surface, VIEW_FRAMES, Worker, local_handshake,
};
use paper::{attach, create, detach, objects, request, run, write};

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const SECOND: Duration = Duration::from_secs(1);
/// The credit of one stream: four chunks of 32 KiB.
const WINDOW: u64 = 128 * 1024;

fn start() -> Result<Worker, Error> {
    Worker::start(
        Path::new(env!("CARGO_BIN_EXE_eoc-worker")),
        Start::OnDemand,
        local_handshake(),
    )
}

fn open(worker: &mut Worker) -> Result<(SessionHandle, DocumentHandle), Error> {
    let session = worker.open_session()?;
    Ok((session, create(worker, session)?))
}

fn code<T>(result: Result<T, Failure>) -> ErrorCode {
    result.err().expect("a refusal").code
}

fn with_font(worker: &mut Worker) -> Result<(SessionHandle, DocumentHandle), Failure> {
    let (session, document) = open(worker)?;
    let font = worker.share(session, 1, 1, &Arc::new(LATN.to_vec()))?;
    worker.attach_font(session, document, &font)?;
    Ok((session, document))
}

/// Skips to the next event that `pick` accepts.
fn event<T>(
    worker: &mut Worker,
    session: SessionHandle,
    pick: impl Fn(EventKind) -> Option<T>,
) -> T {
    loop {
        match worker.next_event(session, 10 * SECOND).unwrap().unwrap() {
            Delivery::Event { event, .. } => {
                if let Some(found) = pick(event.kind) {
                    return found;
                }
            }
            other => panic!("{other:?}"),
        }
    }
}

fn committed(worker: &mut Worker, session: SessionHandle) -> (u64, u64) {
    event(worker, session, |kind| match kind {
        EventKind::Committed { from, to } => Some((from, to)),
        _ => None,
    })
}

fn snapshot(worker: &mut Worker, session: SessionHandle) -> SessionSnapshot {
    match worker.next_event(session, SECOND).unwrap().unwrap() {
        Delivery::Snapshot(snapshot) => snapshot,
        other => panic!("{other:?}"),
    }
}

#[test]
fn an_applied_write_keeps_its_first_result_across_links_until_it_is_confirmed()
-> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let blank = objects(&mut worker, session, document, 0)?;
    let mut ticket = worker.submit(session, document, &write(0, "x"))?;
    let sent = ticket.clone();
    assert_eq!(committed(&mut worker, session), (blank, blank + 1));
    worker.disconnect()?;
    worker.reconnect()?;
    let Outcome::Finished(Ok(first)) = worker.outcome(&ticket)? else {
        panic!("the write was applied");
    };
    assert_eq!(first.version.revision, 1);
    assert_eq!(first.changes.as_ref().unwrap().inserted.len(), 1);
    for _ in 0..2 {
        worker.resend(&mut ticket)?;
        assert_eq!(ticket, sent);
        assert_eq!(worker.wait(&ticket)?, *first);
    }
    assert_eq!(objects(&mut worker, session, document, 1)?, blank + 1);
    worker.confirm(&ticket)?;
    assert!(matches!(worker.outcome(&ticket)?, Outcome::Unknown));
    for result in [
        worker.resend(&mut ticket),
        worker.confirm(&ticket),
        worker.cancel(&ticket),
    ] {
        assert!(matches!(result, Err(Error::CommitUnknown)));
    }
    assert_eq!(code(worker.wait(&ticket)), ErrorCode::CommitUnknown);
    assert_eq!(objects(&mut worker, session, document, 1)?, blank + 1);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn a_write_cut_off_at_any_point_is_applied_once_or_not_at_all() -> Result<(), Failure> {
    let mut worker = start()?;
    let pid = worker.pid();
    let (session, document) = open(&mut worker)?;
    let blank = objects(&mut worker, session, document, 0)?;
    let mut lost = 0;
    for round in 0..40 {
        // Every fourth request is too long for a frame and travels apart.
        let text = round
            .to_string()
            .repeat(if round % 4 == 3 { 40_000 } else { 1 });
        let mut ticket = worker.submit(session, document, &write(round, &text))?;
        for _ in 0..round * 200 {
            std::hint::spin_loop();
        }
        worker.disconnect()?;
        worker.reconnect()?;
        let applied = match worker.outcome(&ticket)? {
            Outcome::NotReceived => {
                lost += 1;
                assert_eq!(code(worker.wait(&ticket)), ErrorCode::IoError);
                let count = objects(&mut worker, session, document, round)?;
                assert_eq!(count, blank + round);
                worker.resend(&mut ticket)?;
                worker.wait(&ticket)?
            }
            Outcome::Finished(result) => *result?,
            Outcome::Pending(_) => worker.wait(&ticket)?,
            Outcome::Unknown => panic!("the process never stopped"),
        };
        assert_eq!(applied.version.revision, round + 1);
        let inserted = &applied.changes.as_ref().unwrap().inserted;
        let id = *inserted.first().unwrap();
        let question = Question {
            basis: Basis::revision(round + 1),
            query: Query::Text(EditTarget::Object(id)),
        };
        let stored = worker.ask(session, document, &question)?;
        assert!(stored == Answer::Text(text), "round {round}");
        let count = objects(&mut worker, session, document, round + 1)?;
        assert_eq!(count, blank + round + 1);
        assert_eq!(worker.wait(&ticket)?, applied);
        worker.confirm(&ticket)?;
    }
    eprintln!("rounds=40 not_received={lost}");
    assert_eq!(worker.pid(), pid);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn a_restarted_process_reports_unknown_and_repeats_nothing() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let mut ticket = worker.submit(session, document, &write(0, "x"))?;
    stop_own_child(worker.pid()).map_err(Error::from)?;
    // The answer may have arrived before the process stopped, but it cannot be asked for again.
    assert!(matches!(worker.outcome(&ticket)?, Outcome::Unknown));
    assert!(matches!(
        worker.resend(&mut ticket),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(worker.reconnect(), Err(Error::InvalidHandle)));

    let mut next = start()?;
    let (session, document) = open(&mut next)?;
    let blank = objects(&mut next, session, document, 0)?;
    assert!(matches!(next.outcome(&ticket)?, Outcome::Unknown));
    let failure = next.wait(&ticket).unwrap_err();
    assert_eq!(failure.code, ErrorCode::CommitUnknown);
    assert_eq!(failure.commit, CommitState::Unknown);
    assert!(!failure.retryable && failure.actions.contains(&Action::Recover));
    assert_eq!(objects(&mut next, session, document, 0)?, blank);
    next.shutdown()?;
    Ok(())
}

#[test]
fn unconfirmed_writes_are_bounded_and_ordered_and_name_what_they_read() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let (peer, other) = open(&mut worker)?;
    let blank = objects(&mut worker, session, document, 0)?;
    let mut tickets = Vec::new();
    let refused = loop {
        let revision = tickets.len() as u64;
        match worker.submit(session, document, &write(revision, "x")) {
            Ok(ticket) => tickets.push(ticket),
            Err(failure) => break failure,
        }
        if tickets.len().is_multiple_of(16) {
            worker.wait(&tickets[tickets.len() - 1])?;
        }
    };
    assert_eq!(refused.code, ErrorCode::ResourceLimit);
    // Creating the document was the first write of this session and is already confirmed.
    assert_eq!(tickets.len(), 64);
    let aside = worker.apply(peer, other, &write(0, "y"))?;
    assert_eq!(aside.version.revision, 1);
    for (index, ticket) in tickets.iter().enumerate().rev() {
        assert_eq!(worker.wait(ticket)?.version.revision, index as u64 + 1);
    }
    worker.confirm(&tickets[1])?;
    let undo = |inputs| Request {
        basis: Basis {
            revision: 64,
            inputs,
        },
        view: None,
        command: Command::Undo,
    };
    assert_eq!(
        code(worker.submit(session, document, &undo(None))),
        ErrorCode::ResourceLimit
    );
    worker.confirm(&tickets[0])?;
    for (calculation, external) in [(3, 0), (0, 3)] {
        let stale = Inputs {
            calculation,
            external,
        };
        let old = worker.submit(session, document, &undo(Some(stale)))?;
        let failure = worker.wait(&old).unwrap_err();
        assert_eq!(failure.code, ErrorCode::StaleRevision);
        assert_eq!(failure.subject.document, Some(document.number()));
        assert_eq!(failure.subject.revision, Some(64));
        worker.confirm(&old)?;
        worker.confirm(&tickets[if calculation == 3 { 2 } else { 3 }])?;
    }
    let current = Inputs {
        calculation: 0,
        external: 0,
    };
    let last = worker.submit(session, document, &undo(Some(current)))?;
    assert_eq!(worker.wait(&last)?.version.revision, 65);
    assert_eq!(objects(&mut worker, session, document, 65)?, blank + 63);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn a_cancelled_write_reports_one_result_that_matches_the_document() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let blank = objects(&mut worker, session, document, 0)?;
    let mut revision = 0;
    for _ in 0..20 {
        let ticket = worker.submit(session, document, &write(revision, "x"))?;
        worker.cancel(&ticket)?;
        match worker.wait(&ticket) {
            Ok(update) => {
                revision += 1;
                assert_eq!(update.version.revision, revision);
            }
            Err(failure) => {
                assert_eq!(failure.code, ErrorCode::Cancelled);
                assert_eq!(failure.commit, CommitState::NotCommitted);
            }
        }
        worker.confirm(&ticket)?;
        let count = objects(&mut worker, session, document, revision)?;
        assert_eq!(count, blank + revision);
    }
    worker.shutdown()?;
    Ok(())
}

#[test]
fn a_running_calculation_shows_its_progress_and_stops_without_a_result() -> Result<(), Failure> {
    const ROWS: u32 = 20_000;
    let mut worker = start()?;
    let session = worker.open_session()?;
    let format = FileFormat::Xlsx(Conformance::Transitional);
    let document = worker.create_document(session, format)?;
    let first = Question {
        basis: Basis::revision(0),
        query: Query::Objects { first: 0, count: 1 },
    };
    let Answer::Objects(sheets) = worker.ask(session, document, &first)? else {
        panic!("the sheet")
    };
    let table = sheets[0].id;
    let column = |first_row, row_count| CellRange {
        table,
        first_row,
        first_column: 0,
        row_count,
        column_count: 1,
    };
    let set = |row, value| Operation::SetCell {
        cell: CellAddress {
            table,
            row,
            column: 0,
        },
        value,
    };
    let run = |revision, command| Request {
        basis: Basis::revision(revision),
        view: None,
        command,
    };
    // Each formula adds up a list that depends on the one above it, so there is time to watch and stop.
    let chain = vec![
        set(0, CellValue::Number(1.)),
        set(
            1,
            CellValue::Formula("=A1+1+0*SUM(SEQUENCE(200,1,A1))".to_owned()),
        ),
        Operation::FillCells {
            source: column(1, 1),
            destination: column(1, ROWS - 1),
        },
    ];
    worker.apply(session, document, &run(0, Command::Transaction(chain)))?;
    let calculate = run(
        1,
        Command::Calculate {
            scope: Scope::Edit,
            now: 45_888.,
            seed: 1,
        },
    );
    let ticket = worker.submit(session, document, &calculate)?;
    let seen = loop {
        match worker.outcome(&ticket)? {
            Outcome::Pending(progress) if progress.done > 0 => break progress,
            Outcome::Pending(_) => {}
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(seen.total, Some(u64::from(ROWS) - 1));
    assert!(seen.done < u64::from(ROWS) - 1);
    worker.cancel(&ticket)?;
    let stopped = worker.wait(&ticket).unwrap_err();
    assert_eq!(stopped.code, ErrorCode::Cancelled);
    assert_eq!(stopped.commit, CommitState::NotCommitted);
    worker.confirm(&ticket)?;

    let update = worker.apply(session, document, &calculate)?;
    assert_eq!(update.version.revision, 1);
    let report = update.calculated.unwrap();
    assert_eq!(report.evaluated as u32, ROWS - 1);
    assert_eq!((report.failed, report.pending), (0, 0));
    let last = Question {
        basis: update.version.into(),
        query: Query::Region(column(ROWS - 1, 1)),
    };
    let Answer::Region(region) = worker.ask(session, document, &last)? else {
        panic!("the last cell")
    };
    let expected = CalculatedValue::Number(f64::from(ROWS));
    assert_eq!(region.cells[0].result, Some(expected));
    let round = event(&mut worker, session, |kind| match kind {
        EventKind::Calculated { round, .. } => Some(round),
        _ => None,
    });
    assert_eq!(round, update.version.calculation);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn a_reader_that_stops_holds_only_its_window_and_nobody_else() -> Result<(), Failure> {
    let mut worker = start()?;
    let (slow, book) = with_font(&mut worker)?;
    let (quick, page) = with_font(&mut worker)?;
    run(&mut worker, slow, book, &write(0, "s"))?;
    run(&mut worker, quick, page, &write(0, "q"))?;
    for view in 1..=3 {
        attach(&mut worker, slow, book, view, (2000, 2000))?;
    }
    attach(&mut worker, quick, page, 1, (2000, 2000))?;
    let stopped = worker.paint(slow, book, 1, 1, &Surface::default())?;
    let also = worker.paint(slow, book, 2, 1, &Surface::default())?;
    assert_eq!(
        code(worker.paint(slow, book, 3, 1, &Surface::default())),
        ErrorCode::ResourceLimit
    );
    for revision in 1..12 {
        run(&mut worker, quick, page, &write(revision, "q"))?;
        run(&mut worker, slow, book, &write(revision, "s"))?;
    }
    let mut surface = Surface::default();
    worker.refresh(quick, page, (1, 12), &mut surface)?;
    assert_eq!(surface.pixels().len(), 16_000_000);
    assert!(surface.pixels().iter().any(|&byte| byte != 0));
    for update in [&stopped, &also] {
        assert_eq!(update.transfer().total(), 16_000_000);
        assert_eq!(update.transfer().buffered()?, WINDOW);
    }
    drop(also);
    let mut late = Surface::default();
    late.apply(stopped)?;
    assert_eq!(late.info().unwrap().revision, 1);
    // The cancelled stream gives its place back.
    worker.refresh(slow, book, (3, 12), &mut Surface::default())?;
    worker.shutdown()?;
    Ok(())
}

#[test]
fn changed_areas_rebuild_the_picture_and_a_lost_base_is_replaced_by_the_whole_view()
-> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = with_font(&mut worker)?;
    run(&mut worker, session, document, &write(0, "1"))?;
    for view in [1, 2] {
        attach(&mut worker, session, document, view, (400, 600))?;
    }
    let mut surface = Surface::default();
    worker.refresh(session, document, (1, 1), &mut surface)?;
    assert_eq!(surface.info().unwrap().base, None);
    for revision in 1..8 {
        run(&mut worker, session, document, &write(revision, "8"))?;
        let before = surface.info().unwrap().frame;
        worker.refresh(session, document, (1, revision + 1), &mut surface)?;
        let info = surface.info().unwrap();
        assert_eq!(info.base, Some(before));
        assert!(!info.areas.is_empty());
        let sent: u32 = info.areas.iter().map(|area| area.width * area.height).sum();
        assert!(sent < 400 * 600 / 2);
        let mut whole = Surface::default();
        worker.refresh(session, document, (2, revision + 1), &mut whole)?;
        assert!(whole.pixels() == surface.pixels());
    }
    worker.refresh(session, document, (1, 8), &mut surface)?;
    assert!(surface.info().unwrap().areas.is_empty());

    let change = worker.paint(session, document, 1, 8, &surface)?;
    let kept = surface.pixels().to_vec();
    surface.discard();
    assert_eq!(code(surface.apply(change)), ErrorCode::StaleRevision);
    assert!(surface.pixels().is_empty());
    worker.refresh(session, document, (1, 8), &mut surface)?;
    assert_eq!(surface.info().unwrap().base, None);
    assert!(surface.pixels() == kept);

    let interrupted = worker.paint(session, document, 1, 8, &Surface::default())?;
    worker.disconnect()?;
    assert_eq!(
        code(Surface::default().apply(interrupted)),
        ErrorCode::IoError
    );
    worker.reconnect()?;
    worker.refresh(session, document, (1, 8), &mut surface)?;
    assert_eq!(surface.info().unwrap().base, None);
    assert!(surface.pixels() == kept);
    let old = code(worker.refresh(session, document, (1, 7), &mut surface));
    assert_eq!(old, ErrorCode::StaleRevision);
    assert!(surface.pixels() == kept);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn unreleased_pictures_are_counted_and_released_ones_make_room() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = with_font(&mut worker)?;
    run(&mut worker, session, document, &write(0, "1"))?;
    attach(&mut worker, session, document, 1, (64, 64))?;
    let mut held = Vec::new();
    for _ in 0..VIEW_FRAMES {
        let mut surface = Surface::default();
        worker.refresh(session, document, (1, 1), &mut surface)?;
        held.push(surface);
    }
    let mut extra = Surface::default();
    assert_eq!(
        code(worker.refresh(session, document, (1, 1), &mut extra)),
        ErrorCode::ResourceLimit
    );
    let frames: Vec<_> = held.iter().map(|s| s.info().unwrap().frame).collect();
    held.remove(1);
    worker.refresh(session, document, (1, 1), &mut extra)?;
    assert!(!frames.contains(&extra.info().unwrap().frame));
    assert!(held.iter().all(|s| s.pixels() == extra.pixels()));

    let mut views = Vec::new();
    for view in 2..=DOCUMENT_VIEWS as u64 {
        attach(&mut worker, session, document, view, (64, 64))?;
        let mut surface = Surface::default();
        worker.refresh(session, document, (view, 1), &mut surface)?;
        views.push(surface);
    }
    assert_eq!(
        code(attach(&mut worker, session, document, 99, (64, 64))),
        ErrorCode::ResourceLimit
    );
    detach(&mut worker, session, document, 1)?;
    attach(&mut worker, session, document, 99, (64, 64))?;
    let mut late = Surface::default();
    worker.refresh(session, document, (99, 1), &mut late)?;
    assert!(late.pixels() == extra.pixels());
    worker.shutdown()?;
    Ok(())
}

#[test]
fn shared_bytes_belong_to_one_session_and_travel_once() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let (peer, foreign) = open(&mut worker)?;
    run(&mut worker, session, document, &write(0, "1"))?;
    attach(&mut worker, session, document, 1, (64, 64))?;
    let missing = worker
        .paint(session, document, 1, 1, &Surface::default())
        .err()
        .unwrap();
    assert_eq!(missing.code, ErrorCode::Unsupported);
    assert_eq!(missing.subject.place, Some(Place::Object(0)));
    assert_eq!(missing.subject.document, Some(document.number()));

    let mut padded = vec![0; 5];
    padded.extend(LATN);
    let all = worker.share(session, 4, 1, &Arc::new(padded))?;
    let font = ResourceRef {
        range: 5..all.range.end,
        ..all.clone()
    };
    assert_eq!(
        code(worker.attach_font(peer, foreign, &font)),
        ErrorCode::InvalidHandle
    );
    let mut older = font.clone();
    older.generation = 2;
    assert_eq!(
        code(worker.attach_font(session, document, &older)),
        ErrorCode::StaleRevision
    );
    let mut long = font.clone();
    long.range.end += 1;
    assert_eq!(
        code(worker.attach_font(session, document, &long)),
        ErrorCode::Corrupt
    );
    // Different bytes under a confirmed number prove that nothing is sent a second time.
    let decoy = Arc::new(vec![7; LATN.len() + 5]);
    assert_eq!(worker.share(session, 4, 1, &decoy)?, all);
    worker.attach_font(session, document, &font)?;
    worker.refresh(session, document, (1, 1), &mut Surface::default())?;
    assert!(matches!(
        worker.share(session, 4, 1, &Arc::new(vec![1])),
        Err(Error::Conflict)
    ));
    worker.share(session, 4, 2, &decoy)?;
    assert!(matches!(
        worker.share(session, 4, 1, &decoy),
        Err(Error::StaleRevision)
    ));
    worker.withdraw(session, 4, 2)?;
    assert_eq!(
        code(worker.open_document(
            session,
            &ResourceRef {
                generation: 2,
                ..all
            }
        )),
        ErrorCode::InvalidHandle
    );
    worker.close_session(peer)?;
    let large = Arc::new((0..3_000_000_u32).map(|n| n as u8).collect::<Vec<_>>());
    let bytes = worker.share(session, 5, 1, &large)?;
    assert_eq!(
        code(worker.open_document(session, &bytes)),
        ErrorCode::Corrupt
    );
    worker.shutdown()?;
    Ok(())
}

#[test]
fn events_are_numbered_and_a_gap_is_closed_by_a_full_snapshot() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let (peer, other) = open(&mut worker)?;
    let blank = objects(&mut worker, peer, other, 0)?;
    run(&mut worker, session, document, &write(0, "1"))?;
    let mut last = 0;
    for revision in 1..=2 {
        let Some(Delivery::Event { sequence, event }) = worker.next_event(session, SECOND)? else {
            panic!("two events belong to the first write");
        };
        last += 1;
        assert_eq!((sequence, event.revision), (last, 1), "event {revision}");
        assert_eq!(event.document, document.number());
    }
    assert_eq!(worker.next_event(session, Duration::from_millis(20))?, None);
    // Nobody reads the session while more happens than the host keeps.
    for round in 0..100 {
        run(&mut worker, session, document, &write(3 * round + 1, "2"))?;
        let undo = request(3 * round + 2, Command::Undo);
        run(&mut worker, session, document, &undo)?;
        run(&mut worker, session, document, &write(3 * round + 3, "3"))?;
    }
    let count = objects(&mut worker, session, document, 301)?;
    let current = loop {
        match worker.next_event(session, SECOND)?.unwrap() {
            Delivery::Event { sequence, .. } => {
                assert_eq!(sequence, last + 1);
                last = sequence;
            }
            Delivery::Snapshot(snapshot) => break snapshot,
            Delivery::Disconnected => panic!("the link is healthy"),
        }
    };
    assert!(current.sequence > last);
    assert_eq!(current.documents.len(), 1);
    let row = &current.documents[0];
    assert_eq!((row.document, row.revision), (document.number(), 301));
    assert_eq!(row.objects, count);
    let undo = request(301, Command::Undo);
    run(&mut worker, session, document, &undo)?;
    let Some(Delivery::Event { sequence, event }) = worker.next_event(session, SECOND)? else {
        panic!("events continue after the snapshot");
    };
    assert_eq!((sequence, event.revision), (current.sequence + 1, 302));

    worker.disconnect()?;
    loop {
        match worker.next_event(session, SECOND)?.unwrap() {
            Delivery::Disconnected => break,
            Delivery::Event { .. } => {}
            Delivery::Snapshot(_) => panic!("the link is gone"),
        }
    }
    assert!(matches!(
        worker.next_event(session, SECOND),
        Err(Error::Io(_))
    ));
    worker.reconnect()?;
    let current = snapshot(&mut worker, session);
    assert_eq!(current.documents[0].revision, 302);
    assert_eq!(
        snapshot(&mut worker, peer).documents[0].document,
        other.number()
    );
    run(&mut worker, peer, other, &write(0, "4"))?;
    assert_eq!(committed(&mut worker, peer), (blank, blank + 1));
    assert_eq!(worker.next_event(session, Duration::from_millis(20))?, None);
    worker.shutdown()?;
    Ok(())
}

fn deck() -> Vec<u8> {
    let mut session = Session::default();
    let id = session
        .create(FileFormat::Pptx(Conformance::Transitional))
        .unwrap();
    let document = session.document(id).unwrap();
    let base = document.snapshot().unwrap();
    let first = base.model().slides()[0];
    let edited = document
        .edit(base.version(), |tx| {
            tx.set_slide_size(SlideSize {
                width_emu: 12_192_000,
                height_emu: 6_858_000,
            })?;
            let last = tx.insert_slide(1)?;
            tx.insert_slide(2)?;
            for (slide, bytes) in [(first, 300_000), (last, 1_000)] {
                let drawing = Drawing {
                    left_emu: 100_000,
                    top_emu: 150_000,
                    width_emu: 1_000_000,
                    height_emu: 500_000,
                    shape: Shape::Rectangle,
                };
                let source = MediaSource::Embedded {
                    mime: "audio/wav".into(),
                    bytes: vec![bytes as u8; bytes].into(),
                };
                let mut media = SlideMedia::new(MediaKind::Audio, source);
                if slide == first {
                    media.track = MediaTrack::Across(2);
                }
                tx.insert_slide_media(slide, drawing, media)?;
            }
            Ok(())
        })
        .unwrap();
    session.encode(&edited, SaveTarget::NewFile).unwrap()
}

fn phases(worker: &mut Worker, session: SessionHandle, count: usize) -> Vec<PlaybackEvent> {
    (0..count)
        .map(|_| {
            event(worker, session, |kind| match kind {
                EventKind::Playback(event) => Some(event),
                _ => None,
            })
        })
        .collect()
}

#[test]
fn a_show_continues_after_a_lost_link_without_repeating_a_step() -> Result<(), Failure> {
    let mut worker = start()?;
    let session = worker.open_session()?;
    let file = worker.share(session, 1, 1, &Arc::new(deck()))?;
    let document = worker.open_document(session, &file)?;
    let loaded = event(&mut worker, session, |kind| match kind {
        EventKind::Loading { done, total } => Some((done, total)),
        _ => None,
    });
    assert_eq!(loaded.0, loaded.1);
    let play = |worker: &mut Worker, now, command| worker.play(session, document, 0, now, command);
    assert_eq!(
        code(play(&mut worker, 0, PlayCommand::Advance)),
        ErrorCode::InvalidHandle
    );
    let begin = PlayCommand::Start {
        slide: None,
        target: 1,
    };
    let first = play(&mut worker, 0, begin)?;
    assert_eq!(first.slide, Some(0));
    let started = phases(&mut worker, session, 2);
    assert_eq!(
        started.iter().map(|e| e.phase).collect::<Vec<_>>(),
        [Phase::Accepted, Phase::FrameReady]
    );
    let shown = play(&mut worker, 5, PlayCommand::Presented { page: first.page })?;
    assert_eq!(shown.page, first.page);
    assert_eq!(phases(&mut worker, session, 1)[0].phase, Phase::Presented);

    let sound = PlayCommand::MediaPlay {
        object: 0,
        duration_ms: 60_000,
    };
    let media = play(&mut worker, 10, sound)?.media[0];
    assert_eq!(media.phase, MediaPhase::Playing);
    let bytes = worker
        .media(session, document, media.instance, media.generation)?
        .read_to_end()?;
    assert_eq!(bytes, vec![300_000_usize as u8; 300_000]);
    let second = play(&mut worker, 20, PlayCommand::NextPage)?;
    assert_ne!(second.page, first.page);
    assert_eq!(second.media[0].instance, media.instance);
    assert_eq!(second.media[0].generation, media.generation);

    worker.disconnect()?;
    worker.reconnect()?;
    let state = snapshot(&mut worker, session);
    assert_eq!(state.documents[0].playback.as_ref(), Some(&second));
    assert_eq!(
        worker.next_event(session, Duration::from_millis(20))?,
        None,
        "a calibrated session repeats no trigger"
    );
    let seek = PlayCommand::MediaSeek {
        instance: media.instance,
        generation: media.generation,
        position_ms: 1_000,
    };
    let moved = play(&mut worker, 30, seek)?.media[0];
    assert_eq!(moved.position_ms, 1_000);
    assert_ne!(moved.generation, media.generation);
    assert_eq!(code(play(&mut worker, 31, seek)), ErrorCode::StaleRevision);
    assert_eq!(
        code(worker.media(session, document, media.instance, media.generation)),
        ErrorCode::StaleRevision
    );
    let lost = PlayCommand::MediaLost {
        instance: moved.instance,
        generation: moved.generation,
    };
    assert_eq!(
        play(&mut worker, 32, lost)?.media[0].phase,
        MediaPhase::Failed
    );
    let back = play(&mut worker, 40, PlayCommand::Jump { slide: 0 })?;
    assert_eq!(back.slide, Some(0));
    assert!(back.page != first.page && back.page != second.page);
    assert!(back.media.is_empty());

    let saved = worker.export(session, document, 0)?.read_to_end()?;
    let mut check = Session::default();
    let id = check.open_bytes(&saved).unwrap();
    let copy = check.document(id).unwrap().snapshot().unwrap();
    assert_eq!(copy.model().slides().len(), 3);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn an_older_protocol_and_missing_features_are_refused_by_name() -> Result<(), Error> {
    let program = Path::new(env!("CARGO_BIN_EXE_eoc-worker"));
    let local = local_handshake();
    let mut old = local;
    old.protocol = 1;
    let refused = Worker::start(program, Start::OnDemand, old).err().unwrap();
    assert!(matches!(
        refused,
        Error::VersionMismatch { expected, actual } if expected == old && actual == local
    ));
    let failure = Failure::from(refused);
    assert_eq!(failure.code, ErrorCode::VersionMismatch);
    assert_eq!(failure.actions, [Action::Update]);

    let mut plain = local;
    plain.features &= !(Handshake::RECONNECT
        | Handshake::RESOURCES
        | Handshake::FRAMES
        | Handshake::EVENTS
        | Handshake::PLAYBACK);
    let mut worker = Worker::start(program, Start::OnDemand, plain)?;
    let (session, document) = open(&mut worker)?;
    assert!(matches!(
        worker.share(session, 1, 1, &Arc::new(vec![1; 9])),
        Err(Error::Unsupported)
    ));
    assert_eq!(
        code(worker.paint(session, document, 0, 0, &Surface::default())),
        ErrorCode::Unsupported
    );
    assert_eq!(
        code(worker.play(session, document, 0, 0, PlayCommand::Tick)),
        ErrorCode::Unsupported
    );
    assert!(matches!(
        worker.next_event(session, SECOND),
        Err(Error::Unsupported)
    ));
    run(&mut worker, session, document, &write(0, "1")).unwrap();
    worker.disconnect()?;
    assert!(matches!(worker.reconnect(), Err(Error::Unsupported)));
    let lost = code(run(&mut worker, session, document, &write(1, "2")));
    assert_eq!(lost, ErrorCode::CommitUnknown);
    Ok(())
}
