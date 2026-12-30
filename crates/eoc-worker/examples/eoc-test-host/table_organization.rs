use super::{Case, Failure, Outcome, check, invalid};
use eoc::model::{
    CalculatedValue, CellAddress, CellRange, CellValue, FilterColumn, FilterCondition, ModelError,
    Snapshot,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::eval::Context;
use eoc::table::{edit, organize, pivot, workbook};
use eoc::{SaveTarget, Session};

const STAGE: &str = "table_organization";
const BOOK: &[u8] = include_bytes!("../../../../tests/fixtures/analysis.xlsx");

fn fail(error: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{error:?}"),
    }
}

fn layout(case: &Case, s: &Snapshot) -> Result<(CellRange, CellAddress), Failure> {
    let lookup = |key: &str| {
        s.model()
            .sheet_by_name(case.before[key].as_str().ok_or_else(invalid)?)
            .ok_or_else(invalid)
    };
    let source = CellRange {
        table: lookup("sheet")?,
        first_row: 0,
        first_column: 0,
        row_count: 4,
        column_count: 4,
    };
    let anchor = CellAddress {
        table: lookup("pivot")?,
        row: 0,
        column: 0,
    };
    let report = pivot::get(s, anchor).map_err(fail)?;
    check(
        report.layout.source == source
            && report.cache.len() == 3
            && report.cache.fields().len() == 4,
        STAGE,
        "source",
    )?;
    Ok((source, anchor))
}

fn totals(s: &Snapshot, anchor: CellAddress, expected: f64, b: f64) -> Outcome {
    let t = workbook::table(s.model(), anchor.table)?;
    check(
        t.value(1, 0) == CellValue::Text("A".into())
            && t.value(2, 0) == CellValue::Text("B".into())
            && t.value(1, 1) == CellValue::Number(expected)
            && t.value(2, 1) == CellValue::Number(b),
        STAGE,
        "output",
    )
}

fn calculate(
    engine: &mut Calculator,
    doc: &eoc::model::Document,
    s: &Snapshot,
    range: CellRange,
) -> Result<Snapshot, Failure> {
    let context = Context {
        now: 0.,
        seed: 21,
        cell_limit: 4096,
    };
    let report = engine
        .calculate(doc, s.version(), Command::Range(range), context)
        .map_err(fail)?;
    check(
        report.failures.is_empty() && report.cycles.is_empty(),
        STAGE,
        "calculation",
    )?;
    Ok(report.snapshot)
}

pub(crate) fn run(case: &Case) -> Outcome {
    let mut session = Session::default();
    let id = session.open_bytes(BOOK).map_err(|e| Failure {
        stage: "analysis_open",
        code: format!("{e:?}"),
    })?;
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let (source, anchor) = layout(case, &original)?;
    let quantity = CellAddress {
        table: source.table,
        row: 1,
        column: 1,
    };
    let old = case.before["total"].as_f64().ok_or_else(invalid)?;
    let b = case.before["other"].as_f64().ok_or_else(invalid)?;
    totals(&original, anchor, old, b)?;
    let mut engine = Calculator::default();
    let ready = calculate(&mut engine, doc, &original, source)?;
    check(
        pivot::status(&ready, anchor).map_err(fail)? == pivot::Status::Current,
        STAGE,
        "current",
    )?;
    let amount = case.input["quantity"].as_f64().ok_or_else(invalid)?;
    let changed = doc.edit(ready.version(), |tx| {
        edit::set_value(tx, quantity, CellValue::Number(amount))
    })?;
    check(
        pivot::status(&changed, anchor).map_err(fail)? == pivot::Status::SourceChanged(quantity),
        STAGE,
        "dirty",
    )?;
    let reject = pivot::refresh(doc, &ready, anchor);
    check(
        matches!(
            reject,
            Err(pivot::Error::Model(ModelError::StaleRevision { .. }))
        ) && case.failure["reject"] == "StaleRevision"
            && case.failure["keep"] == "old_cache_and_cells"
            && doc.snapshot()?.version() == changed.version()
            && pivot::get(&ready, anchor).map_err(fail)?
                == pivot::get(&changed, anchor).map_err(fail)?,
        STAGE,
        "stale",
    )?;
    totals(&changed, anchor, old, b)?;
    let calculated = calculate(&mut engine, doc, &changed, source)?;
    let fresh = pivot::refresh(doc, &calculated, anchor).map_err(fail)?;
    let total = case.observe["total"].as_f64().ok_or_else(invalid)?;
    let measure = case.observe["measure"].as_f64().ok_or_else(invalid)?;
    totals(&fresh, anchor, total, b)?;
    check(
        pivot::get(&fresh, anchor).map_err(fail)?.cache.value(0, 3)
            == Some(CalculatedValue::Number(measure))
            && pivot::status(&fresh, anchor).map_err(fail)?
                == pivot::Status::Unconfirmed(CellAddress {
                    column: 3,
                    ..quantity
                }),
        STAGE,
        "refresh",
    )?;
    let confirmed = calculate(&mut engine, doc, &fresh, source)?;
    check(
        pivot::status(&confirmed, anchor).map_err(fail)? == pivot::Status::Current,
        STAGE,
        "source_confirmed",
    )?;
    let undone = doc.undo(confirmed.version())?;
    totals(&undone, anchor, old, b)?;
    let restored = doc.redo(undone.version())?;
    let key = case.input["keep"].as_str().ok_or_else(invalid)?;
    let rule = FilterColumn {
        column: 0,
        condition: FilterCondition::Values {
            items: vec![key.into()],
            blank: false,
        },
    };
    let filtered = organize::apply_filter(doc, &restored, source, vec![rule])?;
    let saved = calculate(&mut engine, doc, &filtered, source)?;
    let output = session
        .encode(&saved, SaveTarget::NewFile)
        .map_err(|e| Failure {
            stage: "analysis_encode",
            code: format!("{e:?}"),
        })?;
    session.close(id)?;
    let reopened = session.open_bytes(&output).map_err(|e| Failure {
        stage: "analysis_reopen",
        code: format!("{e:?}"),
    })?;
    let s = session.document(reopened)?.snapshot()?;
    let (data, report) = layout(case, &s)?;
    totals(&s, report, total, b)?;
    let sheet = workbook::table(s.model(), data.table)?;
    check(
        sheet.filters().len() == 1
            && (1..4).all(|r| sheet.is_filtered_out(r) == (case.observe["hidden_row"] == r))
            && pivot::get(&s, report).map_err(fail)?.cache.value(0, 3)
                == Some(CalculatedValue::Number(measure))
            && sheet.formula(1, 3) == Some("=B2*C2"),
        STAGE,
        "reopen",
    )
}

#[test]
fn replays_the_analysis_fixture_and_detects_wrong_totals() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_organization")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["total"] = case.before["total"].clone();
    check(run(case).is_err(), STAGE, "reject_wrong_total")
}
