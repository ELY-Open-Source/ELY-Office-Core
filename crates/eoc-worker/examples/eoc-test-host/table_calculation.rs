use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{CalculatedValue, CellAddress, CellRange, CellValue, ModelError, Snapshot};
use eoc::table::calculation::{Calculator, Command, Error, Mode};
use eoc::table::eval::Context;
use eoc::table::format::{DateSystem, Locale, display};
use eoc::table::{edit, workbook};
use eoc::{Conformance, FileFormat, SaveTarget, Session};
use serde_json::Value;

const STAGE: &str = "table_calculation";
const CLOCK: Context = Context {
    now: 0.0,
    seed: 21,
    cell_limit: 4096,
};

fn number(v: &Value) -> Result<f64, Failure> {
    v.as_f64().ok_or_else(invalid)
}
fn string(v: &Value) -> Result<&str, Failure> {
    v.as_str().ok_or_else(invalid)
}
fn fail(code: Error) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{code:?}"),
    }
}

fn measure(snapshot: &Snapshot, expected: f64) -> Outcome {
    let sheet = snapshot.model().order()[0];
    for column in [2, 3] {
        let at = CellAddress {
            table: sheet,
            row: 0,
            column,
        };
        check(
            snapshot.confirmed_result(at) == Some(&CalculatedValue::Number(expected)),
            STAGE,
            "confirmed",
        )?;
    }
    check(
        snapshot.pending_formulas().next().is_none(),
        STAGE,
        "complete",
    )
}

fn exercise(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    check(
        blank
            .model()
            .sheet(sheet)
            .is_some_and(|s| s.name == case.before["sheet"]),
        STAGE,
        "sheet",
    )?;
    let cell = |column| CellAddress {
        table: sheet,
        row: 0,
        column,
    };
    let input = number(&case.before["input"])?;
    let price = number(&case.before["price"])?;
    let formula = string(&case.before["formula"])?;
    let sum = string(&case.before["sum"])?;
    let code = string(&case.before["format"])?;
    let initial = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, cell(0), CellValue::Number(input))?;
        edit::set_value(tx, cell(1), CellValue::Number(price))?;
        edit::set_value(tx, cell(2), CellValue::Formula(formula.into()))?;
        edit::set_value(tx, cell(3), CellValue::Formula(sum.into()))?;
        edit::set_number_format(tx, cell(3), Some(code.into()))
    })?;
    let mut engine = Calculator::default();
    let first = engine
        .calculate(doc, initial.version(), Command::Edit, CLOCK)
        .map_err(fail)?;
    let original = number(&case.observe["first"])?;
    measure(&first.snapshot, original)?;
    check(case.input["mode"] == "manual", STAGE, "mode")?;
    engine.mode_override = Some(Mode::Manual);
    let amount = number(&case.input["set"])?;
    let change = doc.edit(first.snapshot.version(), |tx| {
        edit::set_value(tx, cell(0), CellValue::Number(amount))
    })?;
    let manual = engine
        .calculate(doc, change.version(), Command::Edit, CLOCK)
        .map_err(fail)?;
    check(
        manual.evaluated.is_empty()
            && manual.snapshot.result(cell(3)) == Some(&CalculatedValue::Number(original))
            && manual.snapshot.confirmed_result(cell(3)).is_none()
            && case.observe["pending"] == manual.snapshot.pending_formulas().count(),
        STAGE,
        "deferred",
    )?;
    let stale = engine.calculate(doc, first.snapshot.version(), Command::Recalculate, CLOCK);
    let current = doc.snapshot()?;
    check(
        matches!(stale, Err(Error::Model(ModelError::StaleRevision { .. })))
            && case.failure["reject"] == "StaleRevision"
            && case.failure["keep"] == "formula_and_pending"
            && current.version() == manual.snapshot.version()
            && current.pending_formulas().eq([cell(2), cell(3)])
            && workbook::table(current.model(), sheet)?.formula(0, 2) == Some(formula),
        STAGE,
        "stale",
    )?;
    check(case.input["range"] == "D1", STAGE, "range")?;
    let range = CellRange {
        table: sheet,
        first_row: 0,
        first_column: 3,
        row_count: 1,
        column_count: 1,
    };
    let selected = engine
        .calculate(doc, current.version(), Command::Range(range), CLOCK)
        .map_err(fail)?;
    let expected = number(&case.observe["latest"])?;
    measure(&selected.snapshot, expected)?;
    check(
        selected.evaluated.iter().copied().eq([cell(2), cell(3)])
            && engine.dependents(cell(0)).contains(&cell(2))
            && engine.dependents(cell(2)).contains(&cell(3)),
        STAGE,
        "dependencies",
    )?;
    let bytes = session.encode(&selected.snapshot, SaveTarget::NewFile)?;
    let id = session.open_bytes(&bytes)?;
    let doc = session.document(id)?;
    let reload = doc.snapshot()?;
    let id = reload.model().order()[0];
    let price = CellAddress {
        table: id,
        row: 0,
        column: 3,
    };
    let book = workbook::table(reload.model(), id)?;
    check(
        book.number_format(0, 3) == Some(code)
            && book.formula(0, 3) == Some(sum)
            && reload.model().formula_cache(price) == Some(&CalculatedValue::Number(expected))
            && reload.confirmed_result(price).is_none(),
        STAGE,
        "reopen",
    )?;
    let locale = Locale::from_tag(string(&case.input["locale"])?).map_err(|_| invalid())?;
    let rebuilt = engine
        .calculate(doc, reload.version(), Command::Rebuild, CLOCK)
        .map_err(fail)?;
    check(
        rebuilt.rebuilt && case.input["rebuild"] == true,
        STAGE,
        "rebuild",
    )?;
    measure(&rebuilt.snapshot, expected)?;
    let rendered = display(
        rebuilt
            .snapshot
            .confirmed_result(price)
            .ok_or_else(invalid)?,
        code,
        locale,
        DateSystem::Excel1900,
    )
    .map_err(|e| Failure {
        stage: STAGE,
        code: format!("{e:?}"),
    })?;
    check(rendered == case.observe["display"], STAGE, "display")
}

pub(crate) fn run(case: &Case) -> Outcome {
    let classes = [Conformance::Strict, Conformance::Transitional];
    check(case.observe["formats"] == classes.len(), STAGE, "classes")?;
    for class in classes {
        exercise(case, FileFormat::Xlsx(class))?;
    }
    Ok(())
}

#[test]
fn replays_cell_evaluation_cache_and_localized_display() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_calculation")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["display"] = Value::from("37,500.00");
    check(run(case).is_err(), STAGE, "wrong_display")
}
