use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};

use eoc::model::quota::{self, Quota};
use eoc::model::tasks::{Handle, TaskSpec};
use eoc::model::{CalculatedValue, CellAddress, CellValue, Document, DocumentId, Version};
use eoc::table::calculation::{self, Calculator, Command, Report};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::{
    DocumentApp, Engine, FileError, OpenOptions, OutputTarget, Queue, SavePlan, SaveTarget,
    Session, Task, TaskError, TaskState,
};

use super::engine;

const CONTEXT: Context = Context {
    now: 45_000.0,
    seed: 1,
    cell_limit: 16_384,
};

/// Two formulas per row, the second reading the first.
fn workbook(session: &mut Session<'_>, rows: u32) -> DocumentId {
    let id = session.create(DocumentApp::Table.default_format()).unwrap();
    let document = session.document(id).unwrap();
    let blank = document.snapshot().unwrap();
    let table = blank.model().order()[0];
    document
        .edit(blank.version(), |tx| {
            for row in 0..rows {
                let at = |column| CellAddress { table, row, column };
                let n = row + 1;
                set_value(tx, at(0), CellValue::Number(f64::from(row) * 0.1))?;
                set_value(tx, at(1), CellValue::Formula(format!("=A{n}/3")))?;
                set_value(tx, at(2), CellValue::Formula(format!("=B{n}*7+A{n}")))?;
            }
            Ok(())
        })
        .unwrap();
    id
}

fn recalculate(
    engine: &Engine,
    document: &Arc<Document>,
    calculator: &Arc<Mutex<Calculator>>,
    version: Version,
) -> Task<Report, calculation::Error> {
    engine
        .recalculate(
            Queue::Standard,
            document.clone(),
            calculator.clone(),
            version,
            (Command::Full, CONTEXT),
        )
        .unwrap()
}

fn version(document: &Document) -> Version {
    document.snapshot().unwrap().version()
}

#[test]
fn recalculation_shares_the_engine_limit_and_gives_the_same_values() {
    let mut expected: Option<Vec<CalculatedValue>> = None;
    for limit in [1, 2, 6] {
        let engine = engine(limit);
        let mut session = engine.session();
        let books = [(); 2].map(|()| {
            let id = workbook(&mut session, 640);
            session.shared_document(id).unwrap()
        });
        let calculators = [(); 2].map(|()| Arc::<Mutex<Calculator>>::default());
        let tasks = [0, 1].map(|i| {
            let start = version(&books[i]);
            recalculate(&engine, &books[i], &calculators[i], start)
        });
        // A caller's own thread limit cannot raise the engine's.
        calculators[0].lock().unwrap().parallelism = NonZeroUsize::new(64);
        for task in tasks {
            let report = task.wait().unwrap();
            assert!(report.failures.is_empty() && report.blocks.max_threads <= limit);
            let values: Vec<_> = report
                .snapshot
                .calculated_cells()
                .map(|(_, value)| value.clone())
                .collect();
            assert_eq!(values.len(), 1280);
            assert!(expected.get_or_insert_with(|| values.clone()) == &values);
        }
        let again = recalculate(&engine, &books[0], &calculators[0], version(&books[0]));
        assert_eq!(again.wait().unwrap().blocks.max_threads, limit);
        assert!(engine.scheduler().stats().peak <= limit);
    }
}

#[test]
fn recalculations_that_share_a_calculator_finish_on_one_slot() {
    let engine = engine(1);
    let mut session = engine.session();
    let books = [(); 2].map(|()| {
        let id = workbook(&mut session, 640);
        session.shared_document(id).unwrap()
    });
    let calculator = Arc::<Mutex<Calculator>>::default();
    // Both documents take turns, so each waits for the lock while the other calculates.
    let tasks = books
        .each_ref()
        .map(|book| recalculate(&engine, book, &calculator, version(book)));
    for task in tasks {
        assert_eq!(task.wait().unwrap().evaluated.len(), 1280);
    }
    assert_eq!(engine.scheduler().stats().peak, 1);
}

/// Stop the only slot several times inside one task. The checks before and after its work
/// account for two stops at most.
fn stops_inside(engine: &Engine, task: &Handle) {
    let scheduler = engine.scheduler();
    while task.timeline().started.is_none() {
        std::thread::yield_now();
    }
    for _ in 0..6 {
        scheduler.set_limit(0);
        scheduler.wait_within_limit().unwrap();
        assert_eq!(task.status().state, TaskState::Queued);
        scheduler.set_limit(1);
    }
    task.cancel();
}

