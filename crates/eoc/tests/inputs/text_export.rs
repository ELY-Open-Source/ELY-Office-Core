use super::*;

use eoc::delimited::{Dialect, Encoding};
use eoc::export::sheet::{
    FormulaOutput, Newline, PrefixPolicy, SheetError, TextOptions, TextReport, export_text,
};
use eoc::model::{
    CellAddress, CellRange, CellValue, FilterColumn, FilterCondition, PrintArea,
    WORKSHEET_COLUMNS as COLUMNS, WORKSHEET_ROWS as ROWS,
};
use eoc::table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    organize::apply_filter,
    workbook,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn exact(state: &Snapshot, options: &TextOptions, expected: &[u8]) -> TextReport {
    let id = state.model().order()[0];
    let output = export_text(state, id, options, expected.len(), &mut || false).unwrap();
    assert_eq!(output.bytes, expected);
    assert_eq!(output.report.version, state.version());
    assert_eq!(output.report.sheet, id);
    if !expected.is_empty() {
        assert!(matches!(
            export_text(state, id, options, expected.len() - 1, &mut || false),
            Err(SheetError::Limit)
        ));
    }
    output.report
}

#[test]
fn legacy_encodings_charge_the_final_bytes_of_delimiters_quotes_and_protected_fields() -> Result<()>
{
    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(id, 0, 1), CellValue::Text("形式".into()))?;
        edit::set_value(tx, at(id, 1, 1), CellValue::Text("=é'A".into()))?;
        edit::set_value(tx, at(id, 2, 1), CellValue::Text("Я".into()))
    })?;
    let mut options = TextOptions::new(
        Dialect {
            encoding: Encoding::Gb18030,
            delimiter: '，',
            ..Dialect::CSV
        },
        FormulaOutput::Values,
    );
    options.area = Some(PrintArea {
        rows: 0..1,
        columns: 0..4,
    });
    let report = exact(
        &state,
        &options,
        b"\xa3\xac\xd0\xce\xca\xbd\xa3\xac\xa3\xac\r\n",
    );
    assert_eq!((report.rows, report.columns), (1, 4));

    options.dialect = Dialect {
        encoding: Encoding::Latin1,
        delimiter: 'é',
        quote: Some('\''),
        ..Dialect::CSV
    };
    options.prefix = PrefixPolicy::Apostrophe;
    options.area = Some(PrintArea {
        rows: 1..2,
        columns: 0..4,
    });
    let report = exact(&state, &options, b"\xe9'''=\xe9''A'\xe9\xe9\r\n");
    assert_eq!(report.dangerous_fields, 1);
    options.area = Some(PrintArea {
        rows: 3..4,
        columns: 1..5,
    });
    exact(&state, &options, b"\xe9\xe9\xe9\r\n");

    options.dialect = Dialect {
        encoding: Encoding::Windows1251,
        ..Dialect::TSV
    };
    options.area = Some(PrintArea {
        rows: 2..3,
        columns: 0..3,
    });
    options.newline = Newline::Cr;
    exact(&state, &options, b"\t\xdf\t\r");
    options.dialect.encoding = Encoding::Latin1;
    assert!(matches!(
        export_text(&state, id, &options, 512, &mut || false),
        Err(SheetError::File(Error::Unrepresentable))
    ));
    Ok(())
}

#[test]
fn bom_is_charged_once_and_midstream_bom_characters_survive_chunk_boundaries() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Ods(OdfVersion::V1_4))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let a = "A".repeat(32_767);
    let b = "B".repeat(32_767);
    let last = "\u{feff}C\u{20000}";
    let state = doc.edit(blank.version(), |tx| {
        for (column, value) in [a.as_str(), b.as_str(), last].into_iter().enumerate() {
            edit::set_value(tx, at(id, 0, column as u32), CellValue::Text(value.into()))?;
        }
        Ok(())
    })?;
    let text = format!("{a},{b},{last}\r\n");
    for encoding in [Encoding::Utf8, Encoding::Utf16Le, Encoding::Utf16Be] {
        let mut options = TextOptions::new(
            Dialect {
                encoding,
                ..Dialect::CSV
            },
            FormulaOutput::Values,
        );
        for bom in [false, true] {
            options.bom = bom;
            let report = exact(&state, &options, &encoding.encode(&text, bom)?);
            assert_eq!(
                (report.rows, report.columns, report.dangerous_fields),
                (1, 3, 0)
            );
            let report = exact(&blank, &options, &encoding.encode("", bom)?);
            assert_eq!((report.rows, report.columns), (0, 0));
        }
    }
    Ok(())
}

