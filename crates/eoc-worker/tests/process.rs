mod common;
#[allow(dead_code)]
#[path = "common/paper.rs"]
mod paper;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command as Process, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::stop_own_child;
use eoc::desk::{Command, Request};
use eoc_worker::{
    BATCH_REVISIONS, Error, ErrorCode, Failure, Handshake, Start, Worker, local_handshake,
};
use paper::{DOCX, create, objects, request, run, write};

fn executable() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_eoc-worker"))
}

#[test]
fn a_direct_launch_without_the_authorized_channel_exits_before_ready() -> std::io::Result<()> {
    let mut command = Process::new(executable());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::DETACHED_PROCESS;
        command.creation_flags(DETACHED_PROCESS);
    }
    let output = command.env_clear().stdin(Stdio::null()).output()?;
    assert!(output.status.code().is_some_and(|code| code != 0));
    assert!(output.stdout.is_empty());
    let diagnostic = std::str::from_utf8(&output.stderr).unwrap();
    assert_eq!(diagnostic.lines().count(), 1);
    assert!(diagnostic.starts_with("stage="));
    assert!(!diagnostic.contains("stage=ready"));
    assert!(diagnostic.split_whitespace().all(|field| {
        field.split_once('=').is_some_and(|(key, value)| {
            matches!(key, "stage" | "status" | "kind" | "os") && !value.is_empty()
        })
    }));
    Ok(())
}

#[test]
fn on_demand_launch_negotiates_the_local_build_and_is_already_active() -> Result<(), Error> {
    let local = local_handshake();
    let started = Instant::now();
    let mut worker = Worker::start(executable(), Start::OnDemand, local)?;
    let elapsed = started.elapsed();
    assert_ne!(worker.pid(), 0);
    assert_ne!(worker.pid(), std::process::id());
    assert_eq!(worker.handshake(), local);
    let costs = worker.timings();
    assert!(!costs.launch.is_zero() && costs.launch <= elapsed);
    assert!(costs.takeover.is_none());
    assert!(costs.replenishment.is_none());
    assert!(matches!(worker.takeover(), Err(Error::Conflict)));
    assert!(worker.timings().takeover.is_none());
    let session = worker.open_session()?;
    worker.close_session(session)?;
    worker.shutdown()?;
    eprintln!("on_demand_launch_ns={}", costs.launch.as_nanos());
    Ok(())
}

#[test]
fn handshake_cannot_grant_features_or_limits_missing_on_either_side() -> Result<(), Error> {
    let local = local_handshake();
    let mut offer = local;
    offer.features = !Handshake::TAKEOVER;
    offer.max_message_bytes = u32::MAX;
    offer.max_in_flight = u32::MAX;
    offer.max_in_flight_bytes = u64::MAX;
    offer.shared_memory = true;
    offer.pixel_formats = u32::MAX;
    for start in [Start::Idle, Start::Replenish] {
        assert!(matches!(
            Worker::start(executable(), start, offer),
            Err(Error::Unsupported)
        ));
    }
    let mut worker = Worker::start(executable(), Start::OnDemand, offer)?;
    let mut expected = local;
    expected.features &= offer.features;
    assert_eq!(worker.handshake(), expected);
    let session = worker.open_session()?;
    let document = create(&mut worker, session)?;
    worker.close_document(session, document)?;
    worker.close_session(session)?;
    worker.shutdown()
}

#[test]
fn disabled_operations_leave_session_cleanup_and_shutdown_available() -> Result<(), Error> {
    let mut no_sessions = local_handshake();
    no_sessions.features &= !Handshake::SESSIONS;
    let mut worker = Worker::start(executable(), Start::OnDemand, no_sessions)?;
    assert_eq!(worker.handshake(), no_sessions);
    assert!(matches!(worker.open_session(), Err(Error::Unsupported)));
    worker.shutdown()?;

    let mut no_documents = local_handshake();
    no_documents.features &= !Handshake::BLANK_DOCUMENTS;
    let mut worker = Worker::start(executable(), Start::OnDemand, no_documents)?;
    assert_eq!(worker.handshake(), no_documents);
    let session = worker.open_session()?;
    assert!(matches!(
        create(&mut worker, session),
        Err(Error::Unsupported)
    ));
    worker.close_session(session)?;
    worker.shutdown()
}

