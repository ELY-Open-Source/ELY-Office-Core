use eoc_export::{
    PageSelection,
    sheet::{FormulaOutput, SheetError, SheetOutput, TextOptions, export_text},
};
use eoc_io::delimited::Dialect;
use eoc_model::{
    CalculatedValue::Number, CellAddress, CellRange, CellValue, Document, ModelError, ObjectId,
    PrintArea, Snapshot,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::Context,
    format::Locale,
    workbook::new_workbook,
};

const CONTEXT: Context = Context {
    now: 45_000.25,
    seed: 23,
    cell_limit: 256,
};
const OLD: &[u8] = b"2\t20\t\r\n\t21\t22\r\n\t\t23\r\n";
const UPDATED: &[u8] = b"4\t40\t\r\n\t41\t42\r\n\t\t43\r\n\t\t44\r\n\t\t45\r\n";

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document, engine: &mut Calculator, command: Command) -> Snapshot {
    let current = doc.snapshot().unwrap();
    let report = engine
        .calculate(doc, current.version(), command, CONTEXT)
        .unwrap();
    assert!(report.failures.is_empty());
    assert!(report.cycles.is_empty());
    report.snapshot
}

fn setup(engine: &mut Calculator) -> (Document, ObjectId, Snapshot) {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let id = base.model().order()[0];
    doc.edit(base.version(), |tx| {
        set_value(tx, cell(id, 0, 0), CellValue::Number(2.0))?;
        for (row, formula) in [(0, "=A1*10"), (1, "=B1+1")] {
            let at = cell(id, row, 1);
            set_value(tx, at, CellValue::Formula(formula.into()))?;
            set_number_format(tx, at, Some("0.00".into()))?;
        }
        set_value(
            tx,
            cell(id, 1, 2),
            CellValue::Formula("=SEQUENCE(A1,1,B2+1)".into()),
        )
    })
    .unwrap();
    let old = calculate(&doc, engine, Command::Full);
    doc.mark_saved(&old).unwrap();
    (doc, id, old)
}

fn change(doc: &Document, id: ObjectId, old: &Snapshot) -> Snapshot {
    doc.edit(old.version(), |tx| {
        set_value(tx, cell(id, 0, 0), CellValue::Number(4.0))
    })
    .unwrap()
}

fn area() -> TextOptions {
    let mut options = TextOptions::new(Dialect::TSV, FormulaOutput::Values);
    options.area = Some(PrintArea {
        rows: 0..3,
        columns: 0..3,
    });
    options
}

fn check_output(snapshot: &Snapshot, id: ObjectId, raw: &[u8], formatted: &[u8], values: &[&str]) {
    for (mode, expected) in [
        (FormulaOutput::Values, raw),
        (FormulaOutput::Formatted, formatted),
    ] {
        let options = TextOptions::new(Dialect::TSV, mode);
        let result = export_text(snapshot, id, &options, 4096, &mut || false).unwrap();
        assert_eq!(result.bytes, expected);
        assert_eq!(result.report.version, snapshot.version());
        assert_eq!(result.report.sheet, id);
        assert_eq!(result.report.formulas, mode);
        assert_eq!(result.report.formula_cells, 3);
        assert_eq!(result.report.styled_cells, 2);
        assert_eq!(result.report.rows as usize, values.len() - 2);
        assert_eq!(result.report.columns, 3);
    }
    let output = SheetOutput::new(snapshot, id, Locale::EnUs, &CONTEXT, 1, &mut || false).unwrap();
    assert_eq!(output.snapshot().version(), snapshot.version());
    let selected = output.select(&PageSelection::default()).unwrap();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0], &output.preview()[0]);
    let cells = &selected[0].cells;
    assert!(
        cells
            .iter()
            .map(|cell| cell.value.text.as_str())
            .eq(values.iter().copied())
    );
    assert_eq!(
        cells.last().unwrap().address,
        cell(id, values.len() as u32 - 3, 2)
    );
}

fn check_old(snapshot: &Snapshot, id: ObjectId) {
    check_output(
        snapshot,
        id,
        OLD,
        b"2\t20.00\t\r\n\t21.00\t22\r\n\t\t23\r\n",
        &["2", "20.00", "21.00", "22", "23"],
    );
}

fn check_updated(snapshot: &Snapshot, id: ObjectId) {
    check_output(
        snapshot,
        id,
        UPDATED,
        b"4\t40.00\t\r\n\t41.00\t42\r\n\t\t43\r\n\t\t44\r\n\t\t45\r\n",
        &["4", "40.00", "41.00", "42", "43", "44", "45"],
    );
}

