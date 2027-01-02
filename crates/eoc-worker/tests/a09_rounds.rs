//! Acceptance flow A09: one worker opens and closes the same documents round after round.
//!
//! The suite runs a short course. The full flow sets `EOC_A09_ROUNDS=100`, `EOC_A09_REST_MS=30000`
//! and `EOC_A09_EDIT_MS=28800000`. The memory limit is only judged from 100 rounds on.

#[allow(dead_code)]
#[path = "../examples/eoc-bench/memory.rs"]
mod memory;

#[path = "common/paper.rs"]
mod paper;

use std::path::Path;
use std::sync::Arc;
use std::thread::sleep;
use std::time::{Duration, Instant};

use eoc::desk::Command::Undo;
use eoc_worker::{
    Delivery, ErrorCode, Failure, SessionHandle, Start, Surface, Worker, local_handshake,
};
use paper::{attach, create, detach, objects, request, run, write};

const LATN: &[u8] = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
const FILES: [&[u8]; 3] = [
    include_bytes!("../../../tests/fixtures/contract.docx"),
    include_bytes!("../../../tests/fixtures/analysis.xlsx"),
    include_bytes!("../../../tests/fixtures/show.pptx"),
];

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |value| value.parse().unwrap())
}

/// Bytes in memory and in swap of the worker and everything it started, without mapped files. The worker
/// keeps other programs from reading more of it than this.
#[cfg(target_os = "linux")]
fn charged(pid: u32) -> u64 {
    let bytes = |process: memory::Process| -> u64 {
        let status = std::fs::read_to_string(format!("/proc/{}/status", process.pid)).unwrap();
        let field = |name: &str| -> u64 {
            let line = status.lines().find_map(|line| line.strip_prefix(name));
            let value = line.unwrap().trim().strip_suffix(" kB").unwrap();
            value.parse::<u64>().unwrap() * 1024
        };
        ["RssAnon:", "RssShmem:", "VmSwap:"].map(field).iter().sum()
    };
    memory::group(pid).unwrap().into_iter().map(bytes).sum()
}

/// Bytes charged to the worker and everything it started.
#[cfg(not(target_os = "linux"))]
fn charged(pid: u32) -> u64 {
    memory::group(pid)
        .unwrap()
        .into_iter()
        .filter_map(|process| memory::usage(process).unwrap())
        .map(|usage| usage.charged())
        .sum()
}

fn median(values: &[u64]) -> u64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted[sorted.len() / 2]
}

/// Opens the three files and a new document, uses them, and closes everything again.
fn round(worker: &mut Worker, files: &[Arc<Vec<u8>>], font: &Arc<Vec<u8>>) -> Result<(), Failure> {
    let session = worker.open_session()?;
    let mut opened = Vec::new();
    for (at, file) in files.iter().enumerate() {
        let source = worker.share(session, at as u64 + 1, 1, file)?;
        opened.push(worker.open_document(session, &source)?);
        worker.withdraw(session, at as u64 + 1, 1)?;
    }
    for &document in &opened {
        let saved = worker.export(session, document, 0)?.read_to_end()?;
        assert!(saved.starts_with(b"PK"));
    }
    let page = create(worker, session)?;
    let glyphs = worker.share(session, 9, 1, font)?;
    worker.attach_font(session, page, &glyphs)?;
    let empty = objects(worker, session, page, 0)?;
    attach(worker, session, page, 1, (400, 300))?;
    let mut surface = Surface::default();
    let mut revision = 0;
    for text in ["8", "9", "10", "11"] {
        revision = run(worker, session, page, &write(revision, text))?;
        worker.refresh(session, page, (1, revision), &mut surface)?;
    }
    // Nothing of an earlier round is in this history.
    assert_eq!(revision, 4);
    assert_eq!(objects(worker, session, page, revision)?, empty + 4);
    detach(worker, session, page, 1)?;
    drop(surface);
    worker.close_document(session, page)?;
    for &document in &opened {
        worker.close_document(session, document)?;
        let gone = worker.export(session, document, 0).err().unwrap();
        assert_eq!(gone.code, ErrorCode::InvalidHandle);
    }
    worker.close_session(session)?;
    Ok(())
}

fn drain(worker: &mut Worker, session: SessionHandle) -> Result<(), Failure> {
    while let Some(delivery) = worker.next_event(session, Duration::ZERO)? {
        assert!(!matches!(delivery, Delivery::Disconnected));
    }
    Ok(())
}

/// Edits two documents in turn. Each keeps its own history the whole time.
fn edit(worker: &mut Worker, length: Duration) -> Result<u64, Failure> {
    let session = worker.open_session()?;
    let documents = [create(worker, session)?, create(worker, session)?];
    let empty = objects(worker, session, documents[0], 0)?;
    let mut revisions = [0_u64; 2];
    let started = Instant::now();
    let mut turns = 0;
    while turns < 200 || started.elapsed() < length {
        let which = (turns % 2) as usize;
        let (document, revision) = (documents[which], &mut revisions[which]);
        let typed = run(
            worker,
            session,
            document,
            &write(*revision, ["a", "b"][which]),
        )?;
        assert_eq!(objects(worker, session, document, typed)?, empty + 1);
        let undone = run(worker, session, document, &request(typed, Undo))?;
        assert_eq!(objects(worker, session, document, undone)?, empty);
        assert_eq!(undone, *revision + 2);
        *revision = undone;
        turns += 1;
        if turns % 50 == 0 {
            drain(worker, session)?;
        }
    }
    worker.close_session(session)?;
    Ok(turns)
}

#[test]
fn a09_rounds_of_opening_and_closing_return_the_worker_to_its_baseline() -> Result<(), Failure> {
    let rounds = setting("EOC_A09_ROUNDS", 6) as usize;
    let rest = Duration::from_millis(setting("EOC_A09_REST_MS", 0));
    let length = Duration::from_millis(setting("EOC_A09_EDIT_MS", 0));
    assert!(rounds >= 2);
    let mut worker = Worker::start(
        Path::new(env!("CARGO_BIN_EXE_eoc-worker")),
        Start::OnDemand,
        local_handshake(),
    )?;
    let pid = worker.pid();
    let files = FILES.map(|file| Arc::new(file.to_vec()));
    let font = Arc::new(LATN.to_vec());
    let mut stable = Vec::new();
    for _ in 0..rounds {
        round(&mut worker, &files, &font)?;
        assert_eq!(worker.pid(), pid);
        sleep(rest);
        stable.push(charged(pid));
    }
    let turns = edit(&mut worker, length)?;
    assert_eq!(worker.pid(), pid);
    eprintln!(
        "a09 rounds={rounds} rest_ms={} edit_turns={turns} first={} last={}",
        rest.as_millis(),
        stable[0],
        stable[rounds - 1]
    );
    if rounds >= 100 {
        let (early, late) = (median(&stable[10..30]), median(&stable[80..100]));
        assert!(late * 100 <= early * 105, "{early} {late}");
    }
    worker.shutdown()?;
    Ok(())
}
