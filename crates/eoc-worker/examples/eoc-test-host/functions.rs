use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue::{Error as CellError, Number},
    CellAddress, CellValue, Document, ObjectId, Snapshot,
};
use eoc::table::calculation::{Calculator, Command, Error, Failure as Rejection, Mode, Report};
use eoc::table::eval::Context;
use eoc::table::{edit, workbook};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::Value;

const STAGE: &str = "table_functions";
const CLOCK: Context = Context {
    now: 0.0,
    seed: 21,
    cell_limit: 4096,
};
const OUTPUTS: usize = 6;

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

fn items(value: &Value, n: usize) -> Result<&[Value], Failure> {
    value
        .as_array()
        .filter(|v| v.len() == n)
        .map(Vec::as_slice)
        .ok_or_else(invalid)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn sheet(case: &Case, snapshot: &Snapshot) -> Result<ObjectId, Failure> {
    snapshot
        .model()
        .sheet_by_name(text(&case.before["sheet"])?)
        .ok_or_else(invalid)
}

fn populate(case: &Case, doc: &Document) -> Result<Snapshot, Failure> {
    let blank = doc.snapshot()?;
    let id = sheet(case, &blank)?;
    let mut cells = Vec::new();
    for (column, key) in ["a", "b"].into_iter().enumerate() {
        for (row, raw) in items(&case.before[key], 3)?.iter().enumerate() {
            cells.push((
                at(id, row as u32, column as u32),
                CellValue::Number(number(raw)?),
            ));
        }
    }
    for (i, formula) in items(&case.before["formulas"], OUTPUTS)?.iter().enumerate() {
        cells.push((
            at(id, 0, i as u32 + 2),
            CellValue::Formula(text(formula)?.into()),
        ));
    }
    Ok(doc.edit(blank.version(), |tx| {
        for (cell, value) in cells {
            edit::set_value(tx, cell, value)?;
        }
        Ok(())
    })?)
}

#[derive(Clone, Copy)]
enum Source {
    Confirmed,
    Deferred,
    File,
}

fn verify(case: &Case, snapshot: &Snapshot, key: &str, source: Source) -> Outcome {
    let id = sheet(case, snapshot)?;
    let model = snapshot.model();
    let data = workbook::table(model, id)?;
    let values = items(&case.observe[key], OUTPUTS)?;
    let formulas = items(&case.before["formulas"], OUTPUTS)?;
    for (i, (raw, formula)) in values.iter().zip(formulas).enumerate() {
        let cell = at(id, 0, i as u32 + 2);
        let expected = Number(number(raw)?);
        check(
            data.formula(cell.row, cell.column) == Some(text(formula)?),
            STAGE,
            "formula",
        )?;
        match source {
            Source::Confirmed => check(
                snapshot.confirmed_result(cell) == Some(&expected),
                STAGE,
                "confirmed",
            )?,
            Source::Deferred => check(
                snapshot.result(cell) == Some(&expected)
                    && snapshot.confirmed_result(cell).is_none()
                    && snapshot.pending_formulas().any(|pending| pending == cell),
                STAGE,
                "pending",
            )?,
            Source::File => check(
                model.formula_cache(cell) == Some(&expected)
                    && snapshot.confirmed_result(cell).is_none(),
                STAGE,
                "cache",
            )?,
        }
    }
    Ok(())
}

fn complete(case: &Case, report: &Report, key: &str) -> Outcome {
    check(
        report.failures.is_empty()
            && report.evaluated.len() == OUTPUTS
            && report.snapshot.pending_formulas().next().is_none(),
        STAGE,
        "complete",
    )?;
    verify(case, &report.snapshot, key, Source::Confirmed)
}

fn rejection(case: &Case, doc: &Document, engine: &mut Calculator, base: &Snapshot) -> Outcome {
    let id = sheet(case, base)?;
    let branch = at(id, 0, 8);
    let dependent = at(id, 0, 9);
    let expression = text(&case.failure["formula"])?;
    let inserted = doc.edit(base.version(), |tx| {
        edit::set_value(tx, branch, CellValue::Formula(expression.into()))?;
        edit::set_value(tx, dependent, CellValue::Formula("=I1+1".into()))
    })?;
    let skipped = engine
        .calculate(doc, inserted.version(), Command::Full, CLOCK)
        .map_err(fail)?;
    let amount = number(&case.observe["latest"][0])?;
    check(
        skipped.failures.is_empty()
            && skipped.snapshot.confirmed_result(branch) == Some(&Number(amount))
            && skipped.snapshot.confirmed_result(dependent) == Some(&Number(amount + 1.0))
            && !engine.dependencies(branch).is_empty(),
        STAGE,
        "unselected",
    )?;
    let input = number(&case.failure["A1"])?;
    let changed = doc.edit(skipped.snapshot.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Number(input))
    })?;
    let failed = engine
        .calculate(doc, changed.version(), Command::Full, CLOCK)
        .map_err(fail)?;
    let error = CellError(text(&case.failure["error"])?.into());
    check(
        case.failure["reject"] == "Unsupported"
            && case.failure["keep"] == "unconfirmed"
            && matches!(failed.failures.get(&branch), Some(Rejection::Unsupported(name)) if name == "WEBSERVICE")
            && failed.failures.get(&dependent) == Some(&Rejection::Dependency(branch))
            && failed.failures.len() == 2
            && failed.snapshot.confirmed_result(at(id, 0, 6)) == Some(&error)
            && failed.snapshot.confirmed_result(at(id, 0, 4)) == Some(&CellError("#N/A".into())),
        STAGE,
        "reject",
    )?;
    let current = doc.snapshot()?;
    check(
        current.version() == failed.snapshot.version()
            && current.pending_formulas().eq([branch, dependent])
            && current.confirmed_result(branch).is_none()
            && current.confirmed_result(dependent).is_none()
            && workbook::table(current.model(), id)?.formula(0, 8) == Some(expression)
            && skipped.snapshot.confirmed_result(branch) == Some(&Number(amount))
            && skipped.snapshot.confirmed_result(dependent) == Some(&Number(amount + 1.0)),
        STAGE,
        "unconfirmed",
    )
}