fn check_unconfirmed(snapshot: &Snapshot, expected: CellAddress) {
    let id = expected.table;
    for mode in [FormulaOutput::Values, FormulaOutput::Formatted] {
        let options = TextOptions::new(Dialect::TSV, mode);
        assert!(matches!(
            export_text(snapshot, id, &options, 4096, &mut || false),
            Err(SheetError::Model(ModelError::UnconfirmedCell(at))) if at == expected
        ));
    }
    // A page shows the last values instead and names the cells.
    let output = SheetOutput::new(snapshot, id, Locale::EnUs, &CONTEXT, 1, &mut || false).unwrap();
    assert!(output.waiting().iter().any(|cells| {
        let rows = cells.range.first_row..cells.range.first_row + cells.range.row_count;
        cells.last_value
            && cells.range.first_column == expected.column
            && rows.contains(&expected.row)
    }));
}

#[test]
fn completing_a_partial_round_mid_export_does_not_supply_its_missing_second_row() {
    let mut engine = Calculator::default();
    let (doc, id, old) = setup(&mut engine);
    check_old(&old, id);
    let changed = change(&doc, id, &old);
    check_unconfirmed(&changed, cell(id, 0, 1));

    let first = CellRange {
        table: id,
        first_row: 0,
        first_column: 1,
        row_count: 1,
        column_count: 1,
    };
    let partial = calculate(&doc, &mut engine, Command::Range(first));
    let second = cell(id, 1, 1);
    let tail = cell(id, 2, 2);
    assert_eq!(
        partial.confirmed_result(cell(id, 0, 1)),
        Some(&Number(40.0))
    );
    assert_eq!(partial.result(second), Some(&Number(21.0)));
    assert_eq!(partial.result(tail), Some(&Number(23.0)));
    check_unconfirmed(&partial, second);
    let mut last = area();
    last.area = Some(PrintArea {
        rows: 2..3,
        columns: 2..3,
    });
    assert!(matches!(
        export_text(&partial, id, &last, 4096, &mut || false),
        Err(SheetError::Model(ModelError::UnconfirmedCell(at))) if at == tail
    ));

    let mut current = None;
    let mut checks = 0;
    let result = export_text(&partial, id, &area(), 4096, &mut || {
        checks += 1;
        // An explicit range checks once on entry and once before each row.
        if checks == 3 {
            current = Some(calculate(&doc, &mut engine, Command::Full));
        }
        false
    });
    assert!(matches!(
        result,
        Err(SheetError::Model(ModelError::UnconfirmedCell(at))) if at == second
    ));
    let current = current.unwrap();
    check_updated(&current, id);
    check_unconfirmed(&partial, second);
    check_old(&old, id);
    assert_eq!(doc.snapshot().unwrap().version(), current.version());
    assert!(doc.needs_write(&current).unwrap());
}

#[test]
fn exports_keep_their_starting_snapshot_across_publication_and_cancellation() {
    let mut engine = Calculator::default();
    let (doc, id, old) = setup(&mut engine);
    let mut checks = 0;
    let mut newer = None;
    let completed = export_text(&old, id, &area(), 4096, &mut || {
        checks += 1;
        if checks == 3 {
            change(&doc, id, &old);
            newer = Some(calculate(&doc, &mut engine, Command::Full));
        }
        false
    })
    .unwrap();
    let newer = newer.unwrap();
    assert_eq!(completed.report.version, old.version());
    assert_eq!(completed.bytes, OLD);
    assert_ne!(old.version(), newer.version());

    checks = 0;
    let cancelled = export_text(&newer, id, &area(), 4096, &mut || {
        checks += 1;
        checks == 3
    });
    assert!(matches!(cancelled, Err(SheetError::Cancelled)));
    checks = 0;
    let cancelled = SheetOutput::new(&newer, id, Locale::EnUs, &CONTEXT, 1, &mut || {
        checks += 1;
        checks == 5
    });
    assert!(matches!(cancelled, Err(SheetError::Cancelled)));
    assert_eq!(doc.snapshot().unwrap().version(), newer.version());
    assert!(doc.is_modified().unwrap());
    assert!(doc.can_undo(newer.version()).unwrap());
    assert!(!doc.can_redo(newer.version()).unwrap());
    check_updated(&newer, id);
    check_old(&old, id);
}
