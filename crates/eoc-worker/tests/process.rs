mod common;

use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::stop_own_child;
use eoc_worker::Command::{InsertAtom, Inspect, Redo, Undo};
use eoc_worker::{
    Checkpoint, DocumentState, Error, Handshake, MAX_ATOM_BYTES, MAX_ATOMS, Start, Worker,
    local_handshake,
};

fn executable() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_eoc-worker"))
}

#[test]
fn a_direct_launch_without_the_authorized_channel_exits_before_ready() -> std::io::Result<()> {
    let mut command = Command::new(executable());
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
    let document = worker.new_document(session)?;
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
        worker.new_document(session),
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
    let x = first.new_document(a)?;
    let y = second.new_document(b)?;
    assert!(a != b);
    assert!(x != y);
    assert!(matches!(first.new_document(b), Err(Error::InvalidHandle)));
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
    let next = second.new_document(b)?;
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
    let x = worker.new_document(a)?;
    let y = worker.new_document(a)?;
    let z = worker.new_document(b)?;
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
    let replacement = worker.new_document(a)?;
    assert!(replacement != x);
    assert!(matches!(
        worker.close_document(a, x),
        Err(Error::InvalidHandle)
    ));
    worker.close_document(a, y)?;
    worker.close_session(a)?;
    let next = worker.open_session()?;
    assert!(next != a);
    assert!(matches!(worker.new_document(a), Err(Error::InvalidHandle)));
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
    let document = worker.new_document(next)?;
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
        let document = worker.new_document(session)?;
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
fn batch_and_document_commands_require_their_negotiated_features() -> Result<(), Error> {
    let mut offer = local_handshake();
    offer.features &= !Handshake::BATCH;
    assert!(matches!(
        Worker::start(executable(), Start::Batch, offer),
        Err(Error::Unsupported)
    ));
    offer.features &= !Handshake::DOCUMENT_EDITS;
    let mut worker = Worker::start(executable(), Start::OnDemand, offer)?;
    let session = worker.open_session()?;
    let document = worker.new_document(session)?;
    for command in [Inspect, Undo, Redo, InsertAtom("x".into())] {
        assert!(matches!(
            worker.execute(session, document, 0, &command),
            Err(Error::Unsupported)
        ));
    }
    assert!(matches!(
        worker.restore(session, document, &Checkpoint::default()),
        Err(Error::Unsupported)
    ));
    worker.close_document(session, document)?;
    worker.close_session(session)?;
    worker.shutdown()?;

    let mut batch = Worker::start(executable(), Start::Batch, local_handshake())?;
    let session = batch.open_session()?;
    let document = batch.new_document(session)?;
    assert!(matches!(
        batch.restore(session, document, &Checkpoint::default()),
        Err(Error::Unsupported)
    ));
    assert_eq!(batch.execute(session, document, 0, &Inspect)?.count, 0);
    batch.shutdown()
}

#[test]
fn edits_reject_cross_session_and_expired_access_without_mutating_either_document()
-> Result<(), Error> {
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let a = worker.open_session()?;
    let b = worker.open_session()?;
    let x = worker.new_document(a)?;
    let y = worker.new_document(b)?;
    let snapshot = Checkpoint {
        revision: 1,
        cursor: 1,
        atoms: vec!["x".into()],
    };
    assert!(matches!(
        worker.restore(b, x, &snapshot),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        worker.execute(a, y, 0, &InsertAtom("y".into())),
        Err(Error::InvalidHandle)
    ));
    assert!(matches!(
        worker.execute(a, x, 0, &InsertAtom(String::new())),
        Err(Error::Conflict)
    ));
    assert!(matches!(
        worker.execute(a, x, 0, &InsertAtom("x".repeat(MAX_ATOM_BYTES + 1))),
        Err(Error::ResourceLimit)
    ));
    let blank = DocumentState {
        revision: 0,
        count: 0,
        last: None,
    };
    assert_eq!(worker.execute(a, x, 0, &Inspect)?, blank);
    assert_eq!(worker.execute(b, y, 0, &Inspect)?, blank);
    worker.close_document(a, x)?;
    assert!(matches!(
        worker.restore(a, x, &snapshot),
        Err(Error::InvalidHandle)
    ));
    worker.close_session(a)?;
    assert!(matches!(
        worker.execute(a, x, 0, &Inspect),
        Err(Error::InvalidHandle)
    ));
    let changed = worker.execute(b, y, 0, &InsertAtom("y".into()))?;
    assert!(matches!(
        worker.execute(b, y, 0, &Undo),
        Err(Error::StaleRevision)
    ));
    assert_eq!(worker.execute(b, y, 1, &Inspect)?, changed);
    worker.shutdown()
}

#[test]
fn a_bad_checkpoint_does_not_block_a_maximum_size_restore_or_its_history() -> Result<(), Error> {
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let session = worker.open_session()?;
    let document = worker.new_document(session)?;
    let corrupt = Checkpoint {
        revision: 2,
        cursor: 1,
        atoms: vec!["x".into()],
    };
    assert!(matches!(
        worker.restore(session, document, &corrupt),
        Err(Error::Corrupt)
    ));
    let text = "λ".repeat(MAX_ATOM_BYTES / 2);
    assert_eq!(text.len(), MAX_ATOM_BYTES);
    let mut checkpoint = Checkpoint {
        revision: MAX_ATOMS as u64,
        cursor: MAX_ATOMS,
        atoms: vec![text.clone(); MAX_ATOMS],
    };
    checkpoint.atoms.push("x".into());
    assert!(matches!(
        worker.restore(session, document, &checkpoint),
        Err(Error::ResourceLimit)
    ));
    checkpoint.atoms.pop();
    let loaded = worker.restore(session, document, &checkpoint)?;
    assert_eq!(
        loaded,
        DocumentState {
            revision: checkpoint.revision,
            count: MAX_ATOMS,
            last: Some(text)
        }
    );
    assert!(matches!(
        worker.restore(session, document, &checkpoint),
        Err(Error::Conflict)
    ));
    let undone = worker.execute(session, document, loaded.revision, &Undo)?;
    assert_eq!(undone.count, MAX_ATOMS - 1);
    let again = worker.execute(session, document, undone.revision, &Redo)?;
    assert_eq!(again.count, loaded.count);
    assert_eq!(again.last, loaded.last);
    worker.shutdown()
}

#[test]
fn losing_the_worker_during_an_exchange_invalidates_the_transport_and_never_retries()
-> Result<(), Error> {
    for command in [InsertAtom("x".into()), Undo, Redo, Inspect] {
        let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
        let session = worker.open_session()?;
        let document = worker.new_document(session)?;
        stop_own_child(worker.pid())?;
        let result = worker.execute(session, document, 0, &command);
        if command == Inspect {
            assert!(matches!(result, Err(Error::Io(_))));
        } else {
            assert!(matches!(result, Err(Error::CommitUnknown)));
        }
        assert!(matches!(
            worker.execute(session, document, 0, &Inspect),
            Err(Error::InvalidHandle)
        ));
    }
    Ok(())
}

#[test]
fn the_interface_thread_is_refused_before_a_request_is_sent() -> Result<(), Error> {
    let mut worker = Worker::start(executable(), Start::OnDemand, local_handshake())?;
    let session = worker.open_session()?;
    let document = worker.new_document(session)?;
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                eoc::model::tasks::mark_interface_thread();
                let write = worker.execute(session, document, 0, &InsertAtom("x".into()));
                assert!(matches!(write, Err(Error::InterfaceThread)));
                let file = std::fs::File::open(executable()).unwrap();
                let lent = worker.open_file(session, &file);
                assert_eq!(lent.err().unwrap().code, eoc_worker::ErrorCode::Conflict);
                let start = Worker::start(executable(), Start::OnDemand, local_handshake());
                assert!(matches!(start, Err(Error::InterfaceThread)));
            })
            .join()
            .unwrap();
    });
    let state = worker.execute(session, document, 0, &Inspect)?;
    assert_eq!((state.revision, state.count), (0, 0));
    worker.shutdown()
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
    let document = worker.new_document(session).unwrap();
    worker.disconnect().unwrap();
    // The worker outlives the link with its document.
    worker.reconnect().unwrap();
    worker.close_document(session, document).unwrap();
    worker.new_document(session).unwrap();
    worker.disconnect().unwrap();
    thread::sleep(Duration::from_millis(200));
    eprintln!("link=broken");
    thread::sleep(Duration::from_secs(600));
}

#[test]
fn a_worker_whose_link_broke_ends_when_the_host_goes_away() -> std::io::Result<()> {
    let mut host = Command::new(std::env::current_exe()?)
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