#[test]
fn protocol_and_build_conflicts_are_distinguishable_from_insufficient_quotas() {
    let local = local_handshake();
    let mut protocol = local;
    protocol.protocol ^= 1 << 15;
    protocol.features &= !Handshake::TAKEOVER;
    let mut build = local;
    build.build ^= 1 << 63;
    build.shared_memory = true;
    for offer in [protocol, build] {
        assert!(matches!(
            Worker::start(executable(), Start::OnDemand, offer),
            Err(Error::VersionMismatch { expected, actual }) if expected == offer && actual == local
        ));
    }
    let mut message = local;
    message.max_message_bytes = 0;
    let mut count = local;
    count.max_in_flight = 0;
    let mut bytes = local;
    bytes.max_in_flight_bytes = 0;
    let mut short_message = local;
    short_message.max_message_bytes -= 1;
    let mut short_window = local;
    short_window.max_in_flight_bytes -= 1;
    assert!(short_message.max_message_bytes > 0 && short_window.max_in_flight_bytes > 0);
    for offer in [message, count, bytes, short_message, short_window] {
        assert!(matches!(
            Worker::start(executable(), Start::OnDemand, offer),
            Err(Error::ResourceLimit)
        ));
    }
}

#[test]
fn each_process_rejects_foreign_handles_and_survives_peer_shutdown() -> Result<(), Error> {
    let mut first = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let mut second = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    assert_ne!(first.pid(), second.pid());
    let a = first.open_session()?;
    let b = second.open_session()?;
    let x = create(&mut first, a)?;
    let y = create(&mut second, b)?;
    assert!(a != b);
    assert!(x != y);
    assert!(matches!(create(&mut first, b), Err(Error::InvalidHandle)));
    assert!(matches!(second.close_session(a), Err(Error::InvalidHandle)));
    assert!(matches!(
        first.close_document(a, y),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        second.close_document(b, x),
        Err(Error::InvalidHandle)
    ));
    first.close_document(a, x)?;
    first.close_session(a)?;
    first.shutdown()?;
    let next = create(&mut second, b)?;
    second.close_document(b, y)?;
    second.close_document(b, next)?;
    second.close_session(b)?;
    second.shutdown()
}

#[test]
fn closing_sessions_and_documents_invalidates_only_their_handles() -> Result<(), Error> {
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let a = worker.open_session()?;
    let b = worker.open_session()?;
    assert!(a != b);
    let x = create(&mut worker, a)?;
    let y = create(&mut worker, a)?;
    let z = create(&mut worker, b)?;
    assert!(x != y && y != z && x != z);
    assert!(matches!(
        worker.close_document(a, z),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        worker.close_document(b, x),
        Err(Error::InvalidHandle)
    ));
    worker.close_document(a, x)?;
    let replacement = create(&mut worker, a)?;
    assert!(replacement != x);
    assert!(matches!(
        worker.close_document(a, x),
        Err(Error::InvalidHandle)
    ));
    worker.close_document(a, y)?;
    worker.close_session(a)?;
    let next = worker.open_session()?;
    assert!(next != a);
    assert!(matches!(create(&mut worker, a), Err(Error::InvalidHandle)));
    assert!(matches!(worker.close_session(a), Err(Error::InvalidHandle)));
    assert!(matches!(
        worker.close_document(a, replacement),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        worker.close_document(next, replacement),
        Err(Error::InvalidHandle)
    ));
    worker.close_document(b, z)?;
    worker.close_session(b)?;
    let document = create(&mut worker, next)?;
    worker.close_document(next, document)?;
    worker.close_session(next)?;
    worker.shutdown()
}

#[test]
fn idle_and_replenished_processes_record_one_takeover_each() -> Result<(), Error> {
    for start in [Start::Idle, Start::Replenish] {
        let started = Instant::now();
        let mut worker = Worker::start(executable(), start, local_handshake())?;
        let elapsed = started.elapsed();
        let pid = worker.pid();
        let before = worker.timings();
        assert!(before.takeover.is_none());
        assert!(!before.launch.is_zero() && before.launch <= elapsed);
        if start == Start::Replenish {
            let cost = before.replenishment.unwrap();
            assert!(before.launch <= cost && cost <= elapsed);
        } else {
            assert!(before.replenishment.is_none());
        }
        assert!(matches!(worker.open_session(), Err(Error::Conflict)));
        let taking = Instant::now();
        worker.takeover()?;
        let elapsed = taking.elapsed();
        let takeover = worker.timings().takeover.unwrap();
        assert!(!takeover.is_zero() && takeover <= elapsed);
        assert_eq!(worker.pid(), pid);
        assert!(matches!(worker.takeover(), Err(Error::Conflict)));
        let after = worker.timings();
        assert_eq!(after.launch, before.launch);
        assert_eq!(after.replenishment, before.replenishment);
        assert_eq!(after.takeover, Some(takeover));
        let session = worker.open_session()?;
        let document = create(&mut worker, session)?;
        worker.close_document(session, document)?;
        worker.close_session(session)?;
        worker.shutdown()?;
        eprintln!(
            "start={start:?} launch_ns={} takeover_ns={}",
            before.launch.as_nanos(),
            takeover.as_nanos()
        );
        if let Some(cost) = after.replenishment {
            eprintln!("replenishment_ns={}", cost.as_nanos());
        }
    }
    Ok(())
}

