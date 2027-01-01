use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::channel;
use std::thread;

use eoc_model::tasks::{
    self, Cancellation, Queue, Scheduler, Task, TaskError, TaskSpec, mark_interface_thread,
};
use eoc_model::{
    CalculatedValue as Value, CalculationSettings, CalculationState as State,
    CellAddress as Address, CellValue as Input, Document, ModelError, Object, ObjectId, Table,
};
use eoc_table::calculation::{Calculator, Command, Error};
use eoc_table::edit::set_value;
use eoc_table::eval::Context;
use eoc_table::workbook::new_workbook;

const CLOCK: Context = Context {
    now: 45_888.25,
    seed: 7,
    cell_limit: 16_384,
};
const ROWS: u32 = 1000;

fn slots(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

fn asked(doc: &Document) -> TaskSpec {
    let version = doc.snapshot().unwrap().version();
    TaskSpec::new(Queue::Standard).document(version.document)
}

fn book(seed: f64) -> (Arc<Document>, ObjectId) {
    let doc = new_workbook().unwrap();
    let before = doc.snapshot().unwrap();
    let id = before.model().order()[0];
    let mut grid = Table::new(ROWS, 6).unwrap();
    for row in 0..ROWS {
        let n = row + 1;
        grid.set_value(row, 0, Input::Number(seed + f64::from(row) * 0.1))
            .unwrap();
        for (column, source) in [
            (1, format!("=A{n}/3")),
            (2, format!("=SUM(A{n}:B{n})")),
            (3, format!("=1/(C{n}-B{n}-{seed})")),
            (4, format!("=IFERROR(D{n},0)+RAND()")),
        ] {
            grid.set_value(row, column, Input::Formula(source)).unwrap();
        }
    }
    grid.set_value(0, 5, Input::Formula(format!("=SUM(E1:E{ROWS})")))
        .unwrap();
    doc.edit(before.version(), |tx| tx.replace(id, Object::Table(grid)))
        .unwrap();
    (Arc::new(doc), id)
}

/// A circular formula that never converges, so only cancellation ends its calculation.
fn endless() -> (Arc<Document>, Address) {
    let doc = new_workbook().unwrap();
    let before = doc.snapshot().unwrap();
    let table = before.model().order()[0];
    let at = Address {
        table,
        row: 0,
        column: 0,
    };
    let settings = CalculationSettings {
        iterate: true,
        iterate_count: u32::MAX,
        iterate_delta: 0.,
        ..before.model().calculation_settings()
    };
    doc.edit(before.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        set_value(tx, at, Input::Formula("=A1+1".into()))
    })
    .unwrap();
    (Arc::new(doc), at)
}

fn calculate(scheduler: &Scheduler, doc: &Arc<Document>) -> Task<(), Error> {
    let target = doc.clone();
    let version = doc.snapshot().unwrap().version();
    scheduler
        .submit(asked(doc), &[], move |_| {
            // Only the task itself can be cancelled here.
            let never = AtomicBool::new(false);
            Calculator::default()
                .calculate_until(&target, version, Command::Full, CLOCK, &never)
                .map(|report| assert!(report.failures.is_empty(), "{:?}", report.failures))
                .map_err(TaskError::Failed)
        })
        .unwrap()
}

fn wait_computing(doc: &Document, at: Address) {
    let version = doc.snapshot().unwrap().version();
    while doc.calculation_state(version, at) != Ok(State::Computing) {
        thread::yield_now();
    }
}

fn results(doc: &Document) -> Vec<(u32, u32, Value)> {
    let snapshot = doc.snapshot().unwrap();
    assert!(snapshot.pending_formulas().next().is_none());
    snapshot
        .calculated_cells()
        .map(|(at, value)| (at.row, at.column, value.clone()))
        .collect()
}

#[test]
fn two_workbooks_share_one_limit_and_give_the_serial_results() {
    let mut expected = None;
    for limit in [1, 2, 3, 8] {
        let scheduler = Scheduler::new(slots(limit));
        let books = [book(1.), book(5.)];
        let tasks = books.each_ref().map(|(doc, _)| calculate(&scheduler, doc));
        // The limit moves while the calculations run.
        scheduler.set_limit(1);
        scheduler.wait_within_limit().unwrap();
        scheduler.set_limit(limit);
        for task in tasks {
            task.wait().unwrap();
        }
        assert!(scheduler.stats().peak <= limit);
        let values = books.each_ref().map(|(doc, _)| results(doc));
        assert_eq!(values[0].len(), 4 * ROWS as usize + 1);
        assert_eq!(expected.get_or_insert_with(|| values.clone()), &values);
    }
}

#[test]
fn a_cancelled_calculation_yields_to_input_stops_and_publishes_nothing() {
    let scheduler = Scheduler::new(slots(1));
    let (doc, at) = endless();
    let before = doc.snapshot().unwrap().version();
    let task = calculate(&scheduler, &doc);
    wait_computing(&doc, at);
    let input: Task<u8, ModelError> = scheduler
        .submit(TaskSpec::new(Queue::Interactive), &[], |_| Ok(1))
        .unwrap();
    // One slot: the input can only be served in the middle of the calculation.
    assert_eq!(input.wait().unwrap(), 1);
    assert_eq!(task.cancel(), Cancellation::Requested);
    assert_eq!(task.wait(), Err(TaskError::Cancelled));
    assert_eq!(doc.snapshot().unwrap().version(), before);
    assert_eq!(doc.calculation_state(before, at), Ok(State::Uncomputed));
}

#[test]
fn an_outdated_round_is_refused_at_publication() {
    let scheduler = Scheduler::new(slots(1));
    let (doc, at) = endless();
    let version = doc.snapshot().unwrap().version();
    let (begun, started) = channel();
    let (open, gate) = channel::<()>();
    let target = doc.clone();
    let task: Task<(), ModelError> = scheduler
        .submit(asked(&doc), &[], move |_| {
            let round = target.begin_calculation(version)?;
            begun.send(()).unwrap();
            tasks::blocking(|| gate.recv().unwrap()).map_err(ModelError::from)?;
            let values = [(at, Value::Number(1.))];
            target.publish_calculation(round, values)?;
            Ok(())
        })
        .unwrap();
    started.recv().unwrap();
    let edited = doc
        .edit(version, |tx| set_value(tx, at, Input::Number(9.)))
        .unwrap();
    open.send(()).unwrap();
    task.wait_finished().unwrap();
    assert!(!task.committed());
    assert!(matches!(
        task.wait(),
        Err(TaskError::Failed(ModelError::StaleRevision { .. }))
    ));
    assert_eq!(doc.snapshot().unwrap().version(), edited.version());
}

#[test]
fn the_interface_thread_may_edit_but_not_calculate() {
    thread::spawn(|| {
        mark_interface_thread();
        let (doc, table) = book(2.);
        let at = Address {
            table,
            row: 0,
            column: 0,
        };
        let before = doc.snapshot().unwrap();
        let edited = doc
            .edit(before.version(), |tx| set_value(tx, at, Input::Number(4.)))
            .unwrap();
        let refused = Calculator::default().calculate(&doc, edited.version(), Command::Full, CLOCK);
        assert_eq!(
            refused.err(),
            Some(Error::Model(ModelError::Task(
                tasks::Error::InterfaceThread
            )))
        );
        assert_eq!(doc.snapshot().unwrap().version(), edited.version());
    })
    .join()
    .unwrap();
}
