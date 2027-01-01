use std::path::Path;

use eoc_worker::{Error, Handshake, Start, Worker, local_handshake};

use super::paper::create;
use super::{Failure, Outcome, check};

fn rejected<T>(
    result: Result<T, Error>,
    stage: &'static str,
    expected: impl FnOnce(&Error) -> bool,
) -> Outcome {
    match result {
        Err(error) if expected(&error) => Ok(()),
        Err(error) => Err(Failure {
            stage,
            ..error.into()
        }),
        Ok(_) => Err(Failure::assertion(stage, "unexpected_success")),
    }
}

pub fn handshake(path: &Path) -> Outcome {
    let local = local_handshake();
    let offer = Handshake {
        features: !Handshake::TAKEOVER,
        max_message_bytes: u32::MAX,
        max_in_flight: u32::MAX,
        max_in_flight_bytes: u64::MAX,
        pixel_formats: u32::MAX,
        shared_memory: true,
        ..local
    };
    rejected(
        Worker::start(path, Start::Idle, offer),
        "disabled_takeover",
        |e| matches!(e, Error::Unsupported),
    )?;
    let mut worker = Worker::start(path, Start::OnDemand, offer)?;
    check(
        worker.pid() != std::process::id() && worker.pid() != 0,
        "start",
        "pid",
    )?;
    let expected = Handshake {
        features: local.features & offer.features,
        ..local
    };
    check(worker.handshake() == expected, "negotiate", "intersection")?;
    let session = worker.open_session()?;
    worker.close_session(session)?;
    worker.shutdown()?;
    Ok(())
}

pub fn conflicts(path: &Path) -> Outcome {
    let local = local_handshake();
    for offer in [
        Handshake {
            protocol: local.protocol ^ 1,
            ..local
        },
        Handshake {
            build: local.build ^ 1,
            ..local
        },
    ] {
        rejected(
            Worker::start(path, Start::OnDemand, offer),
            "version",
            |e| matches!(e, Error::VersionMismatch { expected, actual } if *expected == offer && *actual == local),
        )?;
    }
    for offer in [
        Handshake {
            max_message_bytes: local.max_message_bytes - 1,
            ..local
        },
        Handshake {
            max_in_flight: 0,
            ..local
        },
        Handshake {
            max_in_flight_bytes: local.max_in_flight_bytes - 1,
            ..local
        },
    ] {
        rejected(Worker::start(path, Start::OnDemand, offer), "quota", |e| {
            matches!(e, Error::ResourceLimit)
        })?;
    }
    Worker::start(path, Start::OnDemand, local)?.shutdown()?;
    Ok(())
}

pub fn takeover(path: &Path) -> Outcome {
    for mode in [Start::Idle, Start::Replenish] {
        let mut worker = Worker::start(path, mode, local_handshake())?;
        let pid = worker.pid();
        let before = worker.timings();
        check(
            !before.launch.is_zero() && before.takeover.is_none(),
            "idle",
            "launch",
        )?;
        check(
            match mode {
                Start::Replenish => before.replenishment.is_some_and(|t| t >= before.launch),
                _ => before.replenishment.is_none(),
            },
            "idle",
            "replenishment",
        )?;
        rejected(worker.open_session(), "idle", |e| {
            matches!(e, Error::Conflict)
        })?;
        worker.takeover()?;
        let after = worker.timings();
        check(
            worker.pid() == pid && after.takeover.is_some_and(|t| !t.is_zero()),
            "takeover",
            "handoff",
        )?;
        rejected(worker.takeover(), "repeat", |e| {
            matches!(e, Error::Conflict)
        })?;
        check(
            worker.timings().takeover == after.takeover,
            "repeat",
            "cost_changed",
        )?;
        let session = worker.open_session()?;
        let document = create(&mut worker, session)?;
        worker.close_document(session, document)?;
        worker.close_session(session)?;
        worker.shutdown()?;
    }
    Ok(())
}

fn invalid_handle(error: &Error) -> bool {
    matches!(error, Error::InvalidHandle)
}

pub fn sessions(path: &Path) -> Outcome {
    let mut worker = Worker::start(path, Start::OnDemand, local_handshake())?;
    let first = worker.open_session()?;
    let peer = worker.open_session()?;
    let a = create(&mut worker, first)?;
    let b = create(&mut worker, first)?;
    let c = create(&mut worker, peer)?;
    check(
        first != peer && a != b && b != c && a != c,
        "open",
        "duplicate_handle",
    )?;
    rejected(
        worker.close_document(first, c),
        "foreign_document",
        invalid_handle,
    )?;
    worker.close_document(first, a)?;
    rejected(
        worker.close_document(first, a),
        "closed_document",
        invalid_handle,
    )?;
    worker.close_session(first)?;
    rejected(create(&mut worker, first), "closed_session", invalid_handle)?;
    rejected(
        worker.close_document(peer, b),
        "orphan_document",
        invalid_handle,
    )?;
    let next = create(&mut worker, peer)?;
    check(![a, b, c].contains(&next), "open", "reused_handle")?;
    worker.close_document(peer, c)?;
    worker.close_document(peer, next)?;
    worker.close_session(peer)?;
    worker.shutdown()?;
    Ok(())
}

pub fn generations(path: &Path) -> Outcome {
    let mut first = Worker::start(path, Start::OnDemand, local_handshake())?;
    let mut second = Worker::start(path, Start::OnDemand, local_handshake())?;
    let a = first.open_session()?;
    let b = second.open_session()?;
    let x = create(&mut first, a)?;
    let y = create(&mut second, b)?;
    check(
        first.pid() != second.pid() && a != b && x != y,
        "open",
        "generation",
    )?;
    rejected(create(&mut second, a), "foreign_session", invalid_handle)?;
    rejected(
        second.close_document(b, x),
        "foreign_document",
        invalid_handle,
    )?;
    first.shutdown()?;
    rejected(second.close_session(a), "expired_session", invalid_handle)?;
    let next = create(&mut second, b)?;
    second.close_document(b, y)?;
    second.close_document(b, next)?;
    second.close_session(b)?;
    second.shutdown()?;
    Ok(())
}
