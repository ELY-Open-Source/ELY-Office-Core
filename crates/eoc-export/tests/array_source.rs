use eoc_export::{
    PageSelection,
    sheet::{FormulaOutput, PrefixPolicy, SheetError, SheetOutput, TextOptions, export_text},
};
use eoc_io::delimited::Dialect;
use eoc_model::{
    CalculatedValue::Number, CellAddress, CellRange, CellValue, Document, FormulaKind,
    FormulaRegion, Model, ModelError, Object, ObjectId, PrintArea, SheetPrintSettings, Snapshot,
    Table, Worksheet,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    format::Locale,
    workbook::{self, last_value},
};

const CONTEXT: Context = Context {
    now: 45_000.25,
    seed: 17,
    cell_limit: 64,
};
const FORMULA: &str = "=SEQUENCE(1,2,8)";

fn cell(table: ObjectId, column: u32) -> CellAddress {
    CellAddress {
        table,
        row: 1,
        column,
    }
}

fn area(column: u32) -> PrintArea {
    PrintArea {
        rows: 1..2,
        columns: column..column + 1,
    }
}

fn setup(cached: bool, printed: u32) -> (Document, ObjectId) {
    let mut data = Table::new(4, 4).unwrap();
    data.set_value(1, 1, CellValue::Formula(FORMULA.into()))
        .unwrap();
    data.set_value(1, 3, CellValue::Number(7.0)).unwrap();
    data.set_formula_regions(vec![FormulaRegion {
        rows: 1..2,
        columns: 1..3,
        kind: FormulaKind::Array,
    }])
    .unwrap();
    data.grid_mut()
        .set_number_format(1..2, 2..3, Some("0.00"))
        .unwrap();
    assert!(data.cell(1, 2).is_none());
    data.set_print_settings(SheetPrintSettings {
        areas: vec![area(printed)],
        ..SheetPrintSettings::default()
    })
    .unwrap();
    let mut model = Model::default();
    let id = model.insert(Object::Table(data)).unwrap();
    model
        .set_sheet(
            id,
            Worksheet {
                name: "Sheet1".into(),
                visibility: Default::default(),
                protection: Default::default(),
            },
        )
        .unwrap();
    if cached {
        for (column, value) in [(1, 98.0), (2, 99.0)] {
            model
                .record_formula_cache(
                    CellRange {
                        table: id,
                        first_row: 1,
                        first_column: column,
                        row_count: 1,
                        column_count: 1,
                    },
                    Some(Number(value)),
                )
                .unwrap();
        }
    }
    (Document::new(model).unwrap(), id)
}

fn options(column: u32, mode: FormulaOutput) -> TextOptions {
    let mut options = TextOptions::new(Dialect::TSV, mode);
    options.area = Some(area(column));
    options
}

fn print(snapshot: &Snapshot, id: ObjectId) -> Result<SheetOutput, SheetError> {
    SheetOutput::new(snapshot, id, Locale::EnUs, &CONTEXT, 1, &mut || false)
}

fn printed(snapshot: &Snapshot, at: CellAddress, expected: &str) {
    let output = print(snapshot, at.table).unwrap();
    let pages = output.select(&PageSelection::default()).unwrap();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0], &output.preview()[0]);
    assert_eq!(pages[0].page.rows, 1..2);
    assert_eq!(pages[0].page.columns, at.column..at.column + 1);
    assert_eq!(pages[0].cells.len(), 1);
    assert_eq!(pages[0].cells[0].address, at);
    assert_eq!(pages[0].cells[0].value.text, expected);
}

fn rejected(snapshot: &Snapshot, member: CellAddress) {
    for mode in [FormulaOutput::Values, FormulaOutput::Formatted] {
        let options = options(member.column, mode);
        assert!(matches!(
            export_text(snapshot, member.table, &options, 256, &mut || false),
            Err(SheetError::Model(ModelError::UnconfirmedCell(at))) if at == member
        ));
    }
    // A page shows the last value instead, or nothing, and names the cell.
    let waiting = print(snapshot, member.table).unwrap().waiting();
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        (waiting[0].range.first_row, waiting[0].range.first_column),
        (member.row, member.column)
    );
    assert_eq!(
        waiting[0].last_value,
        last_value(snapshot, member).is_some()
    );
}