fn exercise(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let populated = populate(case, doc)?;
    let id = sheet(case, &populated)?;
    let mut engine = Calculator::default();
    engine.mode_override = Some(Mode::Manual);
    let idle = engine
        .calculate(doc, populated.version(), Command::Edit, CLOCK)
        .map_err(fail)?;
    check(
        idle.evaluated.is_empty()
            && idle.failures.is_empty()
            && case.observe["pending"] == idle.snapshot.pending_formulas().count()
            && idle.snapshot.pending_formulas().count() == OUTPUTS,
        STAGE,
        "manual",
    )?;
    let first = engine
        .calculate(doc, idle.snapshot.version(), Command::Full, CLOCK)
        .map_err(fail)?;
    complete(case, &first, "first")?;
    let replacement = number(&case.input["B1"])?;
    let changed = doc.edit(first.snapshot.version(), |tx| {
        edit::set_value(tx, at(id, 0, 1), CellValue::Number(replacement))
    })?;
    let deferred = engine
        .calculate(doc, changed.version(), Command::Edit, CLOCK)
        .map_err(fail)?;
    check(
        deferred.evaluated.is_empty()
            && deferred.failures.is_empty()
            && case.observe["pending"] == deferred.snapshot.pending_formulas().count(),
        STAGE,
        "deferred",
    )?;
    verify(case, &deferred.snapshot, "first", Source::Deferred)?;
    let latest = engine
        .calculate(doc, deferred.snapshot.version(), Command::Full, CLOCK)
        .map_err(fail)?;
    complete(case, &latest, "latest")?;
    verify(case, &first.snapshot, "first", Source::Confirmed)?;

    let bytes = session.encode(&latest.snapshot, SaveTarget::NewFile)?;
    let copy = session.open_bytes(&bytes)?;
    check(
        session.input(copy)? == Input::Document(format),
        STAGE,
        "format",
    )?;
    let doc = session.document(copy)?;
    let reopened = doc.snapshot()?;
    let id = sheet(case, &reopened)?;
    check(
        workbook::table(reopened.model(), id)?.value(0, 1) == CellValue::Number(replacement),
        STAGE,
        "input",
    )?;
    verify(case, &reopened, "latest", Source::File)?;
    let mut rebuilt = Calculator::default();
    let fresh = rebuilt
        .calculate(doc, reopened.version(), Command::Rebuild, CLOCK)
        .map_err(fail)?;
    complete(case, &fresh, "latest")?;
    rejection(case, doc, &mut rebuilt, &fresh.snapshot)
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
        case.input["mode"] == "manual"
            && case.input["full"] == true
            && case.observe["formats"] == formats.len(),
        STAGE,
        "formats",
    )?;
    for format in formats {
        exercise(case, format)?;
    }
    Ok(())
}

#[test]
fn function_replay_checks_changed_results_and_unsupported_dependencies() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|case| case.id == "sdk.table_functions")
        .ok_or_else(invalid)?;
    run(case)?;
    let previous = case.observe["latest"][3].clone();
    case.observe["latest"][3] = case.observe["first"][3].clone();
    check(run(case).is_err(), STAGE, "wrong_value")?;
    case.observe["latest"][3] = previous;
    case.failure["error"] = "#N/A".into();
    check(run(case).is_err(), STAGE, "wrong_error")
}
