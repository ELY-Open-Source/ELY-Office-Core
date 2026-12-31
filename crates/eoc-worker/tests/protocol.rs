mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::stop_own_child;
use eoc::model::{Drawing, MediaKind, MediaSource, MediaTrack, Shape, SlideMedia, SlideSize};
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use eoc_worker::Command::{InsertAtom, Inspect, Undo};
use eoc_worker::{
    Action, CommitState, DOCUMENT_VIEWS, Delivery, DocumentHandle, Error, ErrorCode, EventKind,
    Failure, Handshake, Inputs, MediaPhase, Outcome, Phase, Place, PlayCommand, PlaybackEvent,
    ResourceRef, SessionHandle, SessionSnapshot, Start, Surface, VIEW_FRAMES, ViewRequest, Worker,
    local_handshake,
};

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
    Ok((session, worker.new_document(session)?))
}

fn code<T>(result: Result<T, Failure>) -> ErrorCode {
    result.err().expect("a refusal").code
}

fn insert(text: &str) -> eoc_worker::Command {
    InsertAtom(text.into())
}

fn view(revision: u64, width: u32, height: u32) -> ViewRequest {
    ViewRequest {
        view: 1,
        revision,
        width,
        height,
        scale: 2.,
        scroll: 0,
    }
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
fn an_applied_write_keeps_its_first_result_across_links_until_it_is_confirmed() -> Result<(), Error>
{
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let ticket = worker.submit(session, document, 0, &insert("x"), None)?;
    assert_eq!(committed(&mut worker, session), (0, 1));
    worker.disconnect()?;
    worker.reconnect()?;
    let Outcome::Finished(Ok(first)) = worker.outcome(ticket)? else {
        panic!("the write was applied");
    };
    assert_eq!((first.revision, first.count), (1, 1));
    for _ in 0..2 {
        assert_eq!(worker.resend(ticket)?, ticket);
        assert_eq!(worker.wait(ticket)?, first);
    }
    assert_eq!(worker.execute(session, document, 1, &Inspect)?, first);
    worker.confirm(ticket)?;
    assert!(matches!(worker.outcome(ticket)?, Outcome::Unknown));
    for result in [
        worker.resend(ticket).map(|_| ()),
        worker.wait(ticket).map(|_| ()),
        worker.confirm(ticket),
        worker.cancel(ticket),
    ] {
        assert!(matches!(result, Err(Error::CommitUnknown)));
    }
    assert_eq!(worker.execute(session, document, 1, &Inspect)?, first);
    worker.shutdown()
}

#[test]
fn a_write_cut_off_at_any_point_is_applied_once_or_not_at_all() -> Result<(), Error> {
    let mut worker = start()?;
    let pid = worker.pid();
    let (session, document) = open(&mut worker)?;
    let mut revision = 0;
    let mut lost = 0;
    for round in 0..40 {
        let text = round.to_string();
        let mut ticket = worker.submit(session, document, revision, &insert(&text), None)?;
        for _ in 0..round * 200 {
            std::hint::spin_loop();
        }
        worker.disconnect()?;
        worker.reconnect()?;
        let applied = match worker.outcome(ticket)? {
            Outcome::NotReceived => {
                lost += 1;
                assert!(matches!(worker.wait(ticket), Err(Error::Io(_))));
                let state = worker.execute(session, document, revision, &Inspect)?;
                assert_eq!(state.count as u64, revision);
                ticket = worker.resend(ticket)?;
                worker.wait(ticket)?
            }
            Outcome::Finished(result) => result?,
            Outcome::Pending => worker.wait(ticket)?,
            Outcome::Unknown => panic!("the process never stopped"),
        };
        revision += 1;
        assert_eq!(
            (applied.revision, applied.count as u64),
            (revision, revision)
        );
        assert_eq!(applied.last.as_deref(), Some(text.as_str()));
        assert_eq!(
            worker.execute(session, document, revision, &Inspect)?,
            applied
        );
        assert_eq!(worker.wait(ticket)?, applied);
        worker.confirm(ticket)?;
    }
    eprintln!("rounds=40 not_received={lost}");
    assert_eq!(worker.pid(), pid);
    worker.shutdown()
}

#[test]
fn a_restarted_process_reports_unknown_and_repeats_nothing() -> Result<(), Error> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let ticket = worker.submit(session, document, 0, &insert("x"), None)?;
    stop_own_child(worker.pid())?;
    // The answer may have arrived before the process stopped, but it cannot be asked for again.
    assert!(matches!(worker.outcome(ticket)?, Outcome::Unknown));
    assert!(matches!(worker.resend(ticket), Err(Error::InvalidHandle)));
    assert!(matches!(worker.reconnect(), Err(Error::InvalidHandle)));

    let mut next = start()?;
    let (session, document) = open(&mut next)?;
    assert!(matches!(next.outcome(ticket)?, Outcome::Unknown));
    let refused = next.wait(ticket).unwrap_err();
    let failure = Failure::from(refused);
    assert_eq!(failure.code, ErrorCode::CommitUnknown);
    assert_eq!(failure.commit, CommitState::Unknown);
    assert!(!failure.retryable && failure.actions.contains(&Action::Recover));
    assert_eq!(next.execute(session, document, 0, &Inspect)?.count, 0);
    next.shutdown()
}

