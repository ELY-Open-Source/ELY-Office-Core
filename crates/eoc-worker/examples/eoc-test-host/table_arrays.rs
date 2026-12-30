use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Document, FormulaKind, ObjectId,
    Snapshot,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::Context,
    workbook::table,
};
use eoc::{Conformance, FileError, FileFormat, Input, OdfVersion, SaveTarget, Session};
use serde_json::Value as Json;

const STAGE: &str = "table_arrays";
const SEQUENCE: &str = "=SEQUENCE(B1,2,10,2)";
const MIRROR: &str = "=D1#";
const SUM: &str = "=SUM(G1#)";

fn text(value: &Json) -> Result<&str, Failure> {
    value.as_str().ok_or_else(invalid)
}

fn number(value: &Json) -> Result<f64, Failure> {
    value.as_f64().ok_or_else(invalid)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document) -> Result<Snapshot, Failure> {
    let context = Context {
        now: 0.0,
        seed: 21,
        cell_limit: 4096,
    };
    let report = Calculator::default()
        .calculate(doc, doc.snapshot()?.version(), Command::Full, context)
        .map_err(|error| Failure {
            stage: STAGE,
            code: format!("{error:?}"),
        })?;
    check(
        report.failures.is_empty()
            && report.cycles.is_empty()
            && report.snapshot.pending_formulas().next().is_none(),
        STAGE,
        "complete",
    )?;
    Ok(report.snapshot)
}

fn reopen(
    session: &mut Session<'_>,
    current: &Snapshot,
    format: FileFormat,
) -> Result<Snapshot, Failure> {
    let bytes = session.encode(current, SaveTarget::NewFile)?;
    session.close(current.version().document)?;
    let copy = session.open_bytes(&bytes)?;
    check(
        session.input(copy)? == Input::Document(format),
        STAGE,
        "format",
    )?;
    Ok(session.document(copy)?.snapshot()?)
}

#[derive(Clone, Copy)]
enum Source {
    Calculated,
    Saved(FileFormat),
}

fn value(
    snapshot: &Snapshot,
    source: Source,
    address: CellAddress,
    expected: Option<Value>,
) -> Outcome {
    match source {
        Source::Calculated => check(
            snapshot.confirmed_result(address) == expected.as_ref(),
            STAGE,
            "confirmed",
        ),
        Source::Saved(_) => check(
            snapshot.model().formula_cache(address) == expected.as_ref()
                && snapshot.confirmed_result(address).is_none(),
            STAGE,
            "cache",
        ),
    }
}

fn verify(snapshot: &Snapshot, source: Source, rows: u32, sum: Option<f64>) -> Outcome {
    let sheet = snapshot.model().order()[0];
    let data = table(snapshot.model(), sheet)?;
    check(
        data.value(0, 1) == CellValue::Number(f64::from(rows))
            && data.value(3, 4) == CellValue::Text("00123".into())
            && data.number_format(1, 4) == Some("0.00"),
        STAGE,
        "input",
    )?;
    let has_mirror = sum.is_some();
    if let Source::Saved(format) = source {
        let (owner, mirror, total) = if matches!(format, FileFormat::Xlsx(_)) {
            (
                "=_xlfn.SEQUENCE(B1,2,10,2)",
                "=_xlfn.ANCHORARRAY(D1)",
                "=SUM(_xlfn.ANCHORARRAY(G1))",
            )
        } else {
            (SEQUENCE, MIRROR, SUM)
        };
        check(
            data.formula(0, 3) == Some(owner)
                && data.formula(0, 6) == has_mirror.then_some(mirror)
                && data.formula(0, 9) == has_mirror.then_some(total)
                && data.formula_regions().len() == 1 + usize::from(has_mirror),
            STAGE,
            "formula",
        )?;
    }
    for first in [3, 6] {
        let active = first == 3 || has_mirror;
        let anchor = at(sheet, 0, first);
        let expected = active.then_some(CellRange {
            table: sheet,
            first_row: 0,
            first_column: first,
            row_count: rows,
            column_count: 2,
        });
        match source {
            Source::Calculated => check(snapshot.spill(anchor) == expected, STAGE, "spill")?,
            Source::Saved(_) => check(
                data.formula_region(0, first).map(|area| area.range(sheet)) == expected
                    && data.formula_kind(0, first) == active.then_some(&FormulaKind::Dynamic),
                STAGE,
                "region",
            )?,
        }
        for row in 0..3 {
            for offset in 0..2 {
                let cell = at(sheet, row, first + offset);
                let result = (active && row < rows)
                    .then_some(Value::Number(f64::from(10 + 4 * row + 2 * offset)));
                value(snapshot, source, cell, result)?;
                if cell != anchor || !active {
                    check(
                        data.value(row, cell.column) == CellValue::Blank,
                        STAGE,
                        "member",
                    )?;
                }
            }
        }
    }
    if !has_mirror {
        check(data.value(0, 9) == CellValue::Blank, STAGE, "clear_total")?;
    }
    value(snapshot, source, at(sheet, 0, 9), sum.map(Value::Number))
}

