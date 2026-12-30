use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue::Number, CellAddress, CellRange, CellValue, Document, ObjectId, Snapshot,
    WORKSHEET_COLUMNS as COLS, WORKSHEET_ROWS as ROWS,
};
use eoc::table::{
    calculation::{Calculator, Command, Report},
    edit::{configure, set_number_format, set_value},
    eval::Context,
    workbook::table,
};
use eoc::{
    Conformance, FileError, FileFormat, Input, OdfVersion, SaveTarget, Session, StreamPhase,
    StreamProgress,
};
use serde_json::Value;
use std::cell::Cell;
use std::collections::BTreeSet;
use std::rc::Rc;

const STAGE: &str = "table_sparse";
const MID: u32 = ROWS / 2 - 1;
const LAST: u32 = ROWS - 1;
const FORMULAS: [&str; 3] = ["D1", "E1", "F1"];

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn number(value: &Value) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

fn text(value: &Value) -> Result<&str, Failure> {
    value.as_str().ok_or_else(invalid)
}

fn calculate(engine: &mut Calculator, doc: &Document, command: Command) -> Result<Report, Failure> {
    let context = Context {
        now: 0.,
        seed: 23,
        cell_limit: 64,
    };
    let report = engine
        .calculate(doc, doc.snapshot()?.version(), command, context)
        .map_err(|error| Failure {
            stage: STAGE,
            code: format!("{error:?}"),
        })?;
    check(
        report.failures.is_empty()
            && report.cycles.is_empty()
            && report.snapshot.pending_formulas().next().is_none()
            && engine.pending().is_empty(),
        STAGE,
        "calculate",
    )?;
    Ok(report)
}

fn verify(case: &Case, snapshot: &Snapshot, round: &'static str, cached: bool) -> Outcome {
    let id = snapshot.model().order()[0];
    let data = table(snapshot.model(), id)?;
    let code = Some(text(&case.before["B:B"])?);
    let grid = data.grid().ok_or_else(invalid)?;
    check(
        data.rows() == ROWS
            && data.columns() == COLS
            && data.cells().count() <= 7
            && data.allocated_blocks() <= 3
            && (1..=4).contains(&grid.number_format_ranges().count())
            && data.number_format(0, 0).is_none()
            && data.number_format(0, 1) == code
            && data.number_format(MID - 1, 1) == code
            && data.number_format(MID, 1).is_none()
            && data.number_format(MID + 1, 1) == code
            && data.number_format(LAST, 1) == code
            && data.number_format(LAST, 2).is_none()
            && data.value(MID, 1) == CellValue::Blank
            && data.value(0, 1) == CellValue::Number(number(&case.before["B1"])?),
        STAGE,
        "grid",
    )?;
    let (last, edge) = if round == "first" {
        (CellValue::Blank, CellValue::Blank)
    } else {
        (
            CellValue::Number(number(&case.input["B1048576"])?),
            CellValue::Text(text(&case.input["XFD1048576"])?.into()),
        )
    };
    check(
        data.value(LAST, 1) == last && data.value(LAST, COLS - 1) == edge,
        STAGE,
        "input",
    )?;
    let expected = case.observe[round]
        .as_array()
        .filter(|a| a.len() == FORMULAS.len())
        .ok_or_else(invalid)?;
    for (i, name) in FORMULAS.into_iter().enumerate() {
        let address = at(id, 0, i as u32 + 3);
        let value = Number(number(&expected[i])?);
        let confirmed = snapshot.confirmed_result(address);
        let matches = if cached {
            snapshot.model().formula_cache(address) == Some(&value) && confirmed.is_none()
        } else {
            confirmed == Some(&value)
        };
        check(
            data.formula(0, address.column) == Some(text(&case.before[name])?) && matches,
            STAGE,
            round,
        )?;
    }
    Ok(())
}

fn observed(case: &Case, progress: StreamProgress, read: bool) -> Outcome {
    let peaks = progress.peaks;
    check(
        progress.checkpoints > 0
            && peaks.index_bytes > 0
            && peaks.decoded_bytes > 0
            && (1..ROWS as usize).contains(&peaks.model_bytes)
            && case.observe["temporaryBytes"] == peaks.temporary_bytes
            && if read {
                progress.read_bytes > 0 && progress.written_bytes == 0
            } else {
                progress.phase == StreamPhase::Verify && progress.written_bytes > 0
            },
        STAGE,
        "bytes",
    )
}