#[test]
fn batch_and_document_commands_require_their_negotiated_features() -> Result<(), Failure> {
    let mut offer = local_handshake();
    offer.features &= !Handshake::BATCH;
    assert!(matches!(
        Worker::start(executable(), Start::Batch, offer),
        Err(Error::Unsupported)
    ));
    offer.features &= !Handshake::DOCUMENT_EDITS;
    let mut worker = Worker::start(executable(), Start::OnDemand, offer)?;
    let session = worker.open_session()?;
    let document = worker.create_document(session, DOCX)?;
    for command in [write(0, "x"), request(0, Command::Undo)] {
        let refused = worker.apply(session, document, &command).unwrap_err();
        assert_eq!(refused.code, ErrorCode::Unsupported);
    }
    let asked = objects(&mut worker, session, document, 0);
    assert_eq!(asked.unwrap_err().code, ErrorCode::Unsupported);
    worker.close_document(session, document)?;
    worker.close_session(session)?;
    worker.shutdown()?;
    Ok(())
}

#[test]
fn batch_quota_cannot_be_reset_by_closing_a_document_or_session() -> Result<(), Failure> {
    let offer = local_handshake();
    let mut batch = Worker::start(executable(), Start::Batch, offer)?;
    let mut active = Worker::start(executable(), Start::OnDemand, offer)?;
    assert_ne!(batch.pid(), active.pid());
    assert!(matches!(batch.takeover(), Err(Error::Conflict)));
    let session = batch.open_session()?;
    assert!(matches!(batch.open_session(), Err(Error::ResourceLimit)));
    let document = batch.create_document(session, DOCX)?;
    assert!(matches!(
        create(&mut batch, session),
        Err(Error::ResourceLimit)
    ));
    let peer = active.open_session()?;
    let external = active.create_document(peer, DOCX)?;
    for foreign in [
        objects(&mut batch, peer, document, 0),
        objects(&mut batch, session, external, 0),
        objects(&mut active, peer, document, 0),
    ] {
        assert_eq!(foreign.unwrap_err().code, ErrorCode::InvalidHandle);
    }
    let blank = objects(&mut batch, session, document, 0)?;
    for revision in 0..BATCH_REVISIONS {
        let command = match revision % 3 {
            0 => write(revision, "line"),
            1 => request(revision, Command::Undo),
            _ => request(revision, Command::Redo),
        };
        let next = run(&mut batch, session, document, &command)?;
        assert_eq!(next, revision + 1);
        assert_eq!(run(&mut active, peer, external, &command)?, next);
    }
    let extra = write(BATCH_REVISIONS, "extra");
    let full = run(&mut batch, session, document, &extra).unwrap_err();
    assert_eq!(full.code, ErrorCode::ResourceLimit);
    run(&mut active, peer, external, &extra)?;
    let count = objects(&mut batch, session, document, BATCH_REVISIONS)?;
    assert_eq!(count, blank + BATCH_REVISIONS.div_ceil(3));
    batch.close_document(session, document)?;
    assert!(matches!(
        create(&mut batch, session),
        Err(Error::ResourceLimit)
    ));
    batch.close_session(session)?;
    assert!(matches!(batch.open_session(), Err(Error::ResourceLimit)));
    batch.shutdown()?;
    active.shutdown()?;
    Ok(())
}

#[test]
fn edits_reject_cross_session_and_expired_access_without_mutating_either_document()
-> Result<(), Failure> {
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let a = worker.open_session()?;
    let b = worker.open_session()?;
    let x = worker.create_document(a, DOCX)?;
    let y = worker.create_document(b, DOCX)?;
    let blank = objects(&mut worker, a, x, 0)?;
    let refused = |worker: &mut Worker, session, document, request: &Request| {
        run(worker, session, document, request).unwrap_err().code
    };
    let insert = write(0, "x");
    let empty = request(0, Command::Transaction(Vec::new()));
    for (session, document, command, code) in [
        (b, x, &insert, ErrorCode::InvalidHandle),
        (a, y, &insert, ErrorCode::InvalidHandle),
        (a, x, &empty, ErrorCode::Conflict),
    ] {
        assert_eq!(refused(&mut worker, session, document, command), code);
    }
    assert_eq!(objects(&mut worker, a, x, 0)?, blank);
    assert_eq!(objects(&mut worker, b, y, 0)?, blank);
    worker.close_document(a, x)?;
    assert_eq!(
        refused(&mut worker, a, x, &insert),
        ErrorCode::InvalidHandle
    );
    worker.close_session(a)?;
    assert_eq!(
        refused(&mut worker, a, x, &insert),
        ErrorCode::InvalidHandle
    );
    assert_eq!(run(&mut worker, b, y, &insert)?, 1);
    let old = request(0, Command::Undo);
    assert_eq!(refused(&mut worker, b, y, &old), ErrorCode::StaleRevision);
    assert_eq!(objects(&mut worker, b, y, 1)?, blank + 1);
    worker.shutdown()?;
    Ok(())
}

