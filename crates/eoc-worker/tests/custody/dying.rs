//! A worker that is being ended while a document is recovered in it.

use super::*;

/// On Windows a process refuses files and closes its pipe before it counts as ended. Such a refusal
/// must not pass for a failed recovery, which would leave the document on nobody's list.
#[test]
fn a_document_whose_recovery_meets_a_dying_worker_is_recovered_again() {
    let room = Room::new();
    let path = room.document("report.docx", &["1"]);
    let mut host = room.host();
    let key = new(host.open_file(&path, 0).unwrap());
    let busy = AtomicBool::new(true);
    let (mut refused, mut recovered) = (0, 0);
    std::thread::scope(|scope| {
        let cores = std::thread::available_parallelism().unwrap().get();
        for _ in 0..cores.min(8) {
            scope.spawn(|| {
                while busy.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        // A failed check would otherwise leave the other threads running.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for round in 0..200u64 {
                stop_own_child(host.pid().unwrap()).unwrap();
                assert_eq!(host.take_affected().unwrap().len(), 1, "{round}");
                assert_eq!(host.begin_recovery().unwrap(), Some(key), "{round}");
                let pid = host.pid().unwrap();
                let result = std::thread::scope(|scope| {
                    scope.spawn(move || {
                        std::thread::sleep(Duration::from_micros(round % 20 * 50));
                        // The host may already have collected the process.
                        stop_own_child(pid).ok();
                    });
                    host.finish_recovery()
                });
                if result.is_ok() {
                    recovered += 1;
                } else {
                    refused += 1;
                }
                let lost = host.take_affected().unwrap();
                assert_eq!(lost.len(), 1, "{round} {result:?}");
                if host.is_isolated(key).unwrap() {
                    host.retry(key).unwrap();
                }
                // Nothing else is needed to get the document back.
                let again = recover_all(&mut host);
                assert_eq!(again.len(), 1, "{round}");
                assert!(again[0].1.is_ok(), "{round} {again:?}");
            }
        }));
        busy.store(false, Ordering::Relaxed);
        if let Err(panic) = result {
            std::panic::resume_unwind(panic);
        }
    });
    eprintln!("stage=dying refused={refused} recovered={recovered}");
    assert!(refused > 0);
    assert_eq!(content(&room, &mut host, key), ["1"]);
    host.close(key).unwrap();
    host.shutdown().unwrap();
}
