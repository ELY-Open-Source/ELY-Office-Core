use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue::{Error as CellError, Number},
    CellAddress, CellRange, CellValue, Document, ModelError, Object, ObjectId, Snapshot,
};
use eoc::table::calculation::{Calculator, Command, Error, Report};
use eoc::table::eval::Context;
use eoc::table::{edit, workbook::table};
use eoc::{Conformance, FileFormat, Session};
use serde_json::Value;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};

const STAGE: &str = "table_parallel";
const ROWS: u32 = 384;
const VOLATILE: [&str; 5] = ["=NOW()", "=TODAY()", "=RAND()", "=RAND()", "=RAND()-RAND()"];

fn fail(error: Error) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{error:?}"),
    }
}

fn number(value: &Value) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

fn text(value: &Value) -> Result<&str, Failure> {
    value.as_str().ok_or_else(invalid)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn populate(case: &Case, doc: &Document) -> Result<ObjectId, Failure> {
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let mut data = table(blank.model(), id)?.clone();
    for n in 1..=ROWS {
        if n != 128 {
            data.set_value(n - 1, 0, CellValue::Number(f64::from(n)))?;
        }
    }
    for (i, key) in ["B1", "C1", "D1", "E1", "F1"].into_iter().enumerate() {
        data.set_value(
            0,
            i as u32 + 1,
            CellValue::Formula(text(&case.before[key])?.into()),
        )?;
    }
    for (i, source) in VOLATILE.into_iter().enumerate() {
        data.set_value(i as u32, 6, CellValue::Formula(source.into()))?;
    }
    let first = CellRange {
        table: id,
        first_row: 0,
        first_column: 1,
        row_count: 1,
        column_count: 4,
    };
    let down = CellRange {
        first_row: 1,
        row_count: ROWS - 1,
        ..first
    };
    let populated = doc.edit(blank.version(), |tx| {
        tx.replace(id, Object::Table(data))?;
        edit::fill(tx, first, down, 4 * ROWS as usize)
    })?;
    let data = table(populated.model(), id)?;
    check(
        data.value(127, 0) == CellValue::Blank
            && data.formula(ROWS - 1, 1) == Some("=A384*2")
            && data.formula(ROWS - 1, 2) == Some("=(B384+4)/2")
            && data.formula(ROWS - 1, 3) == Some("=SUM(A384:C384)")
            && data.formula(ROWS - 1, 4) == Some("=1/(A384-64)")
            && data.formula(0, 5) == Some("=SUM(D1:D384)"),
        STAGE,
        "fill",
    )?;
    Ok(id)
}

fn full(
    case: &Case,
    doc: &Document,
    engine: &mut Calculator,
    context: Context,
    threads: usize,
) -> Result<Report, Failure> {
    engine.parallelism = NonZeroUsize::new(threads);
    let before = doc.snapshot()?;
    let report = engine
        .calculate(doc, before.version(), Command::Full, context)
        .map_err(fail)?;
    let stats = report.blocks;
    let expected = report.failures.is_empty()
        && report.cycles.is_empty()
        && engine.pending().is_empty()
        && report.snapshot.pending_formulas().next().is_none()
        && report.snapshot.previous_version() == before.version()
        && report.snapshot.content_id() == before.content_id()
        && case.observe["evaluated"] == report.evaluated.len()
        && case.observe["layers"] == stats.layers
        && case.observe["blocks"] == stats.blocks
        && case.observe["formulas"] == stats.formulas
        && case.observe["inputRuns"] == stats.input_runs
        && case.observe["blankInputs"] == stats.blank_inputs
        && case.observe["errors"] == stats.errors
        && stats.max_threads == threads;
    if !expected {
        return Err(Failure {
            stage: STAGE,
            code: format!(
                "blocks threads={threads} evaluated={} failed={} cycles={} pending={} {stats:?}",
                report.evaluated.len(),
                report.failures.len(),
                report.cycles.len(),
                report.snapshot.pending_formulas().count(),
            ),
        });
    }
    Ok(report)
}

fn values(case: &Case, snapshot: &Snapshot, id: ObjectId, edited: bool) -> Outcome {
    let input = number(&case.input["A193"])?;
    let error = CellError(text(&case.observe["E64"])?.into());
    for n in 1..=ROWS {
        let a = match n {
            128 => 0.0,
            193 if edited => input,
            _ => f64::from(n),
        };
        let expected = [
            Number(2.0 * a),
            Number(a + 2.0),
            Number(4.0 * a + 2.0),
            if n == 64 {
                error.clone()
            } else {
                Number(1.0 / (a - 64.0))
            },
        ];
        for (i, value) in expected.iter().enumerate() {
            let address = at(id, n - 1, i as u32 + 1);
            check(
                snapshot.confirmed_result(address) == Some(value),
                STAGE,
                "row",
            )?;
        }
    }
    let total = number(&case.observe["totals"][usize::from(edited)])?;
    check(
        snapshot.confirmed_result(at(id, 0, 5)) == Some(&Number(total)),
        STAGE,
        "sum",
    )
}

fn volatile(snapshot: &Snapshot, id: ObjectId, context: Context) -> Result<[u64; 3], Failure> {
    let get = |row| match snapshot.confirmed_result(at(id, row, 6)) {
        Some(Number(value)) => Ok(*value),
        _ => Err(Failure::assertion(STAGE, "volatile")),
    };
    check(
        get(0)? == context.now && get(1)? == context.now.floor(),
        STAGE,
        "clock",
    )?;
    let (a, b, diff) = (get(2)?, get(3)?, get(4)?);
    check(
        (0.0..1.0).contains(&a)
            && (0.0..1.0).contains(&b)
            && a != b
            && diff.abs() < 1.0
            && diff != 0.0,
        STAGE,
        "random",
    )?;
    Ok([a, b, diff].map(f64::to_bits))
}

fn compare(serial: &Report, parallel: &Report) -> Outcome {
    check(
        serial.evaluated == parallel.evaluated
            && serial.evaluated.iter().all(|&at| {
                let value = serial.snapshot.confirmed_result(at);
                value.is_some() && value == parallel.snapshot.confirmed_result(at)
            }),
        STAGE,
        "determinism",
    )
}

fn cancelled(
    case: &Case,
    doc: &Document,
    engine: &mut Calculator,
    context: Context,
    before: &Report,
    id: ObjectId,
) -> Outcome {
    let input = at(id, 192, 0);
    let value = CellValue::Number(number(&case.input["A193"])?);
    let edited = doc.edit(before.snapshot.version(), |tx| {
        edit::set_value(tx, input, value.clone())
    })?;
    let cancel = AtomicBool::new(true);
    let stopped = engine.calculate_until(doc, edited.version(), Command::Full, context, &cancel);
    check(
        case.failure["reject"] == "Cancelled" && matches!(stopped, Err(Error::Cancelled)),
        STAGE,
        "cancel",
    )?;
    cancel.store(false, Ordering::Release);
    let ticket = doc.begin_calculation(edited.version())?;
    let updates = edited.pending_formulas().enumerate().map(|(i, address)| {
        if i == 64 {
            cancel.store(true, Ordering::Release);
        }
        (address, Number(-1.0))
    });
    let interrupted = doc.publish_calculation_until(ticket, updates, &cancel);
    let current = doc.snapshot()?;
    check(
        case.failure["keep"] == "input_and_pending"
            && matches!(interrupted, Err(ModelError::Cancelled))
            && current.version() == edited.version()
            && current.content_id() == edited.content_id()
            && doc.can_undo(current.version())?
            && table(current.model(), id)?.value(input.row, input.column) == value
            && current
                .pending_formulas()
                .eq(before.evaluated.iter().copied())
            && before.evaluated.iter().all(|&cell| {
                current.confirmed_result(cell).is_none()
                    && current.result(cell) == before.snapshot.confirmed_result(cell)
            }),
        STAGE,
        "retained",
    )
}

pub(super) fn run(case: &Case) -> Outcome {
    check(
        case.before["rows"] == ROWS
            && case.before["blank"] == "A128"
            && case.input["threads"] == serde_json::json!([1, 4])
            && case.observe["E64"] == "#DIV/0!",
        STAGE,
        "case",
    )?;
    let context = Context {
        now: number(&case.input["now"])?,
        seed: case.input["seed"].as_u64().ok_or_else(invalid)?,
        cell_limit: 4096,
    };
    let mut session = Session::default();
    let file = session.create(FileFormat::Xlsx(Conformance::Strict))?;
    let doc = session.document(file)?;
    let id = populate(case, doc)?;
    let mut engine = Calculator::default();
    let serial = full(case, doc, &mut engine, context, 1)?;
    let parallel = full(case, doc, &mut engine, context, 4)?;
    compare(&serial, &parallel)?;
    values(case, &parallel.snapshot, id, false)?;
    let random = volatile(&parallel.snapshot, id, context)?;

    cancelled(case, doc, &mut engine, context, &parallel, id)?;
    let resumed = full(case, doc, &mut engine, context, 4)?;
    let baseline = full(case, doc, &mut engine, context, 1)?;
    compare(&baseline, &resumed)?;
    values(case, &resumed.snapshot, id, true)?;
    values(case, &serial.snapshot, id, false)?;
    check(
        volatile(&resumed.snapshot, id, context)? == random,
        STAGE,
        "repeat",
    )?;

    let changed = Context {
        seed: context.seed ^ 1,
        now: context.now + 2.0,
        ..context
    };
    let fresh = engine
        .calculate(
            doc,
            baseline.snapshot.version(),
            Command::Recalculate,
            changed,
        )
        .map_err(fail)?;
    let other = volatile(&fresh.snapshot, id, changed)?;
    check(
        fresh.failures.is_empty()
            && fresh.cycles.is_empty()
            && fresh.snapshot.pending_formulas().next().is_none()
            && fresh
                .evaluated
                .iter()
                .copied()
                .eq((0..5).map(|row| at(id, row, 6)))
            && other.into_iter().zip(random).all(|(a, b)| a != b),
        STAGE,
        "context",
    )?;
    values(case, &fresh.snapshot, id, true)
}

#[test]
fn replay_requires_parallel_blocks_and_rejects_a_stale_total() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_parallel")
        .ok_or_else(invalid)?;
    run(case)?;
    let blocks = case.observe["blocks"].clone();
    case.observe["blocks"] = 0.into();
    check(run(case).is_err(), STAGE, "missing_blocks")?;
    case.observe["blocks"] = blocks;
    case.observe["totals"][1] = case.observe["totals"][0].clone();
    check(run(case).is_err(), STAGE, "stale_sum")
}