#[test]
fn opening_and_encoding_stop_at_checkpoints_inside_the_work() {
    let engine = engine(1);
    let mut session = engine.session();
    let id = workbook(&mut session, 3000);
    let document = session.shared_document(id).unwrap();
    let calculator = Arc::default();
    let report = recalculate(&engine, &document, &calculator, version(&document))
        .wait()
        .unwrap();
    let bytes: Arc<[u8]> = session
        .encode(&report.snapshot, SaveTarget::NewFile)
        .unwrap()
        .into();
    let open = || {
        engine
            .open_bytes(Queue::Standard, bytes.clone(), OpenOptions::default())
            .unwrap()
    };
    let encode = || {
        let job = session
            .output_job(&report.snapshot, OutputTarget::NewFile)
            .unwrap();
        engine.encode_output(Queue::Standard, job).unwrap()
    };
    let before = engine.usage().memory_bytes;
    let opening = open();
    stops_inside(&engine, &opening);
    assert!(matches!(opening.wait(), Err(TaskError::Cancelled)));
    let encoding = encode();
    stops_inside(&engine, &encoding);
    assert!(matches!(encoding.wait(), Err(TaskError::Cancelled)));
    // Everything the stopped work had reserved is returned.
    assert_eq!(engine.usage().memory_bytes, before);
    assert!(open().wait().is_ok());
    let output = encode().wait().unwrap();
    assert!(output.content == SavePlan::Write(bytes.to_vec()));
}

#[test]
fn a_session_and_its_engine_wait_for_the_same_slot() {
    let engine = engine(1);
    let bytes = {
        let mut session = Session::default();
        let id = workbook(&mut session, 1);
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        session.encode(&snapshot, SaveTarget::NewFile).unwrap()
    };
    let (entered, running) = mpsc::channel();
    let (open, gate) = mpsc::channel::<()>();
    let busy = engine
        .submit::<(), ()>(Queue::Standard, move |_| {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            Ok(())
        })
        .unwrap();
    running.recv().unwrap();
    std::thread::scope(|scope| {
        let mut session = engine.session();
        let opened = scope.spawn(move || session.open_bytes(&bytes).is_ok());
        while engine.scheduler().stats().queued == 0 {
            std::thread::yield_now();
        }
        assert!(!opened.is_finished());
        open.send(()).unwrap();
        assert!(opened.join().unwrap());
    });
    busy.wait().unwrap();
    assert_eq!(engine.scheduler().stats().peak, 1);
}

#[test]
fn closing_a_document_keeps_its_output_and_stops_its_layout() {
    let engine = engine(1);
    let mut session = engine.session();
    let id = workbook(&mut session, 4);
    let (entered, running) = mpsc::channel();
    let (open, gate) = mpsc::channel::<()>();
    let busy = engine
        .submit::<(), ()>(Queue::Interactive, move |_| {
            entered.send(()).unwrap();
            gate.recv().unwrap();
            Ok(())
        })
        .unwrap();
    running.recv().unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    let job = session
        .output_job(&snapshot, OutputTarget::NewFile)
        .unwrap();
    let output = engine.encode_output(Queue::Standard, job).unwrap();
    let layout = engine
        .paginate(
            Queue::Visible,
            snapshot,
            Default::default(),
            Default::default(),
            None,
        )
        .unwrap();
    let spec = TaskSpec::new(Queue::Standard).document(id);
    let own = engine
        .scheduler()
        .submit::<(), (), _>(spec, &[], |_| Ok(()))
        .unwrap();
    session.close(id).unwrap();
    assert!(matches!(layout.wait(), Err(TaskError::Cancelled)));
    assert_eq!(own.wait(), Err(TaskError::Cancelled));
    open.send(()).unwrap();
    assert!(output.wait().is_ok());
    busy.wait().unwrap();
}

#[test]
fn a_quota_still_stops_a_task_that_lost_and_regained_its_slot() {
    // The reader also takes this limit as its budget for cells, so the workbook has to fit in.
    const LIMIT: u64 = 1 << 20;
    static MEMORY: AtomicU64 = AtomicU64::new(0);
    let engine = engine(1);
    let bytes = {
        let mut session = Session::default();
        let id = workbook(&mut session, 200);
        let snapshot = session.document(id).unwrap().snapshot().unwrap();
        session.encode(&snapshot, SaveTarget::NewFile).unwrap()
    };
    let mut limits = quota::Limits::default();
    limits.set(Quota::MemoryBytes, LIMIT).unwrap();
    let (entered, running) = mpsc::channel();
    let task = engine
        .submit::<_, ()>(Queue::Standard, move |_| {
            let memory = || MEMORY.load(Ordering::SeqCst);
            Ok(quota::measure(limits, memory, || {
                entered.send(()).unwrap();
                loop {
                    if let Err(error) = Session::default().open_bytes(&bytes) {
                        return error;
                    }
                }
            }))
        })
        .unwrap();
    running.recv().unwrap();
    let scheduler = engine.scheduler();
    scheduler.set_limit(0);
    scheduler.wait_within_limit().unwrap();
    assert_eq!(task.status().state, TaskState::Queued);
    MEMORY.store(LIMIT + 1, Ordering::SeqCst);
    scheduler.set_limit(1);
    let (error, report) = task.wait().unwrap();
    assert_eq!(error, FileError::Limit);
    assert_eq!(report.exceeded.unwrap().quota, Quota::MemoryBytes);
}
