use super::authoring::Room;
use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue::Number, CalculationMode as Mode, CalculationState, CellAddress, CellValue,
    DocumentId, Snapshot,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::Context,
    workbook::table,
};
use eoc::{Conformance, FileFormat, SavePlan, SaveTarget, Session, Source, WorkbookSaveError};
use serde_json::Value;
use std::fs::{self, File};
use std::sync::{Arc, atomic::AtomicBool};

const STAGE: &str = "table_save";
const FIXED: Context = Context {
    now: 45100.25,
    seed: 71,
    cell_limit: 256,
};

fn at(snapshot: &Snapshot, column: u32) -> CellAddress {
    CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column,
    }
}

fn number(value: &Value) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

fn create(
    session: &mut Session<'_>,
    format: FileFormat,
    mode: Mode,
    case: &Case,
) -> Result<DocumentId, Failure> {
    let id = session.create(format)?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let mut settings = base.model().calculation_settings();
    settings.mode = mode;
    settings.calc_on_save = case.before["calcOnSave"].as_bool().ok_or_else(invalid)?;
    let first = number(&case.before["A1"])?;
    let formula = case.before["B1"].as_str().ok_or_else(invalid)?;
    let initial = doc.edit(base.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        set_value(tx, at(&base, 0), CellValue::Number(first))?;
        set_value(tx, at(&base, 1), CellValue::Formula(formula.into()))
    })?;
    let round = Calculator::default()
        .calculate(doc, initial.version(), Command::Full, FIXED)
        .map_err(|error| Failure {
            stage: STAGE,
            code: format!("{error:?}"),
        })?;
    let original = session.encode(&round.snapshot, SaveTarget::NewFile)?;
    session.close(id)?;
    session.open_bytes(&original).map_err(Into::into)
}

fn save(
    session: &mut Session<'_>,
    engine: &mut Calculator,
    id: DocumentId,
    mode: Mode,
    input: f64,
    expected: f64,
) -> Outcome {
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let at_b = at(&base, 1);
    let changed = doc.edit(base.version(), |tx| {
        set_value(tx, at(&base, 0), CellValue::Number(input))
    })?;
    let deferred = mode == Mode::Manual;
    engine.mode_override = Some(if deferred {
        Mode::Automatic
    } else {
        Mode::Manual
    });
    let (round, plan) = session
        .prepare_workbook_save(
            changed.version(),
            SaveTarget::NewFile,
            engine,
            FIXED,
            Arc::new(AtomicBool::new(false)),
        )
        .map_err(|error| Failure {
            stage: STAGE,
            code: format!("{error:?}"),
        })?;
    let SavePlan::Write(bytes) = plan else {
        return Err(invalid());
    };
    let current = round.snapshot;
    check(
        current.version().revision == changed.version().revision
            && current.pending_formulas().any(|cell| cell == at_b) == deferred
            && if deferred {
                round.evaluated.is_empty() && current.confirmed_result(at_b).is_none()
            } else {
                round.evaluated.contains(&at_b)
                    && current.confirmed_result(at_b) == Some(&Number(expected))
            },
        STAGE,
        "round",
    )?;
    doc.mark_saved(&current)?;
    let copy = session.open_bytes(&bytes)?;
    let restored = session.document(copy)?.snapshot()?;
    let settings = restored.model().calculation_settings();
    let cell = at(&restored, 1);
    let kind = if deferred {
        CalculationState::Stale
    } else {
        CalculationState::FileCache
    };
    let sheet = table(restored.model(), cell.table)?;
    check(
        settings.mode == mode
            && !settings.calc_on_save
            && (!deferred || settings.full_calc_on_load)
            && sheet.value(0, 0) == CellValue::Number(input)
            && sheet.formula(0, 1) == table(base.model(), at_b.table)?.formula(0, 1)
            && restored.calculation_state(cell) == kind
            && restored.confirmed_result(cell).is_none()
            && restored.model().formula_cache(cell) == Some(&Number(expected)),
        STAGE,
        "reopen",
    )?;
    session.close(copy)?;
    Ok(())
}

pub(super) fn run(case: &Case) -> Outcome {
    check(
        case.input["order"] == serde_json::json!(["auto", "manual", "auto", "manual"])
            && case.observe["after"] == serde_json::json!(["FileCache", "Stale"])
            && case.failure["reject"] == "Uncomputed"
            && case.failure["keep"] == "formula",
        STAGE,
        "case",
    )?;
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut session = Session::default();
        let mut engine = Calculator::default();
        let format = FileFormat::Xlsx(class);
        let auto = create(&mut session, format, Mode::Automatic, case)?;
        let hand = create(&mut session, format, Mode::Manual, case)?;
        for i in 0..4 {
            let (id, mode) = if i % 2 == 0 {
                (auto, Mode::Automatic)
            } else {
                (hand, Mode::Manual)
            };
            save(
                &mut session,
                &mut engine,
                id,
                mode,
                number(&case.input["A1"][i])?,
                number(&case.observe["B1"][i])?,
            )?;
        }
        let last = session.document(auto)?.snapshot()?;
        refuse(case, &session.encode(&last, SaveTarget::NewFile)?)?;
    }
    Ok(())
}

/// Only the original is protected from a formula without a result. A new file says that it needs a calculation.
fn refuse(case: &Case, original: &[u8]) -> Outcome {
    let room = Room::new()?;
    let path = room.file("original.xlsx");
    fs::write(&path, original)?;
    let file = File::open(&path)?;
    let mut session = Session::default();
    let id = session.open(Source {
        file: &file,
        credential: None,
    })?;
    let doc = session.document(id)?;
    let base = doc.snapshot()?;
    let bad = at(&base, 1);
    let expression = case.input["unknown"].as_str().ok_or_else(invalid)?;
    let changed = doc.edit(base.version(), |tx| {
        set_value(tx, bad, CellValue::Formula(expression.into()))
    })?;
    let mut engine = Calculator::default();
    let mut plan = |snapshot: &Snapshot, target| {
        session.prepare_workbook_save(
            snapshot.version(),
            target,
            &mut engine,
            FIXED,
            Arc::new(AtomicBool::new(false)),
        )
    };
    let result = plan(&changed, SaveTarget::Original);
    let kept = doc.snapshot()?;
    check(
        matches!(result, Err(WorkbookSaveError::Failed(ref failures)) if failures.contains_key(&bad))
            && kept.calculation_state(bad) == CalculationState::Uncomputed
            && kept.confirmed_result(bad).is_none()
            && table(kept.model(), bad.table)?.formula(0, 1) == Some(expression)
            && doc.is_modified()?
            && fs::read(&path)? == original,
        STAGE,
        "failure",
    )?;
    let Ok((round, SavePlan::Write(bytes))) = plan(&kept, SaveTarget::NewFile) else {
        return Err(Failure::assertion(STAGE, "new_file"));
    };
    let copy = session.open_bytes(&bytes)?;
    let restored = session.document(copy)?.snapshot()?;
    let cell = at(&restored, 1);
    check(
        round.failures.contains_key(&bad)
            && restored.calculation_state(cell) == CalculationState::Stale
            && restored.model().formula_cache(cell).is_none()
            && table(restored.model(), cell.table)?.formula(0, 1) == Some(expression),
        STAGE,
        "new_file",
    )
}

#[test]
fn replay_distinguishes_recalculation_from_deferred_file_values() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_save")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["B1"][1] = 24.into();
    check(run(case).is_err(), STAGE, "stale_cache")
}