#[test]
fn unconfirmed_writes_are_bounded_and_ordered_and_name_what_they_read() -> Result<(), Error> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let (peer, other) = open(&mut worker)?;
    let mut tickets = Vec::new();
    let refused = loop {
        let revision = tickets.len() as u64;
        match worker.submit(session, document, revision, &insert("x"), None) {
            Ok(ticket) => tickets.push(ticket),
            Err(error) => break error,
        }
        if tickets.len().is_multiple_of(16) {
            worker.wait(tickets[tickets.len() - 1])?;
        }
    };
    assert!(matches!(refused, Error::ResourceLimit));
    // Opening the document was the first write of this session and is already confirmed.
    assert_eq!(tickets.len(), 64);
    assert_eq!(worker.execute(peer, other, 0, &insert("y"))?.revision, 1);
    for (index, &ticket) in tickets.iter().enumerate().rev() {
        assert_eq!(worker.wait(ticket)?.revision, index as u64 + 1);
    }
    worker.confirm(tickets[1])?;
    assert!(matches!(
        worker.submit(session, document, 64, &Undo, None),
        Err(Error::ResourceLimit)
    ));
    worker.confirm(tickets[0])?;
    let stale = Inputs {
        calculation: 3,
        external: 0,
    };
    let current = Inputs {
        calculation: 0,
        external: 0,
    };
    let old = worker.submit(session, document, 64, &Undo, Some(stale))?;
    assert!(matches!(worker.wait(old), Err(Error::StaleRevision)));
    let undo = worker.submit(session, document, 64, &Undo, Some(current))?;
    assert_eq!(worker.wait(undo)?.count, 63);
    assert!(matches!(
        worker.submit(session, document, 65, &Inspect, None),
        Err(Error::Unsupported)
    ));
    worker.shutdown()
}

#[test]
fn a_cancelled_write_reports_one_result_that_matches_the_document() -> Result<(), Error> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let mut revision = 0;
    for _ in 0..20 {
        let ticket = worker.submit(session, document, revision, &insert("x"), None)?;
        worker.cancel(ticket)?;
        match worker.wait(ticket) {
            Ok(state) => {
                revision += 1;
                assert_eq!(state.revision, revision);
            }
            Err(error) => assert!(matches!(error, Error::Cancelled)),
        }
        worker.confirm(ticket)?;
        let state = worker.execute(session, document, revision, &Inspect)?;
        assert_eq!(state.count as u64, revision);
    }
    worker.shutdown()
}

#[test]
fn a_reader_that_stops_holds_only_its_window_and_nobody_else() -> Result<(), Failure> {
    let mut worker = start()?;
    let (slow, book) = with_font(&mut worker)?;
    let (quick, page) = with_font(&mut worker)?;
    worker.execute(slow, book, 0, &insert("s"))?;
    worker.execute(quick, page, 0, &insert("q"))?;
    let large = view(1, 2000, 2000);
    let stopped = worker.render(slow, book, &large, &Surface::default())?;
    let mut second = large;
    second.view = 2;
    let also = worker.render(slow, book, &second, &Surface::default())?;
    second.view = 3;
    assert_eq!(
        code(worker.render(slow, book, &second, &Surface::default())),
        ErrorCode::ResourceLimit
    );
    for revision in 1..12 {
        worker.execute(quick, page, revision, &insert("q"))?;
        worker.execute(slow, book, revision, &insert("s"))?;
    }
    let mut surface = Surface::default();
    let mut shown = view(12, 2000, 2000);
    worker.refresh(quick, page, &shown, &mut surface)?;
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
    shown.view = 3;
    worker.refresh(slow, book, &shown, &mut Surface::default())?;
    worker.shutdown()?;
    Ok(())
}