fn reopen(
    case: &Case,
    session: &mut Session<'_>,
    snapshot: &Snapshot,
    format: FileFormat,
) -> Result<Snapshot, Failure> {
    let version = snapshot.version();
    let result = session.encode_workbook(snapshot, SaveTarget::NewFile, |step| {
        step.phase == StreamPhase::Encode && step.written_bytes > 0
    });
    check(
        matches!(result, Err(FileError::Cancelled))
            && session.document(version.document)?.snapshot()?.version() == version,
        STAGE,
        "cancel_encode",
    )?;
    let progress = Rc::new(Cell::new(StreamProgress::default()));
    let output = progress.clone();
    let bytes = session.encode_workbook(snapshot, SaveTarget::NewFile, move |step| {
        output.set(step);
        false
    })?;
    observed(case, progress.get(), false)?;
    let result = session.open_workbook_bytes(&bytes, None, |step| {
        step.phase == StreamPhase::Decode && step.read_bytes > 0
    });
    check(
        matches!(result, Err(FileError::Cancelled))
            && session.document(version.document)?.snapshot()?.version() == version,
        STAGE,
        "cancel_open",
    )?;
    verify(
        case,
        &session.document(version.document)?.snapshot()?,
        "second",
        false,
    )?;
    session.close(version.document)?;
    let input = progress.clone();
    let copy = session.open_workbook_bytes(&bytes, None, move |step| {
        input.set(step);
        false
    })?;
    observed(case, progress.get(), true)?;
    check(
        session.input(copy)? == Input::Document(format),
        STAGE,
        "format",
    )?;
    Ok(session.document(copy)?.snapshot()?)
}

fn exercise(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let code = text(&case.before["B:B"])?;
    let input = number(&case.before["B1"])?;
    let [sum, twice, constant] = FORMULAS.map(|name| text(&case.before[name]));
    let formulas = [sum?, twice?, constant?];
    doc.edit(blank.version(), |tx| {
        configure(tx, sheet, |grid| {
            grid.set_number_format(0..ROWS, 1..2, Some(code))
        })?;
        set_number_format(tx, at(sheet, MID, 1), None)?;
        set_value(tx, at(sheet, 0, 1), CellValue::Number(input))?;
        for (index, formula) in formulas.into_iter().enumerate() {
            set_value(
                tx,
                at(sheet, 0, index as u32 + 3),
                CellValue::Formula(formula.into()),
            )?;
        }
        Ok(())
    })?;
    let mut engine = Calculator::default();
    let first = calculate(&mut engine, doc, Command::Full)?;
    verify(case, &first.snapshot, "first", false)?;
    let total = at(sheet, 0, 3);
    let bottom = at(sheet, LAST, 1);
    let edge = at(sheet, LAST, COLS - 1);
    let range = CellRange {
        table: sheet,
        first_row: 0,
        first_column: 1,
        row_count: ROWS,
        column_count: 1,
    };
    check(
        first.evaluated.len() == 3
            && engine.dependencies(total) == [range]
            && engine.dependents(bottom) == BTreeSet::from([total])
            && engine.dependents(edge).is_empty(),
        STAGE,
        "dependencies",
    )?;
    let extra = number(&case.input["B1048576"])?;
    let neighbor = text(&case.input["XFD1048576"])?;
    doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, bottom, CellValue::Number(extra))?;
        set_value(tx, edge, CellValue::Text(neighbor.into()))
    })?;
    let changed = calculate(&mut engine, doc, Command::Edit)?;
    check(
        !changed.rebuilt
            && changed.evaluated == BTreeSet::from([total, at(sheet, 0, 4)])
            && engine.dependencies(total) == [range],
        STAGE,
        "recalculated",
    )?;
    verify(case, &first.snapshot, "first", false)?;
    verify(case, &changed.snapshot, "second", false)?;
    let saved = reopen(case, &mut session, &changed.snapshot, format)?;
    verify(case, &saved, "second", true)?;
    let fresh = calculate(
        &mut Calculator::default(),
        session.document(saved.version().document)?,
        Command::Full,
    )?;
    verify(case, &fresh.snapshot, "second", false)
}

pub(super) fn run(case: &Case) -> Outcome {
    let formats = [
        FileFormat::Xlsx(Conformance::Strict),
        FileFormat::Xlsx(Conformance::Transitional),
        FileFormat::Ods(OdfVersion::V1_2),
        FileFormat::Ods(OdfVersion::V1_3),
        FileFormat::Ods(OdfVersion::V1_4),
        FileFormat::Ods(OdfVersion::V1_4Extended),
    ];
    check(
        case.observe["formats"] == formats.len()
            && case.before["B:B"] == "0.00"
            && case.before["D1"] == "=SUM(B:B)"
            && case.before["E1"] == "=D1*2"
            && case.before["F1"] == "=17"
            && case.input["clear"] == "B524288"
            && case.observe["recalculated"] == serde_json::json!(["D1", "E1"])
            && case.failure["reject"] == "Cancelled"
            && case.failure["keep"] == "snapshot",
        STAGE,
        "case",
    )?;
    for format in formats {
        exercise(case, format)?;
    }
    Ok(())
}

#[test]
fn replays_sparse_column_invalidation_and_cancelled_io() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|case| case.id == "sdk.table_sparse")
        .ok_or_else(invalid)?;
    run(case)?;
    let total = case.observe["second"][0].clone();
    case.observe["second"][0] = case.observe["first"][0].clone();
    check(run(case).is_err(), STAGE, "stale_sum")?;
    case.observe["second"][0] = total;
    case.observe["temporaryBytes"] = 1.into();
    check(run(case).is_err(), STAGE, "unobserved_bytes")
}
