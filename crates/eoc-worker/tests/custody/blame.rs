//! Which document a lost worker is blamed on. Two losses in a row isolate it.

use std::time::Instant;

use super::*;

/// Ends the worker from outside after a while. It may be gone already.
fn kill_during<'a, T>(
    host: &mut Instance<'a>,
    after: Duration,
    run: impl FnOnce(&mut Instance<'a>) -> T,
) -> T {
    let pid = host.pid().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            std::thread::sleep(after);
            stop_own_child(pid).ok();
        });
        run(host)
    })
}

/// Something else ends the worker while nobody edits. No document is at fault, however often it happens.
#[test]
fn a_worker_ended_from_outside_isolates_no_idle_document() {
    let room = Room::new();
    let mut host = room.host();
    let keys = ["a.docx", "b.docx"].map(|name| {
        let path = room.document(name, &["1"]);
        let key = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, key, "2");
        key
    });
    assert_eq!(room.points(&mut host), 2);
    for round in 0..40 {
        if round % 4 == 0 {
            // The loss is noticed by the next call, whichever that is.
            stop_own_child(host.pid().unwrap()).unwrap();
            match round % 3 {
                0 => drop(room.poll(&mut host, room.now())),
                1 => drop(host.file_state(keys[1])),
                _ => assert!(try_insert(&mut host, keys[0], "lost").is_err()),
            }
        } else {
            // The routine checks of a poll run into a worker that is being ended.
            kill_during(&mut host, Duration::from_micros(150 * round), |host| {
                while host.pid().is_some() {
                    drop(room.poll(host, room.now()));
                }
            });
        }
        let lost = host.take_affected().unwrap();
        assert_eq!(lost.len(), 2, "{round}");
        assert!(lost.iter().all(|report| !report.isolated), "{round}");
        let recovered = recover_all(&mut host);
        assert_eq!(recovered.len(), 2, "{round}");
        assert!(
            recovered.iter().all(|(_, result)| result.is_ok()),
            "{round}"
        );
    }
    for key in keys {
        assert!(!host.is_isolated(key).unwrap());
        assert_eq!(content(&room, &mut host, key), ["1", "2"]);
        host.discard(key).unwrap();
    }
    host.shutdown().unwrap();
}

/// Starts the recovery of one document after those before it and ends the worker during it.
/// Returns how long the recovery took when it was faster than the loss.
pub fn lose_recovery(
    host: &mut Instance<'_>,
    key: SessionKey,
    after: Duration,
) -> Option<Duration> {
    if let Some(pid) = host.pid() {
        stop_own_child(pid).unwrap();
    }
    host.take_affected().unwrap();
    while host.begin_recovery().unwrap() != Some(key) {
        host.finish_recovery().unwrap();
    }
    kill_during(host, after, |host| {
        let begun = Instant::now();
        host.finish_recovery().ok().map(|_| begun.elapsed())
    })
}

/// Ends the worker while it captures a recovery point. Returns how long a finished point took.
fn lose_point(room: &Room, host: &mut Instance<'_>, after: Duration) -> Option<Duration> {
    room.poll(host, room.now());
    kill_during(host, after, |host| {
        let begun = Instant::now();
        let events = room.poll(host, room.now() + Autosave::RECOVERY_INTERVAL_MS);
        matches!(&events[..], [(_, KeptEvent::Point(Ok(_)))]).then(|| begun.elapsed())
    })
}

/// A document whose own request is running at two losses in a row waits, and the other one goes on.
#[test]
fn a_document_whose_own_request_runs_at_two_losses_is_isolated_alone() {
    const LINES: usize = 3_000;
    let numbers: Vec<_> = (0..LINES).map(|n| n.to_string()).collect();
    let numbers: Vec<_> = numbers.iter().map(String::as_str).collect();
    for during_point in [false, true] {
        let room = Room::new();
        let mut host = room.host();
        let path = room.document("small.docx", &["1"]);
        let small = new(host.open_file(&path, 0).unwrap());
        let path = room.document("large.docx", &numbers);
        let large = new(host.open_file(&path, 0).unwrap());
        insert(&mut host, large, "edited");
        let begun = Instant::now();
        assert_eq!(room.points(&mut host), 1);
        let mut takes = begun.elapsed();
        let mut tries = 0;
        while !host.is_isolated(large).unwrap() {
            tries += 1;
            assert!(tries < 300, "never lost within a request");
            let after = takes * (tries % 10) / 10;
            let done = if during_point {
                lose_point(&room, &mut host, after)
            } else {
                lose_recovery(&mut host, large, after)
            };
            // The first one starts cold and takes much longer than the others.
            takes = done.unwrap_or(takes).min(takes);
            host.take_affected().unwrap();
            if during_point {
                recover_all(&mut host);
            }
            assert!(!host.is_isolated(small).unwrap());
        }
        eprintln!("stage=isolated during_point={during_point} tries={tries}");

        recover_all(&mut host);
        insert(&mut host, small, "2");
        assert_eq!(content(&room, &mut host, small), ["1", "2"]);
        assert!(try_insert(&mut host, large, "more").is_err());
        host.retry(large).unwrap();
        assert!(recover_all(&mut host)[0].1.is_ok());
        let found = content(&room, &mut host, large);
        assert_eq!(found.len(), LINES + 1);
        assert_eq!(found[LINES], "edited");
        host.discard(large).unwrap();
        host.discard(small).unwrap();
        host.shutdown().unwrap();
    }
}
