use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue::Number, CalculationSettings, CellAddress, CellValue, Document, ModelError,
    PrecisionLoss, Snapshot,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::Context,
    workbook::table,
};
use eoc::{Conformance, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::Value;

const STAGE: &str = "table_precision";
const CLOCK: Context = Context {
    now: 0.,
    seed: 23,
    cell_limit: 64,
};

fn text(value: &Value) -> Result<&str, Failure> {
    value.as_str().ok_or_else(invalid)
}

fn number(value: &Value) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

fn cells(case: &Case, snapshot: &Snapshot) -> Result<[CellAddress; 3], Failure> {
    let table = snapshot
        .model()
        .sheet_by_name(text(&case.before["sheet"])?)
        .ok_or_else(invalid)?;
    Ok(std::array::from_fn(|i| CellAddress {
        table,
        row: 0,
        column: i as u32,
    }))
}

fn calculate(
    doc: &Document,
    engine: &mut Calculator,
    base: &Snapshot,
) -> Result<Snapshot, Failure> {
    let report = engine
        .calculate(doc, base.version(), Command::Edit, CLOCK)
        .map_err(|error| Failure {
            stage: STAGE,
            code: format!("{error:?}"),
        })?;
    check(
        report.failures.is_empty()
            && report.cycles.is_empty()
            && report.snapshot.pending_formulas().next().is_none(),
        STAGE,
        "calculate",
    )?;
    Ok(report.snapshot)
}

fn values(case: &Case, snapshot: &Snapshot, key: &'static str, cached: bool) -> Outcome {
    let [a, b, c] = cells(case, snapshot)?;
    let sheet = table(snapshot.model(), a.table)?;
    let expected = case.observe[key]
        .as_array()
        .filter(|v| v.len() == 3)
        .ok_or_else(invalid)?;
    check(
        sheet.value(0, 0) == CellValue::Number(number(&expected[0])?),
        STAGE,
        key,
    )?;
    for (cell, name) in [(b, "B1"), (c, "C1")] {
        let value = Number(number(&expected[cell.column as usize])?);
        check(
            sheet.formula(0, cell.column) == Some(text(&case.before[name])?),
            STAGE,
            "formula",
        )?;
        let confirmed = snapshot.confirmed_result(cell);
        let matches = if cached {
            confirmed.is_none() && snapshot.model().formula_cache(cell) == Some(&value)
        } else {
            confirmed == Some(&value)
        };
        check(matches, STAGE, key)?;
    }
    Ok(())
}

fn exercise(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let [a, b, c] = cells(case, &blank)?;
    let original = number(&case.before["A1"])?;
    let source = text(&case.before["formats"][0])?;
    let before = text(&case.before["formats"][1])?;
    let after = text(&case.input["B1"])?;
    let first_formula = text(&case.before["B1"])?;
    let second_formula = text(&case.before["C1"])?;
    let settings = CalculationSettings {
        iterate: true,
        iterate_count: case.input["iterateCount"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(invalid)?,
        iterate_delta: number(&case.input["iterateDelta"])?,
        ..blank.model().calculation_settings()
    };
    let edited = doc.edit(blank.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        set_value(tx, a, CellValue::Number(original))?;
        set_number_format(tx, a, Some(source.into()))?;
        set_value(tx, b, CellValue::Formula(first_formula.into()))?;
        set_number_format(tx, b, Some(before.into()))?;
        set_value(tx, c, CellValue::Formula(second_formula.into()))
    })?;

    let mut engine = Calculator::default();
    let stale = edited.preview_display_precision()?;
    let measured = calculate(doc, &mut engine, &edited)?;
    values(case, &measured, "first", false)?;
    let displayed = CalculationSettings {
        full_precision: false,
        ..settings
    };
    check(
        case.failure["reject"] == "StaleCalculation"
            && matches!(stale.confirm(doc), Err(ModelError::StaleCalculation { .. })),
        STAGE,
        "stale",
    )?;
    let direct = doc.edit(measured.version(), |tx| {
        tx.set_calculation_settings(displayed)
    });
    check(
        case.failure["direct"] == "PrecisionConfirmationRequired"
            && matches!(direct, Err(ModelError::PrecisionConfirmationRequired)),
        STAGE,
        "direct",
    )?;
    let kept = doc.snapshot()?;
    check(
        case.failure["keep"] == "snapshot_and_values"
            && kept.version() == measured.version()
            && kept.model().calculation_settings() == settings,
        STAGE,
        "snapshot",
    )?;
    values(case, &kept, "first", false)?;

    let preview = kept.preview_display_precision()?;
    let stored = number(&case.observe["rounded"][0])?;
    check(
        case.observe["losses"] == preview.losses().len()
            && preview.losses()
                == [PrecisionLoss {
                    address: a,
                    original,
                    stored,
                }]
            && case.observe["formulas"] == preview.formulas_to_recalculate()
            && preview.formulas_to_recalculate() == 2,
        STAGE,
        "preview",
    )?;
    let enabled = preview.confirm(doc)?;
    check(
        enabled.model().calculation_settings() == displayed
            && table(enabled.model(), a.table)?.value(0, 0) == CellValue::Number(stored)
            && enabled.confirmed_result(b).is_none()
            && enabled.confirmed_result(c).is_none(),
        STAGE,
        "confirm",
    )?;
    let rounded = calculate(doc, &mut engine, &enabled)?;
    values(case, &rounded, "rounded", false)?;
    let changed = doc.edit(rounded.version(), |tx| {
        set_number_format(tx, b, Some(after.into()))
    })?;
    check(changed.confirmed_result(c).is_none(), STAGE, "invalidate")?;
    let latest = calculate(doc, &mut engine, &changed)?;
    values(case, &latest, "latest", false)?;
    values(case, &measured, "first", false)?;

    let bytes = session.encode(&latest, SaveTarget::NewFile)?;
    session.close(file)?;
    let copy = session.open_bytes(&bytes)?;
    let doc = session.document(copy)?;
    let reopened = doc.snapshot()?;
    let [a, b, _] = cells(case, &reopened)?;
    let sheet = table(reopened.model(), a.table)?;
    check(
        session.input(copy)? == Input::Document(format)
            && reopened.model().calculation_settings() == displayed
            && sheet.number_format(0, a.column) == Some(source)
            && sheet.number_format(0, b.column) == Some(after),
        STAGE,
        "settings",
    )?;
    values(case, &reopened, "latest", true)?;
    let fresh = calculate(doc, &mut Calculator::default(), &reopened)?;
    values(case, &fresh, "latest", false)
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
    check(case.observe["formats"] == formats.len(), STAGE, "formats")?;
    for format in formats {
        exercise(case, format)?;
    }
    Ok(())
}

#[test]
fn precision_replay_checks_the_downstream_value_and_expired_preview() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|case| case.id == "sdk.table_precision")
        .ok_or_else(invalid)?;
    run(case)?;
    let latest = case.observe["latest"][2].clone();
    case.observe["latest"][2] = case.observe["rounded"][2].clone();
    check(run(case).is_err(), STAGE, "wrong_value")?;
    case.observe["latest"][2] = latest;
    case.failure["reject"] = case.failure["direct"].clone();
    check(run(case).is_err(), STAGE, "wrong_error")
}
