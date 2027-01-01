use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};

use super::*;

const ROLLUP: &str = "\
55d0c0a00000-7ffd9b5fe000 ---p 00000000 00:00 0                          [rollup]
Rss:                1000 kB
Pss:                 700 kB
Pss_Dirty:           400 kB
Pss_Anon:            390 kB
Shared_Clean:        500 kB
Shared_Dirty:          0 kB
Private_Clean:       100 kB
Private_Dirty:       400 kB
Shared_Hugetlb:     2048 kB
Private_Hugetlb:    4096 kB
Swap:                 64 kB
SwapPss:              32 kB
Locked:                0 kB
";

#[test]
fn rollup_separates_private_shared_swap_and_huge_pages() {
    let usage = proc_text::rollup(ROLLUP).unwrap();
    assert_eq!(usage.charged(), 700 << 10);
    assert_eq!((usage.private, usage.shared), (500 << 10, 200 << 10));
    assert_eq!(usage.resident, 1000 << 10);
    assert_eq!(usage.swap_share, Some(32 << 10));
    assert_eq!(usage.huge, Some(6144 << 10));
    assert_eq!(usage.commit, None);
    for line in ["Pss:", "Private_Dirty:", "SwapPss:", "Shared_Hugetlb:"] {
        let missing: String = ROLLUP
            .lines()
            .filter(|l| !l.starts_with(line))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(proc_text::rollup(&missing), None, "{line}");
    }
    assert_eq!(proc_text::rollup(&ROLLUP.replace("700 kB", "700 MB")), None);
}

#[test]
fn stat_survives_any_command_name() {
    let tail = "S 41 7 7 0 -1 4194304 100 0 6 0 250 50 0 0 20 0 3 0 98765 1 2 3";
    for name in ["eoc-worker", "a b) S 1 (c", ")"] {
        assert_eq!(
            proc_text::stat(&format!("42 ({name}) {tail}")),
            Some(proc_text::Stat {
                parent: 41,
                major_faults: 6,
                cpu_ticks: 300,
                started: 98765,
                zombie: false,
            })
        );
    }
    let zombie = format!("42 (x) {}", tail.replacen('S', "Z", 1));
    assert!(proc_text::stat(&zombie).unwrap().zombie);
    assert_eq!(proc_text::stat("42 (x) S 41"), None);
    assert_eq!(proc_text::stat("42 x"), None);
}

#[test]
fn a_group_holds_descendants_and_no_reused_numbers() {
    let process = |pid, started| Process { pid, started };
    let all = [
        (process(5, 50), 4),
        (process(1, 10), 0),
        (process(2, 20), 1),
        (process(4, 40), 2),
        // Older than its supposed parent, so number 2 was reused after its real parent ended.
        (process(3, 15), 2),
        (process(9, 90), 8),
    ];
    let pids: Vec<_> = descendants(&all, 1).iter().map(|p| p.pid).collect();
    assert_eq!(pids, [1, 2, 4, 5]);
    assert!(descendants(&all, 7).is_empty());
}

fn sweep_of(at: u64, charged: u64) -> Sweep {
    Sweep {
        at: Duration::from_millis(at),
        taken: Duration::ZERO,
        processes: 1,
        total: Usage {
            private: charged,
            ..Usage::default()
        },
    }
}

#[test]
fn the_peak_is_one_sweep_and_its_error_is_its_height_above_a_neighbour() {
    let trace = Trace {
        sweeps: vec![sweep_of(0, 10), sweep_of(5, 70), sweep_of(10, 55)],
        interval: Duration::from_millis(5),
        largest_gap: Duration::from_millis(5),
        ..Trace::default()
    };
    assert_eq!(trace.peak().unwrap().at, Duration::from_millis(5));
    assert_eq!(trace.peak_error(), Some(15));
    assert!(trace.sound());
    assert!(
        !Trace {
            vanished: 1,
            ..trace.clone()
        }
        .sound()
    );
    assert!(
        !Trace {
            largest_gap: Duration::from_millis(21),
            ..trace
        }
        .sound()
    );
    assert_eq!(Trace::default().peak_error(), None);
    assert!(!Trace::default().sound());
}