#[test]
fn a_local_area_containing_only_an_array_follower_reads_the_confirmed_result() {
    for cached in [false, true] {
        let (doc, id) = setup(cached, 2);
        let member = cell(id, 2);
        let source = doc.snapshot().unwrap();
        assert_eq!(
            source.model().formula_cache(member),
            cached.then_some(&Number(99.0))
        );
        rejected(&source, member);
        assert_eq!(doc.snapshot().unwrap().version(), source.version());
        assert!(!doc.needs_write(&source).unwrap());
        let report = Calculator::default()
            .calculate(&doc, source.version(), Command::Full, CONTEXT)
            .unwrap();
        assert!(report.failures.is_empty());
        let ready = report.snapshot;
        assert_eq!(ready.confirmed_result(member), Some(&Number(9.0)));
        for (mode, expected) in [
            (FormulaOutput::Values, "9\r\n"),
            (FormulaOutput::Formatted, "9.00\r\n"),
        ] {
            let result = export_text(&ready, id, &options(2, mode), 256, &mut || false).unwrap();
            assert_eq!(result.bytes, expected.as_bytes());
            assert_eq!(result.report.version, ready.version());
            assert_eq!((result.report.rows, result.report.columns), (1, 1));
            assert_eq!(result.report.formula_cells, 0);
        }
        printed(&ready, member, "9.00");
        let mut ticket = doc.begin_calculation(ready.version()).unwrap();
        ticket.mark_pending([cell(id, 1)]).unwrap();
        let stale = doc.publish_calculation(ticket, []).unwrap();
        assert_eq!(stale.result(member), Some(&Number(9.0)));
        rejected(&stale, member);
        rejected(&source, member);
        printed(&ready, member, "9.00");
        assert_eq!(doc.snapshot().unwrap().version(), stale.version());
    }
}

#[test]
fn source_mode_and_an_unrelated_output_area_do_not_consume_the_array_cache() {
    for cached in [false, true] {
        let (doc, id) = setup(cached, 3);
        let source = doc.snapshot().unwrap();
        let mut formula = options(2, FormulaOutput::Source);
        let one = export_text(&source, id, &formula, 256, &mut || false).unwrap();
        assert_eq!(one.bytes, b"\r\n");
        assert_eq!(one.report.formula_cells, 0);
        formula.prefix = PrefixPolicy::Preserve;
        formula.area = Some(PrintArea {
            rows: 1..2,
            columns: 1..3,
        });
        let both = export_text(&source, id, &formula, 256, &mut || false).unwrap();
        assert_eq!(both.bytes, b"=SEQUENCE(1,2,8)\t\r\n");
        assert_eq!(both.report.formula_cells, 1);
        assert_eq!(both.report.dangerous_fields, 1);
        for mode in [FormulaOutput::Values, FormulaOutput::Formatted] {
            let result = export_text(&source, id, &options(3, mode), 256, &mut || false).unwrap();
            assert_eq!(result.bytes, b"7\r\n");
        }
        printed(&source, cell(id, 3), "7");
        assert_eq!(doc.snapshot().unwrap().version(), source.version());
        assert!(!doc.needs_write(&source).unwrap());

        // A protected sheet writes the result of a hidden formula, or refuses without one.
        let hidden = doc
            .edit(source.version(), |tx| {
                edit::configure(tx, id, |grid| grid.set_concealed(1..2, 1..3, true))?;
                workbook::protect_sheet(tx, id, true)
            })
            .unwrap();
        assert!(export_text(&hidden, id, &formula, 256, &mut || false).is_err());
        let known = Calculator::default()
            .calculate(&doc, hidden.version(), Command::Full, CONTEXT)
            .unwrap()
            .snapshot;
        let output = export_text(&known, id, &formula, 256, &mut || false).unwrap();
        assert_eq!(output.bytes, b"8\t\r\n");
    }
}