#[test]
fn sparse_export_retains_blank_edges_without_counting_hidden_groups_or_filtered_fields()
-> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Transitional))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        workbook::add_sheet(tx, "EOC")?;
        for (row, key) in [(6, "EOC"), (7, "B"), (8, "A")] {
            edit::set_value(tx, at(id, row, 0), CellValue::Text(key.into()))?;
        }
        for (row, column) in [(3, 5), (4, 5), (5, 5), (7, 5), (6, 2), (6, 3), (6, 4)] {
            edit::set_value(tx, at(id, row, column), CellValue::Formula("=1+1".into()))?;
            edit::set_number_format(tx, at(id, row, column), Some("0.00".into()))?;
        }
        edit::set_value(tx, at(id, 6, 5), CellValue::Text("=1".into()))?;
        edit::set_number_format(tx, at(id, 6, 8), Some("0.00".into()))?;
        edit::set_value(tx, at(id, 8, 6), CellValue::Text("ABC".into()))?;
        edit::merge(
            tx,
            CellRange {
                table: id,
                first_row: 8,
                first_column: 6,
                row_count: 1,
                column_count: 2,
            },
        )?;
        edit::set_value(tx, at(id, 8, 8), CellValue::Number(-2.5))?;
        edit::set_number_format(tx, at(id, 8, 8), Some("0.00".into()))?;
        edit::set_value(tx, at(id, 9, 9), CellValue::Text("EOC".into()))?;
        edit::configure(tx, id, |g| {
            g.rows.set_hidden(3..5, true)?;
            g.rows.set_group(4..6, Some(true))?;
            g.columns.set_hidden(2..4, true)?;
            g.columns.set_group(3..5, Some(true))
        })
    })?;
    let filtered = apply_filter(
        doc,
        &state,
        CellRange {
            table: id,
            first_row: 6,
            first_column: 0,
            row_count: 3,
            column_count: 1,
        },
        vec![FilterColumn {
            column: 0,
            condition: FilterCondition::Values {
                items: vec!["A".into()],
                blank: false,
            },
        }],
    )?;
    assert!(workbook::table(filtered.model(), id)?.is_filtered_out(7));
    let mut options = TextOptions::new(Dialect::TSV, FormulaOutput::Formatted);
    options.prefix = PrefixPolicy::Apostrophe;
    options.area = Some(PrintArea {
        rows: 2..11,
        columns: 1..10,
    });
    let expected = concat!(
        "\t\t\t\t\t\r\n",
        "\t'=1\t\t\t\t\r\n",
        "\t\tABC\t\t-2.50\t\r\n",
        "\t\t\t\t\tEOC\r\n",
        "\t\t\t\t\t\r\n",
    );
    let report = exact(&filtered, &options, expected.as_bytes());
    assert_eq!(report.omitted_sheets, 1);
    assert_eq!((report.rows, report.columns), (5, 6));
    assert_eq!((report.hidden_rows, report.hidden_columns), (4, 3));
    assert_eq!(
        (
            report.formula_cells,
            report.styled_cells,
            report.merged_cells
        ),
        (0, 2, 1)
    );
    assert_eq!(report.dangerous_fields, 1);
    assert_eq!(doc.snapshot()?.version(), filtered.version());
    Ok(())
}