#[test]
fn unknown_parts_stay_unknown_in_a_total() {
    let mut total = Usage {
        commit: Some(1),
        swap_share: Some(2),
        ..Usage::default()
    };
    total.add(&Usage {
        commit: Some(4),
        ..Usage::default()
    });
    assert_eq!((total.commit, total.swap_share), (Some(5), None));
}

const SIZE: usize = 96 << 20;

/// Runs in a process of its own, because the other tests of this one allocate and free at the same time.
#[test]
#[ignore = "started by sampling_sees_a_large_allocation"]
fn allocate_on_request() {
    let mut go = [0; 1];
    println!("ready");
    io::stdin().read_exact(&mut go).unwrap();
    let block = std::hint::black_box(vec![1_u8; SIZE]);
    // A busy machine gives little processor time per second, so the time used counts, not the time passed.
    let me = std::process::id();
    let own = group(me)
        .unwrap()
        .into_iter()
        .find(|p| p.pid == me)
        .unwrap();
    let spent = || usage(own).unwrap().unwrap().cpu_nanos;
    let (begun, before) = (Instant::now(), spent());
    while spent() < before + 50_000_000 {
        assert!(
            begun.elapsed() < Duration::from_secs(60),
            "no processor time"
        );
    }
    println!("allocated");
    io::stdin().read_exact(&mut go).unwrap();
    assert!(block.iter().step_by(4096).all(|&b| b == 1));
}

#[test]
fn sampling_sees_a_large_allocation() {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "memory::tests::allocate_on_request"])
        .args(["--ignored", "--nocapture"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut orders = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut until = |word: &str| assert!(lines.any(|line| line.unwrap().ends_with(word)), "{word}");
    until("ready");
    let sampler = Sampler::start(Measured::Tree(child.id()), Duration::from_millis(20)).unwrap();
    orders.write_all(b"1").unwrap();
    until("allocated");
    thread::sleep(Duration::from_millis(200));
    let trace = sampler.finish().unwrap();
    orders.write_all(b"2").unwrap();
    assert!(child.wait().unwrap().success());
    let first = trace.sweeps[0].total.charged();
    let peak = trace.peak().unwrap().total.charged();
    assert!(peak >= first + (SIZE as u64 / 4 * 3), "{first} {peak}");
    assert!(trace.sweeps.len() > 2);
    assert!(trace.cpu_nanos > 0);
}

#[cfg(windows)]
#[test]
fn programs_are_found_by_name_and_may_be_absent() {
    let me = std::env::current_exe().unwrap();
    let name = me.file_name().unwrap().to_string_lossy().to_uppercase();
    let members = Measured::Programs(vec![name]).members().unwrap();
    assert!(members.iter().any(|p| p.pid == std::process::id()));
    let absent = Measured::Programs(vec!["eoc-bench-absent.exe".into()]);
    let sampler = Sampler::start(absent, Duration::from_millis(5)).unwrap();
    thread::sleep(Duration::from_millis(20));
    let trace = sampler.finish().unwrap();
    assert!(trace.sweeps.iter().all(|s| s.processes == 0));
    assert_eq!(trace.peak().unwrap().total, Usage::default());
}

#[cfg(not(windows))]
#[test]
fn programs_cannot_be_measured_by_name_here() {
    let programs = Measured::Programs(vec!["a".into()]);
    let error = programs.members().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn a_missing_process_and_a_zero_interval_are_errors() {
    assert_eq!(
        Sampler::start(Measured::Tree(u32::MAX - 1), Duration::from_millis(1))
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(
        Sampler::start(Measured::Tree(std::process::id()), Duration::ZERO)
            .err()
            .unwrap()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let gone = Process {
        pid: std::process::id(),
        started: 1,
    };
    assert_eq!(usage(gone).unwrap(), None);
}
