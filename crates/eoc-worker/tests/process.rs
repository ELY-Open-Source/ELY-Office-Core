use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Instant;

use eoc_worker::{Error, Handshake, Start, Worker, local_handshake};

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