#[test]
fn a_partial_spill_merges_sparse_results_with_real_cells_once_in_row_order() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Text("@EOC".into()))?;
        edit::set_value(
            tx,
            at(id, 2, 1),
            CellValue::Formula("=SEQUENCE(2,3)".into()),
        )?;
        edit::set_number_format(tx, at(id, 2, 3), Some("0.00".into()))?;
        edit::set_number_format(tx, at(id, 3, 3), Some("0.00".into()))?;
        edit::set_value(tx, at(id, 2, 4), CellValue::Text("B".into()))?;
        edit::set_value(tx, at(id, 3, 5), CellValue::Text("A".into()))
    })?;
    let result = Calculator::default()
        .calculate(
            doc,
            state.version(),
            Command::Full,
            Context {
                now: 45_123.,
                seed: 1,
                cell_limit: 64,
            },
        )
        .unwrap();
    assert!(result.failures.is_empty());
    let ready = result.snapshot;
    assert!(ready.spill(at(id, 2, 1)).is_some());
    let mut options = TextOptions::new(Dialect::CSV, FormulaOutput::Values);
    options.area = Some(PrintArea {
        rows: 1..5,
        columns: 2..6,
    });
    options.newline = Newline::Lf;
    for (formulas, expected) in [
        (FormulaOutput::Values, ",,,\n2,3,B,\n5,6,,A\n,,,\n"),
        (FormulaOutput::Formatted, ",,,\n2,3.00,B,\n5,6.00,,A\n,,,\n"),
        (FormulaOutput::Source, ",,,\n,,B,\n,,,A\n,,,\n"),
    ] {
        options.formulas = formulas;
        let report = exact(&ready, &options, expected.as_bytes());
        assert_eq!(report.formulas, formulas);
        assert_eq!(
            (
                report.formula_cells,
                report.styled_cells,
                report.dangerous_fields
            ),
            (0, 2, 0)
        );
    }
    let stale = doc.edit(ready.version(), |tx| {
        edit::set_value(tx, at(id, 0, 0), CellValue::Number(2.))
    })?;
    options.formulas = FormulaOutput::Values;
    assert!(matches!(
        export_text(&stale, id, &options, 128, &mut || false),
        Err(SheetError::Model(ModelError::UnconfirmedCell(address))) if address == at(id, 2, 2)
    ));
    exact(&ready, &options, b",,,\n2,3,B,\n5,6,,A\n,,,\n");
    Ok(())
}

#[test]
fn automatic_bounds_skip_long_hidden_runs_through_the_last_worksheet_address() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Strict))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        edit::set_value(
            tx,
            at(id, ROWS - 1, COLUMNS - 1),
            CellValue::Text("EOC".into()),
        )?;
        edit::set_value(tx, at(id, 1, 0), CellValue::Text("@EOC".into()))?;
        edit::set_value(tx, at(id, 0, 1), CellValue::Formula("=1+1".into()))?;
        edit::configure(tx, id, |grid| {
            grid.rows.set_hidden(1..ROWS - 2, true)?;
            grid.columns.set_group(1..COLUMNS - 2, Some(true))
        })
    })?;
    let mut options = TextOptions::new(Dialect::CSV, FormulaOutput::Values);
    options.newline = Newline::Lf;
    let report = exact(&state, &options, b",,\n,,\n,,EOC\n");
    assert_eq!((report.rows, report.columns), (3, 3));
    assert_eq!(
        (report.hidden_rows, report.hidden_columns),
        (ROWS - 3, COLUMNS - 3)
    );
    assert_eq!((report.formula_cells, report.dangerous_fields), (0, 0));
    Ok(())
}

#[test]
fn wide_sparse_rows_preserve_all_separators_and_cancel_during_output() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(Xlsx(Transitional))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let state = doc.edit(blank.version(), |tx| {
        edit::set_value(tx, at(id, 255, COLUMNS - 1), CellValue::Text("EOC".into()))
    })?;
    let mut options = TextOptions::new(Dialect::TSV, FormulaOutput::Values);
    options.newline = Newline::Lf;
    let limit = 256 * COLUMNS as usize + 3;
    let mut calls = 0;
    assert!(matches!(
        export_text(&state, id, &options, limit, &mut || {
            calls += 1;
            calls == 32
        }),
        Err(SheetError::Cancelled)
    ));
    assert_eq!(calls, 32);
    assert_eq!(doc.snapshot()?.version(), state.version());
    let output = export_text(&state, id, &options, limit, &mut || false).unwrap();
    assert_eq!(output.bytes.len(), limit);
    assert_eq!((output.report.rows, output.report.columns), (256, COLUMNS));
    let empty = "\t".repeat(COLUMNS as usize - 1);
    let mut lines = std::str::from_utf8(&output.bytes).unwrap().lines();
    for _ in 0..255 {
        assert_eq!(lines.next(), Some(empty.as_str()));
    }
    assert_eq!(lines.next().unwrap(), format!("{empty}EOC"));
    assert_eq!(lines.next(), None);
    assert!(output.bytes.ends_with(b"EOC\n"));
    Ok(())
}