fn blocked(case: &Case, snapshot: &Snapshot, source: Source) -> Outcome {
    let sheet = snapshot.model().order()[0];
    let data = table(snapshot.model(), sheet)?;
    let owner = at(sheet, 0, 3);
    check(
        data.value(2, 4) == CellValue::Text("1000".into())
            && data.value(3, 4) == CellValue::Text("00123".into())
            && data.number_format(1, 4) == Some("0.00")
            && snapshot.spill(owner).is_none(),
        STAGE,
        "blocker",
    )?;
    if let Source::Saved(_) = source {
        check(
            data.formula_region(0, 3).is_some_and(|area| {
                area.kind == FormulaKind::Dynamic && area.rows == (0..1) && area.columns == (3..4)
            }),
            STAGE,
            "blocked_region",
        )?;
    }
    let error = if matches!(source, Source::Saved(FileFormat::Xlsx(_))) {
        check(
            snapshot.model().calculation_settings().full_calc_on_load,
            STAGE,
            "recalculate",
        )?;
        None
    } else {
        Some(Value::Error(text(&case.failure["reject"])?.into()))
    };
    value(snapshot, source, owner, error)?;
    for (row, column) in [(0, 4), (1, 3), (1, 4), (2, 3)] {
        check(
            data.value(row, column) == CellValue::Blank,
            STAGE,
            "clear_member",
        )?;
        value(snapshot, source, at(sheet, row, column), None)?;
    }
    value(snapshot, source, at(sheet, 2, 4), None)
}

