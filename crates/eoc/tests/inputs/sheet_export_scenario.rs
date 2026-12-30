use super::*;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::num::NonZeroU64;
use std::path::Path;

use eoc::delimited::Dialect;
use eoc::export::sheet::{FormulaOutput, SheetError, TextOptions, export_text};
use eoc::model::{CalculatedValue, CellAddress, CellRange, CellValue, Document, PrintPaper};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    pivot, workbook,
};
use eoc::{Layout, SavePlan};

fn confirmed(
    doc: &Document,
    dirty: &Snapshot,
    data: ObjectId,
    sheet: ObjectId,
) -> Result<Snapshot> {
    let anchor = CellAddress {
        table: sheet,
        row: 0,
        column: 0,
    };
    let source = CellRange {
        table: data,
        first_row: 0,
        first_column: 0,
        row_count: 4,
        column_count: 4,
    };
    assert_eq!(pivot::get(dirty, anchor).unwrap().layout.source, source);
    let calculation = Calculator::default()
        .calculate(
            doc,
            dirty.version(),
            Command::Range(source),
            Context {
                now: 0.,
                seed: 21,
                cell_limit: 4096,
            },
        )
        .unwrap();
    assert!(calculation.failures.is_empty() && calculation.cycles.is_empty());
    let state = calculation.snapshot;
    let table = workbook::table(state.model(), data)?;
    let mut totals = BTreeMap::new();
    for row in 1..4 {
        let (CellValue::Text(group), CellValue::Number(quantity), CellValue::Number(price)) = (
            table.value(row, 0),
            table.value(row, 1),
            table.value(row, 2),
        ) else {
            return Err(Error::InvalidPackage);
        };
        let amount = CellAddress {
            table: data,
            row,
            column: 3,
        };
        assert!(calculation.evaluated.contains(&amount));
        assert_eq!(
            state.confirmed_result(amount),
            Some(&CalculatedValue::Number(quantity * price))
        );
        *totals.entry(group).or_insert(0.) += quantity * price;
    }
    assert_eq!(
        totals,
        BTreeMap::from([("A".into(), 33_000.), ("B".into(), 12_000.)])
    );
    assert_eq!(
        pivot::status(&state, anchor).unwrap(),
        pivot::Status::Current
    );
    Ok(state)
}

#[test]
fn exporting_the_selected_pivot_or_cancelling_at_the_last_check_keeps_the_dirty_workbook()
-> Result<()> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/analysis.xlsx");
    let bytes = fs::read(&path)?;
    let owner = File::open(&path)?;
    let modified = owner.metadata()?.modified()?;
    let mut session = Session::default();
    let id = session.open(Source {
        file: &owner,
        credential: None,
    })?;
    assert_eq!(session.input(id)?, Input::Document(Xlsx(Transitional)));
    let doc = session.document(id)?;
    let original = doc.snapshot()?;
    let tabs = original.model().order();
    assert_eq!(tabs.len(), 3);
    for (&sheet, name) in tabs.iter().zip(["Data", "Summary", "Pivot"]) {
        assert_eq!(original.model().sheet_by_name(name), Some(sheet));
    }
    let mut view = session.attach_view(
        id,
        Layout {
            content_width_emu: NonZeroU64::new(PrintPaper::A4.width).unwrap(),
            content_height_emu: NonZeroU64::new(PrintPaper::A4.height).unwrap(),
        },
    )?;
    session.select(&mut view, Some(tabs[0]))?;
    assert_eq!(view.selection(), Some(tabs[0]));

    // Restore the on-disk content at revision two before editing outside the pivot source.
    let extra = CellAddress {
        table: tabs[0],
        row: 0,
        column: 4,
    };
    let first = doc.edit(original.version(), |tx| {
        edit::set_value(tx, extra, CellValue::Number(17.))
    })?;
    let restored = doc.undo(first.version())?;
    assert_eq!(restored.version().revision, 2);
    assert!(!doc.is_modified()?);
    doc.mark_saved(&restored)?;
    assert_eq!(
        session.prepare_save(&restored, SaveTarget::Original)?,
        SavePlan::Unchanged
    );
    let dirty = doc.edit(restored.version(), |tx| {
        edit::set_value(tx, extra, CellValue::Number(29.))
    })?;
    let ready = confirmed(doc, &dirty, tabs[0], tabs[2])?;
    assert_eq!(ready.version().revision, 3);
    session.select(&mut view, Some(tabs[2]))?;
    let selected = view.selection().ok_or(Error::InvalidRange)?;
    assert_eq!(selected, tabs[2]);
    let check_owner = || -> Result<()> {
        assert_eq!(view.document(), id);
        assert_eq!(view.selection(), Some(selected));
        assert!(std::ptr::eq(session.source(id)?.unwrap().file, &owner));
        assert_eq!(doc.snapshot()?.version(), ready.version());
        assert_eq!(doc.saved_revision()?, 2);
        assert!(doc.is_modified()? && doc.needs_write(&ready)?);
        assert!(doc.can_undo(ready.version())? && !doc.can_redo(ready.version())?);
        assert_eq!(fs::metadata(&path)?.modified()?, modified);
        assert_eq!(fs::read(&path)?, bytes);
        Ok(())
    };
    check_owner()?;
    let options = TextOptions::new(Dialect::TSV, FormulaOutput::Values);
    assert_eq!(u32::from(options.dialect.delimiter), 9);
    let mut checks = 0;
    let output = export_text(&ready, selected, &options, 4096, &mut || {
        checks += 1;
        false
    })
    .unwrap();
    let report = output.report;
    assert_eq!((report.sheet, report.name.as_str()), (selected, "Pivot"));
    assert_eq!(report.version, ready.version());
    assert_eq!(report.formulas, FormulaOutput::Values);
    assert_eq!(report.omitted_sheets, 2);
    assert_eq!(
        (report.rows, report.columns, report.formula_cells),
        (3, 2, 0)
    );
    assert_eq!(
        output.bytes,
        "分组\t合计金额（分）\r\nA\t33000\r\nB\t12000\r\n".as_bytes()
    );
    check_owner()?;

    // The last cancellation check occurs after encoding and before returning any bytes.
    assert!(checks > 1);
    let mut visited = 0;
    let cancelled = export_text(&ready, selected, &options, 4096, &mut || {
        visited += 1;
        visited == checks
    });
    assert!(matches!(cancelled, Err(SheetError::Cancelled)));
    assert_eq!(visited, checks);
    check_owner()?;
    let undone = doc.undo(ready.version())?;
    assert_eq!(
        workbook::table(undone.model(), tabs[0])?.value(0, 4),
        CellValue::Blank
    );
    assert!(!doc.is_modified()?);
    assert_eq!(doc.saved_revision()?, 2);
    Ok(())
}
