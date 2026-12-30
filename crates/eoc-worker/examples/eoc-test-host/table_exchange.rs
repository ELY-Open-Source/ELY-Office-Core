use super::{Case, Failure, Outcome, check, invalid};
use eoc::delimited::{Dialect, Options, RecordEnding};
use eoc::export::sheet::{
    FormulaOutput, PrefixPolicy, SheetError, SheetOutput, TextOptions, export_text,
};
use eoc::model::{CellAddress, CellValue, SheetPrintSettings};
use eoc::table::{
    eval::Context,
    format::{DateSystem, Locale},
    print, workbook,
};
use eoc::{MergeData, Session};

const STAGE: &str = "table_exchange";

fn fail(e: impl std::fmt::Debug) -> Failure {
    Failure {
        stage: STAGE,
        code: format!("{e:?}"),
    }
}

pub(super) fn run(case: &Case) -> Outcome {
    let mut session = Session::default();
    let data = case.before["csv"].as_str().ok_or_else(invalid)?.as_bytes();
    let dialect = Dialect::detect(data, eoc::ImportFormat::Csv).map_err(fail)?;
    check(
        case.input["delimiter"] == dialect.delimiter as u32,
        STAGE,
        "delimiter",
    )?;
    let preview = Options::new(dialect).preview(data).map_err(fail)?;
    let source = preview.table().clone();
    let docid = session.import_delimited(preview).map_err(fail)?;
    let doc = session.document(docid)?;
    let snapshot = doc.snapshot()?;
    let id = snapshot
        .model()
        .sheet_by_name(case.before["sheet"].as_str().ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    check(
        workbook::table(snapshot.model(), id)? == &source
            && source.value(1, 2) == CellValue::Number(7.)
            && source.value(2, 1) == CellValue::Text("=1+2".into()),
        STAGE,
        "preview",
    )?;
    let index = |key: &str| {
        case.input[key]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(invalid)
    };
    let settings = SheetPrintSettings {
        row_breaks: vec![index("break")?],
        repeat_rows: Some(0..index("repeat")?),
        ..Default::default()
    };
    let state = doc.edit(snapshot.version(), |tx| {
        print::set_settings(tx, id, settings)
    })?;
    let ctx = Context {
        now: 0.,
        seed: 0,
        cell_limit: 128,
    };
    let output = SheetOutput::new(
        &state,
        id,
        Locale::EnUs,
        DateSystem::Excel1900,
        &ctx,
        8,
        &mut || false,
    )
    .map_err(fail)?;
    check(
        case.observe["pages"] == output.preview().len()
            && output.preview().get(1).is_some_and(|p| {
                p.cells.iter().any(|c| c.address.row == 0)
                    && p.cells.iter().all(|c| c.address.row != 1)
            }),
        STAGE,
        "repeat",
    )?;
    let mut options = TextOptions::new(Dialect::TSV, FormulaOutput::Values);
    let at = CellAddress {
        table: id,
        row: 2,
        column: 1,
    };
    check(
        case.failure["reject"] == "Prefix"
            && matches!(
                export_text(&state,id,&options,4096,&mut||false),Err(SheetError::Prefix(found)) if at==found
            ),
        STAGE,
        "reject",
    )?;
    options.prefix = PrefixPolicy::Apostrophe;
    let result = export_text(&state, id, &options, 4096, &mut || false).map_err(fail)?;
    let expected = case.observe["tsv"].as_str().ok_or_else(invalid)?;
    check(
        case.input["separator"] == options.dialect.delimiter as u32
            && result.bytes == expected.as_bytes()
            && result.report.dangerous_fields == 1
            && result.report.version == state.version(),
        STAGE,
        "export",
    )?;
    let records =
        MergeData::delimited(&result.bytes, options.dialect, RecordEnding::CrLf).map_err(fail)?;
    check(
        case.observe["records"] == records.record_count()
            && records.value(1, 0).map_err(fail)? == "00123"
            && records.value(2, 0).map_err(fail)? == "123456789012345678"
            && case.failure["keep"] == "snapshot"
            && doc.snapshot()?.version() == state.version(),
        STAGE,
        "records",
    )
}

#[test]
fn replay_checks_encoded_bytes_after_preview_and_print() -> Outcome {
    let mut cases = super::catalog(super::ACTIVE, &[]).ok_or_else(invalid)?;
    let case = cases
        .iter_mut()
        .find(|c| c.id == "sdk.table_exchange")
        .ok_or_else(invalid)?;
    run(case)?;
    case.observe["tsv"] = "".into();
    check(run(case).is_err(), STAGE, "mismatch")
}
