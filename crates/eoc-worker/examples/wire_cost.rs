//! Median cost of one confirmed write in a worker process: request, queue, transaction, reply.
//! wire_cost EOC-WORKER COUNT
use std::path::Path;
use std::time::Instant;

use eoc::desk::Command;
use eoc_worker::{Error, Failure, Start, Worker, local_handshake};
use paper::{DOCX, objects, request, run, write};

#[allow(dead_code)]
#[path = "../tests/common/paper.rs"]
mod paper;

fn report(name: &str, mut times: Vec<f64>) {
    let first = times[0];
    let count = times.len();
    times.sort_by(f64::total_cmp);
    let p95 = times[(count * 95).div_ceil(100) - 1];
    println!(
        "{name:20} first {first:7.0}  p50 {:7.0}  p95 {p95:7.0}  max {:7.0} us  calls {count}",
        times[count / 2],
        times[count - 1]
    );
}

fn main() -> Result<(), Failure> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [program, count] = args.as_slice() else {
        return Err(Error::Unsupported.into());
    };
    let count: usize = count.parse().map_err(|_| Error::Unsupported)?;
    let mut worker = Worker::start(Path::new(program), Start::OnDemand, local_handshake())?;
    let session = worker.open_session()?;
    let document = worker.create_document(session, DOCX)?;
    let mut revision = run(&mut worker, session, document, &write(0, "x"))?;
    let (mut reads, mut writes) = (Vec::new(), Vec::new());
    for n in 0..count {
        let start = Instant::now();
        objects(&mut worker, session, document, revision)?;
        reads.push(start.elapsed().as_secs_f64() * 1e6);
        let command = [Command::Undo, Command::Redo][n % 2].clone();
        let start = Instant::now();
        revision = run(&mut worker, session, document, &request(revision, command))?;
        writes.push(start.elapsed().as_secs_f64() * 1e6);
    }
    report("read", reads);
    report("confirmed write", writes);
    worker.close_session(session)?;
    Ok(worker.shutdown()?)
}