#[test]
fn changed_areas_rebuild_the_picture_and_a_lost_base_is_replaced_by_the_whole_view()
-> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = with_font(&mut worker)?;
    worker.execute(session, document, 0, &insert("1"))?;
    let mut surface = Surface::default();
    worker.refresh(session, document, &view(1, 400, 600), &mut surface)?;
    assert_eq!(surface.info().unwrap().base, None);
    for revision in 1..8 {
        worker.execute(session, document, revision, &insert("8"))?;
        let request = view(revision + 1, 400, 600);
        let before = surface.info().unwrap().frame;
        worker.refresh(session, document, &request, &mut surface)?;
        let info = surface.info().unwrap();
        assert_eq!(info.base, Some(before));
        assert!(!info.areas.is_empty());
        let sent: u32 = info.areas.iter().map(|area| area.width * area.height).sum();
        assert!(sent < 400 * 600 / 2);
        let mut whole = Surface::default();
        let fresh = ViewRequest { view: 2, ..request };
        worker.refresh(session, document, &fresh, &mut whole)?;
        assert!(whole.pixels() == surface.pixels());
    }
    let same = view(8, 400, 600);
    worker.refresh(session, document, &same, &mut surface)?;
    assert!(surface.info().unwrap().areas.is_empty());

    let change = worker.render(session, document, &same, &surface)?;
    let kept = surface.pixels().to_vec();
    surface.discard();
    assert_eq!(code(surface.apply(change)), ErrorCode::StaleRevision);
    assert!(surface.pixels().is_empty());
    worker.refresh(session, document, &same, &mut surface)?;
    assert_eq!(surface.info().unwrap().base, None);
    assert!(surface.pixels() == kept);

    let interrupted = worker.render(session, document, &same, &Surface::default())?;
    worker.disconnect()?;
    assert_eq!(
        code(Surface::default().apply(interrupted)),
        ErrorCode::IoError
    );
    worker.reconnect()?;
    worker.refresh(session, document, &same, &mut surface)?;
    assert_eq!(surface.info().unwrap().base, None);
    assert!(surface.pixels() == kept);
    let old = code(worker.refresh(session, document, &view(7, 400, 600), &mut surface));
    assert_eq!(old, ErrorCode::StaleRevision);
    assert!(surface.pixels() == kept);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn unreleased_pictures_are_counted_and_released_ones_make_room() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = with_font(&mut worker)?;
    worker.execute(session, document, 0, &insert("1"))?;
    let request = view(1, 64, 64);
    let mut held = Vec::new();
    for _ in 0..VIEW_FRAMES {
        let mut surface = Surface::default();
        worker.refresh(session, document, &request, &mut surface)?;
        held.push(surface);
    }
    let mut extra = Surface::default();
    assert_eq!(
        code(worker.refresh(session, document, &request, &mut extra)),
        ErrorCode::ResourceLimit
    );
    let frames: Vec<_> = held.iter().map(|s| s.info().unwrap().frame).collect();
    held.remove(1);
    worker.refresh(session, document, &request, &mut extra)?;
    assert!(!frames.contains(&extra.info().unwrap().frame));
    assert!(held.iter().all(|s| s.pixels() == extra.pixels()));

    let mut views = Vec::new();
    for view in 2..=DOCUMENT_VIEWS as u64 {
        let mut surface = Surface::default();
        let next = ViewRequest { view, ..request };
        worker.refresh(session, document, &next, &mut surface)?;
        views.push(surface);
    }
    let next = ViewRequest {
        view: 99,
        ..request
    };
    let mut late = Surface::default();
    assert_eq!(
        code(worker.refresh(session, document, &next, &mut late)),
        ErrorCode::ResourceLimit
    );
    worker.close_view(session, document, 1)?;
    worker.refresh(session, document, &next, &mut late)?;
    assert!(late.pixels() == extra.pixels());
    worker.shutdown()?;
    Ok(())
}

#[test]
fn shared_bytes_belong_to_one_session_and_travel_once() -> Result<(), Failure> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let (peer, foreign) = open(&mut worker)?;
    worker.execute(session, document, 0, &insert("1"))?;
    let missing = worker
        .render(session, document, &view(1, 64, 64), &Surface::default())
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
    worker.refresh(session, document, &view(1, 64, 64), &mut Surface::default())?;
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
fn events_are_numbered_and_a_gap_is_closed_by_a_full_snapshot() -> Result<(), Error> {
    let mut worker = start()?;
    let (session, document) = open(&mut worker)?;
    let (peer, other) = open(&mut worker)?;
    worker.execute(session, document, 0, &insert("1"))?;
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
        worker.execute(session, document, 3 * round + 1, &insert("2"))?;
        worker.execute(session, document, 3 * round + 2, &Undo)?;
        worker.execute(session, document, 3 * round + 3, &insert("3"))?;
    }
    let state = worker.execute(session, document, 301, &Inspect)?;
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
    assert_eq!(row.objects, state.count as u64);
    worker.execute(session, document, 301, &Undo)?;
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
    worker.execute(peer, other, 0, &insert("4"))?;
    assert_eq!(committed(&mut worker, peer), (0, 1));
    assert_eq!(worker.next_event(session, Duration::from_millis(20))?, None);
    worker.shutdown()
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
        code(worker.render(session, document, &view(0, 9, 9), &Surface::default())),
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
    worker.execute(session, document, 0, &insert("1"))?;
    worker.disconnect()?;
    assert!(matches!(worker.reconnect(), Err(Error::Unsupported)));
    assert!(matches!(
        worker.execute(session, document, 1, &insert("2")),
        Err(Error::CommitUnknown)
    ));
    Ok(())
}