fn exercise(case: &Case, format: FileFormat) -> Outcome {
    let mut session = Session::default();
    let file = session.create(format)?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let sheet = blank.model().order()[0];
    let owner = text(&case.before["D1"])?;
    let mirror = text(&case.before["G1"])?;
    let total = text(&case.before["J1"])?;
    let neighbor = text(&case.before["E4"])?;
    let mut current = doc.edit(blank.version(), |tx| {
        for (column, formula) in [(3, owner), (6, mirror), (9, total)] {
            set_value(tx, at(sheet, 0, column), CellValue::Formula(formula.into()))?;
        }
        set_number_format(tx, at(sheet, 1, 4), Some("0.00".into()))?;
        set_value(tx, at(sheet, 3, 4), CellValue::Text(neighbor.into()))
    })?;
    for (index, rows) in [2_u32, 3, 1].into_iter().enumerate() {
        let amount = number(&case.input["rows"][index])?;
        let total = number(&case.observe["sums"][index])?;
        let doc = session.document(current.version().document)?;
        let sheet = current.model().order()[0];
        doc.edit(current.version(), |tx| {
            set_value(tx, at(sheet, 0, 1), CellValue::Number(amount))
        })?;
        let ready = calculate(doc)?;
        verify(&ready, Source::Calculated, rows, Some(total))?;
        let fresh = reopen(&mut session, &ready, format)?;
        verify(&fresh, Source::Saved(format), rows, Some(total))?;
        current = calculate(session.document(fresh.version().document)?)?;
        verify(&current, Source::Calculated, rows, Some(total))?;
    }

    let doc = session.document(current.version().document)?;
    let sheet = current.model().order()[0];
    doc.edit(current.version(), |tx| {
        set_value(tx, at(sheet, 0, 9), CellValue::Blank)?;
        set_value(tx, at(sheet, 0, 6), CellValue::Blank)
    })?;
    let single = calculate(doc)?;
    verify(&single, Source::Calculated, 1, None)?;
    let cleaned = reopen(&mut session, &single, format)?;
    verify(&cleaned, Source::Saved(format), 1, None)?;
    let doc = session.document(cleaned.version().document)?;
    let sheet = cleaned.model().order()[0];
    doc.edit(cleaned.version(), |tx| {
        set_value(tx, at(sheet, 0, 1), CellValue::Number(3.))?;
        set_value(tx, at(sheet, 2, 4), CellValue::Text("1000".into()))
    })?;
    let denied = calculate(doc)?;
    blocked(case, &denied, Source::Calculated)?;
    let pending = if matches!(format, FileFormat::Ods(OdfVersion::V1_2 | OdfVersion::V1_3)) {
        check(
            session.encode(&denied, SaveTarget::NewFile) == Err(FileError::Unrepresentable)
                && doc.snapshot()?.version() == denied.version(),
            STAGE,
            "typed_error",
        )?;
        denied
    } else {
        let saved = reopen(&mut session, &denied, format)?;
        blocked(case, &saved, Source::Saved(format))?;
        let rebuilt = calculate(session.document(saved.version().document)?)?;
        blocked(case, &rebuilt, Source::Calculated)?;
        rebuilt
    };
    let doc = session.document(pending.version().document)?;
    let sheet = pending.model().order()[0];
    doc.edit(pending.version(), |tx| {
        set_value(tx, at(sheet, 2, 4), CellValue::Blank)
    })?;
    let restored = calculate(doc)?;
    verify(&restored, Source::Calculated, 3, None)?;
    check(
        restored.confirmed_result(at(sheet, 2, 4))
            == Some(&Value::Number(number(&case.observe["restored"])?)),
        STAGE,
        "restored",
    )?;
    let saved = reopen(&mut session, &restored, format)?;
    verify(&saved, Source::Saved(format), 3, None)?;
    let rebuilt = calculate(session.document(saved.version().document)?)?;
    verify(&rebuilt, Source::Calculated, 3, None)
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
            && case.before["B1"] == case.input["rows"][0]
            && case.input["rows"]
                .as_array()
                .is_some_and(|items| items.len() == 3)
            && case.observe["sums"]
                .as_array()
                .is_some_and(|items| items.len() == 3)
            && case.input["block"] == "E3"
            && case.input["clear"] == serde_json::json!(["G1", "J1"])
            && case.failure["keep"] == "blocker_and_style",
        STAGE,
        "case",
    )?;
    for format in formats {
        exercise(case, format)?;
    }
    Ok(())
}

#[test]
fn replays_dynamic_spills_and_clears_retired_results() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|case| case.id == "sdk.table_arrays")
        .ok_or_else(invalid)?;
    run(case)?;
    let total = case.observe["sums"][2].clone();
    case.observe["sums"][2] = case.observe["sums"][0].clone();
    check(run(case).is_err(), STAGE, "stale_sum")?;
    case.observe["sums"][2] = total;
    case.failure["reject"] = "#N/A".into();
    check(run(case).is_err(), STAGE, "wrong_error")
}