#[test]
fn losing_the_worker_during_an_exchange_invalidates_the_transport_and_never_retries()
-> Result<(), Failure> {
    let commands = [
        Some(write(0, "x")),
        Some(request(0, Command::Undo)),
        Some(request(0, Command::Redo)),
        None,
    ];
    for command in commands {
        let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
        let session = worker.open_session()?;
        let document = worker.create_document(session, DOCX)?;
        stop_own_child(worker.pid()).map_err(Error::from)?;
        let (result, expected) = match &command {
            Some(command) => (
                run(&mut worker, session, document, command),
                ErrorCode::CommitUnknown,
            ),
            None => (
                objects(&mut worker, session, document, 0),
                ErrorCode::IoError,
            ),
        };
        assert_eq!(result.unwrap_err().code, expected);
        let later = objects(&mut worker, session, document, 0);
        assert_eq!(later.unwrap_err().code, ErrorCode::InvalidHandle);
    }
    Ok(())
}

#[test]
fn the_interface_thread_is_refused_before_a_request_is_sent() -> Result<(), Failure> {
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let session = worker.open_session()?;
    let document = worker.create_document(session, DOCX)?;
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                eoc::model::tasks::mark_interface_thread();
                let edit = run(&mut worker, session, document, &write(0, "x"));
                assert_eq!(edit.unwrap_err().code, ErrorCode::Conflict);
                let file = std::fs::File::open(executable()).unwrap();
                let lent = worker.open_file(session, &file);
                assert_eq!(lent.err().unwrap().code, ErrorCode::Conflict);
                let start = Worker::start(executable(), Start::OnDemand, local_handshake());
                assert!(matches!(start, Err(Error::InterfaceThread)));
            })
            .join()
            .unwrap();
    });
    objects(&mut worker, session, document, 0)?;
    worker.shutdown()?;
    Ok(())
}

const HOST: &str = "EOC_TEST_LOST_HOST";

/// The host part of the next test. It breaks its link and waits to be stopped.
#[test]
#[ignore = "run by a_worker_whose_link_broke_ends_when_the_host_goes_away"]
fn lost_host() {
    if std::env::var_os(HOST).is_none() {
        return;
    }
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake()).unwrap();
    let session = worker.open_session().unwrap();
    let document = create(&mut worker, session).unwrap();
    worker.disconnect().unwrap();
    // The worker outlives the link with its document.
    worker.reconnect().unwrap();
    worker.close_document(session, document).unwrap();
    create(&mut worker, session).unwrap();
    worker.disconnect().unwrap();
    thread::sleep(Duration::from_millis(200));
    eprintln!("link=broken");
    thread::sleep(Duration::from_secs(600));
}

#[test]
fn a_worker_whose_link_broke_ends_when_the_host_goes_away() -> std::io::Result<()> {
    let mut host = Process::new(std::env::current_exe()?)
        .args(["lost_host", "--exact", "--ignored", "--nocapture"])
        .env(HOST, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    // The worker writes to the error output of its host, which therefore stays open as long as either lives.
    let mut lines = BufReader::new(host.stderr.take().unwrap()).lines();
    let mut log = Vec::new();
    for line in lines.by_ref() {
        log.push(line?);
        if log.last().is_some_and(|line| line == "link=broken") {
            break;
        }
    }
    assert_eq!(
        log.last().map(String::as_str),
        Some("link=broken"),
        "{log:?}"
    );
    host.kill()?;
    host.wait()?;
    let (sender, ended) = mpsc::channel();
    thread::spawn(move || sender.send(lines.collect::<Result<Vec<_>, _>>()));
    let rest = ended
        .recv_timeout(Duration::from_secs(60))
        .expect("the worker outlives its host")?;
    // Windows ends the process with its host. Elsewhere it leaves by itself and names the reason.
    if cfg!(unix) {
        assert!(rest.iter().any(|line| line.starts_with("stage=transport ") || line.starts_with("stage=exit ")), "{rest:?}");
    }
    Ok(())
}
