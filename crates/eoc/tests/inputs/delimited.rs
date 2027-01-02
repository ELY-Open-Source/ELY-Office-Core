use super::*;
use eoc::delimited::{ColumnType as Kind, Dialect, Encoding, Options, RecordEnding};
use eoc::export::sheet::{
    FormulaOutput, Newline, PrefixPolicy, SheetError, TextOptions, export_text,
};
use eoc::{ImportFormat, MergeData, probe};
use eoc_model::{CellAddress, CellValue as V, PrintArea};
use eoc_table::{
    calculation::{Calculator, Command},
    edit,
    eval::Context,
    format::{DateSystem, Locale},
    workbook,
};

fn imported(source: &[u8], options: &Options) -> Result<Snapshot> {
    let preview = options.preview(source)?;
    let expected = preview.table().clone();
    let mut session = Session::default();
    let id = session.import_delimited(preview)?;
    assert!(session.source(id)?.is_none());
    assert_eq!(session.input(id)?, Input::Import(options.dialect.format));
    let snapshot = session.document(id)?.snapshot()?;
    let sheet = snapshot.model().order()[0];
    assert_eq!(*workbook::table(snapshot.model(), sheet)?, expected);
    assert_eq!(
        session.encode(&snapshot, SaveTarget::Original),
        Err(Error::NeedsNewFile)
    );
    Ok(snapshot)
}

/// The answers of Excel 16.0.20625 for the same fields of a CSV and of tab-separated text.
#[test]
fn logical_words_become_logical_values_as_in_excel() -> Result<()> {
    let logical = [
        ("TRUE", true),
        ("FALSE", false),
        ("true", true),
        ("False", false),
        ("tRuE", true),
        ("\"TRUE\"", true),
        ("\"FALSE\"", false),
    ];
    let text = [
        " TRUE",
        "TRUE ",
        "'TRUE",
        "T",
        "F",
        "YES",
        "NO",
        "WAHR",
        "VRAI",
        "TRUE.",
        "TRUE FALSE",
        "\u{ff34}\u{ff32}\u{ff35}\u{ff25}",
    ];
    for dialect in [Dialect::CSV, Dialect::TSV] {
        let fields = logical.iter().map(|(field, _)| *field).chain(text);
        let source: String = fields.map(|field| format!("{field}\r\n")).collect();
        let snapshot = imported(source.as_bytes(), &Options::new(dialect))?;
        let id = snapshot.model().order()[0];
        let table = workbook::table(snapshot.model(), id)?;
        for (row, (field, value)) in (0..).zip(logical) {
            assert_eq!(table.value(row, 0), V::Boolean(value), "{field}");
            let word = if value { "TRUE" } else { "FALSE" };
            assert_eq!(table.cell(row, 0).unwrap().text, word, "{field}");
        }
        for (row, field) in (logical.len() as u32..).zip(text) {
            assert_eq!(table.value(row, 0), V::Text(field.into()));
        }
    }
    let mut options = Options::new(Dialect::CSV);
    options.columns = vec![Kind::Text];
    let snapshot = imported(b"true\r\n", &options)?;
    let table = workbook::table(snapshot.model(), snapshot.model().order()[0])?;
    assert_eq!(table.value(0, 0), V::Text("true".into()));
    Ok(())
}

#[test]
fn split_records_prompt_for_an_explicit_table_without_guessing_plain_text() -> Result<()> {
    let csv = b"\"A,B,C\";D\r\n1;2";
    assert_eq!(probe(csv, None)?.input, Input::Import(ImportFormat::Txt));
    let found = probe(csv, Some(".CsV"))?;
    assert_eq!(found.input, Input::Import(ImportFormat::Csv));
    assert!(!found.extension_conflict);
    assert_eq!(found.content_type, "text/csv");
    assert_eq!(found.input.app(), Table);
    assert_eq!(found.input.extension(), "csv");
    let dialect = Dialect::detect(csv, ImportFormat::Csv)?;
    assert_eq!(dialect.delimiter, ';');
    let snap = imported(csv, &Options::new(dialect))?;
    let t = workbook::table(snap.model(), snap.model().order()[0])?;
    assert_eq!(t.value(0, 0), V::Text("A,B,C".into()));
    assert_eq!(t.value(1, 1), V::Number(2.0));
    let tsv = Encoding::Utf16Be.encode("A\tB\r\n1\t2", true)?;
    let found = probe(&tsv, Some("tsv"))?;
    assert_eq!(found.input, Input::Import(ImportFormat::Tsv));
    assert_eq!(found.content_type, "text/tab-separated-values");
    let dialect = Dialect::detect(&tsv, ImportFormat::Tsv)?;
    assert_eq!(dialect.encoding, Encoding::Utf16Be);
    assert_eq!(dialect.delimiter, '\t');
    imported(&tsv, &Options::new(dialect))?;
    Ok(())
}

#[test]
fn every_column_is_scanned_before_typed_preview_even_beyond_the_first_eight() -> Result<()> {
    let csv = "A,B,C,D,E,F\r\n".to_owned()
        + &"1,2,3,4.5,5,6\n".repeat(12)
        + "00123,1234567890123456,+123,42,-1234567890123456789,=1+2";
    let opts = Options::new(Dialect::CSV);
    let preview = opts.preview(csv.as_bytes())?;
    assert_eq!(preview.dimensions(), (14, 6));
    assert_eq!(
        preview.columns(),
        [
            Kind::Text,
            Kind::Text,
            Kind::Text,
            Kind::Standard,
            Kind::Text,
            Kind::Standard
        ]
    );
    let t = preview.table();
    assert_eq!(t.value(1, 0), V::Text("1".into()));
    assert_eq!(t.value(13, 1), V::Text("1234567890123456".into()));
    assert_eq!(t.value(13, 2), V::Text("+123".into()));
    assert_eq!(t.value(13, 3), V::Number(42.));
    assert_eq!(t.value(13, 5), V::Text("=1+2".into()));
    let mut session = Session::default();
    let id = session.import_delimited(preview)?;
    let snap = session.document(id)?.snapshot()?;
    let table = workbook::table(snap.model(), snap.model().order()[0])?;
    for target in formats().filter(|f| f.app() == Table) {
        let bytes = session.plan_conversion(&snap, target)?.encode_confirmed()?;
        let (opened, document) = Package::open(&bytes)?;
        assert_eq!(opened.input(), Input::Document(target));
        let real = document.snapshot()?;
        let other = workbook::table(real.model(), real.model().order()[0])?;
        for r in 0..14 {
            for c in 0..6 {
                assert_eq!(table.value(r, c), other.value(r, c), "{target:?} {r},{c}");
            }
        }
    }
    Ok(())
}

#[test]
fn explicit_types_skip_columns_validate_calendar_and_retain_local_numbers() -> Result<()> {
    let data =
        "A|B|C|D|E|F|G|H\r'1.234,50'|0|002|29.02.2024|02/29/2024|2024-02-29|12,5%|'EOC''EOC'";
    let mut opts = Options::new(Dialect {
        delimiter: '|',
        quote: Some('\''),
        ..Dialect::CSV
    });
    opts.locale = Locale::DeDe;
    opts.ending = RecordEnding::Cr;
    opts.header = true;
    opts.columns = vec![
        Kind::Number,
        Kind::Skip,
        Kind::Text,
        Kind::DateDmy,
        Kind::DateMdy,
        Kind::DateYmd,
        Kind::Standard,
        Kind::Auto,
    ];
    let view = opts.preview(data.as_bytes())?;
    let t = view.table();
    assert_eq!(view.dimensions(), (2, 7));
    assert_eq!(t.value(0, 1), V::Text("C".into()));
    assert_eq!(t.value(1, 0), V::Number(1234.5));
    assert_eq!(t.value(1, 1), V::Text("002".into()));
    for c in 2..5 {
        assert_eq!(
            t.value(1, c),
            V::Number(DateSystem::Excel1900.serial(2024, 2, 29).unwrap() as f64)
        );
        assert_eq!(t.number_format(1, c), Some("yyyy-mm-dd"));
    }
    assert_eq!(t.value(1, 5), V::Number(0.125));
    assert_eq!(t.value(1, 6), V::Text("EOC'EOC".into()));
    for (bad, c) in [
        ("1.23,50", 0),
        ("29.02.2023", 3),
        ("00/29/2024", 4),
        ("2024-02-30", 5),
    ] {
        let old = ["1.234,50", "", "", "29.02.2024", "02/29/2024", "2024-02-29"][c];
        let error = opts.preview(data.replace(old, bad).as_bytes()).err();
        assert_eq!(
            error,
            Some(Error::InvalidTextCell {
                row: 1,
                column: c as u32
            })
        );
    }
    let snap = imported(data.as_bytes(), &opts)?;
    let mut settings = TextOptions::new(Dialect::TSV, FormulaOutput::Formatted);
    settings.locale = Locale::DeDe;
    let out = export_text(&snap, snap.model().order()[0], &settings, 1024, &mut || {
        false
    })
    .unwrap();
    assert_eq!(out.report.styled_cells, 4);
    assert!(
        String::from_utf8(out.bytes)
            .unwrap()
            .contains("1234,5\t002\t2024-02-29\t2024-02-29\t2024-02-29\t12,50%\tEOC'EOC")
    );
    Ok(())
}

#[test]
fn codecs_require_exact_transcoding_and_process_the_last_record() -> Result<()> {
    for encoding in [
        Encoding::Utf8,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Latin1,
        Encoding::Gb18030,
        Encoding::Big5,
        Encoding::Windows1251,
        Encoding::Windows1252,
        Encoding::Windows1258,
        Encoding::Windows949,
        Encoding::ShiftJis,
    ] {
        let text = match encoding {
            Encoding::Utf8 | Encoding::Utf16Be | Encoding::Utf16Le | Encoding::Gb18030 => ORIGINAL,
            Encoding::Big5 | Encoding::ShiftJis | Encoding::Windows949 => "形式",
            Encoding::Windows1251 => "Я",
            _ => "é",
        };
        let bom = matches!(
            encoding,
            Encoding::Utf8 | Encoding::Utf16Le | Encoding::Utf16Be
        );
        let source = encoding.encode(&format!("A\tB\r\n{text}\t001\r\n"), bom)?;
        let dialect = Dialect {
            encoding,
            ..Dialect::TSV
        };
        let snap = imported(&source, &Options::new(dialect))?;
        let mut out = TextOptions::new(dialect, FormulaOutput::Values);
        out.bom = bom;
        let bytes = export_text(&snap, snap.model().order()[0], &out, 4096, &mut || false)
            .unwrap()
            .bytes;
        assert_eq!(bytes, source);
        let merge = MergeData::delimited(&bytes, dialect, RecordEnding::CrLf)?;
        assert_eq!(merge.value(1, 0)?, text);
        assert_eq!(merge.value(1, 1)?, "001");
    }
    assert_eq!(
        Encoding::Latin1.encode(ORIGINAL, false),
        Err(Error::Unrepresentable)
    );
    assert_eq!(
        Encoding::Windows1252.encode(ORIGINAL, false),
        Err(Error::Unrepresentable)
    );
    for (encoding, bytes) in [
        (Encoding::Utf16Le, &b"\xff\xfeA"[..]),
        (Encoding::Utf16Be, b"\xfe\xff\xd8\x00"),
        (Encoding::Utf8, b"A,B\n1,\xef"),
        (Encoding::ShiftJis, b"A\x81"),
        (Encoding::Utf16Le, b"\xfe\xff\x00A"),
    ] {
        let options = Options::new(Dialect {
            encoding,
            ..Dialect::CSV
        });
        assert!(matches!(options.preview(bytes), Err(Error::InvalidPackage)));
    }
    Ok(())
}

#[test]
fn quoted_newlines_ragged_or_empty_fields_and_invalid_input_are_unambiguous() -> Result<()> {
    let source = b"A,B,\r\n\"B,\"\"A\"\"\r\nC\",,\n\nD,";
    let mut options = Options::new(Dialect::CSV);
    let preview = options.preview(source)?;
    assert_eq!(preview.dimensions(), (4, 3));
    assert_eq!(preview.table().value(1, 0), V::Text("B,\"A\"\r\nC".into()));
    assert_eq!(preview.table().value(2, 0), V::Blank);
    assert_eq!(preview.table().value(3, 0), V::Text("D".into()));
    options.ending = RecordEnding::CrLf;
    assert!(options.preview(source).is_err());
    options.ending = RecordEnding::Lf;
    assert!(options.preview(b"A,B\r\n1,2").is_err());
    for bytes in [&b""[..], b"\0", b"A\n\"B", b"A\nB\"", b"\"A\"B"] {
        assert_eq!(options.preview(bytes).err(), Some(Error::InvalidPackage));
    }
    options.dialect.quote = None;
    assert_eq!(
        options.preview(b"A\n\"B\"")?.table().value(1, 0),
        V::Text("\"B\"".into())
    );
    for delimiter in ['\0', '\r', '\n', '"'] {
        let bad = Options::new(Dialect {
            delimiter,
            ..Dialect::CSV
        });
        assert!(matches!(bad.preview(b"A"), Err(Error::InvalidRange)));
    }
    assert_eq!(
        options.preview(",".repeat(16_384).as_bytes()).err(),
        Some(Error::Limit)
    );
    options.columns = vec![Kind::Skip];
    assert_eq!(options.preview(b"A").err(), Some(Error::InvalidRange));
    Ok(())
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

#[test]
fn export_only_the_selected_sheet_confirmed_formulas_or_source_and_no_hidden_values() -> Result<()>
{
    let doc = workbook::new_workbook()?;
    let start = doc.snapshot()?;
    let id = start.model().order()[0];
    let setup = doc.edit(start.version(), |tx| {
        let other = workbook::add_sheet(tx, "EOC")?;
        edit::set_value(tx, at(other, 0, 0), V::Text(REVISED.into()))?;
        edit::set_value(tx, at(id, 0, 0), V::Text("A".into()))?;
        edit::set_value(tx, at(id, 0, 1), V::Text(ORIGINAL.into()))?;
        edit::set_value(tx, at(id, 0, 2), V::Text("B".into()))?;
        edit::set_value(tx, at(id, 1, 0), V::Number(-2.5))?;
        edit::set_value(tx, at(id, 1, 2), V::Formula("=A2*2".into()))?;
        edit::set_number_format(tx, at(id, 1, 2), Some("0.00".into()))?;
        for r in 2..4 {
            edit::set_value(tx, at(id, r, 0), V::Text(ORIGINAL.into()))?;
        }
        edit::set_value(tx, at(id, 4, 2), V::Text("000023".into()))?;
        edit::configure(tx, id, |grid| {
            grid.columns.set_hidden(1..2, true)?;
            grid.rows.set_hidden(2..3, true)?;
            grid.rows.set_hidden(3..4, true)
        })
    })?;
    let mut opts = TextOptions::new(Dialect::TSV, FormulaOutput::Values);
    assert!(matches!(export_text(&setup,id,&opts,256,&mut||false),
        Err(SheetError::Model(ModelError::UnconfirmedCell(a))) if a==at(id,1,2)));
    opts.formulas = FormulaOutput::Source;
    assert!(matches!(export_text(&setup,id,&opts,256,&mut||false),
        Err(SheetError::Prefix(a)) if a==at(id,1,2)));
    opts.prefix = PrefixPolicy::Preserve;
    let source = export_text(&setup, id, &opts, 256, &mut || false).unwrap();
    assert_eq!(source.report.dangerous_fields, 1);
    assert_eq!(source.bytes, b"A\tB\r\n-2.5\t=A2*2\r\n\t000023\r\n");
    let ctx = Context {
        now: 44100.,
        seed: 1,
        cell_limit: 512,
    };
    let snapshot = Calculator::default()
        .calculate(&doc, setup.version(), Command::Full, ctx)
        .unwrap()
        .snapshot;
    opts.formulas = FormulaOutput::Values;
    opts.prefix = PrefixPolicy::Reject;
    let output = export_text(&snapshot, id, &opts, 256, &mut || false).unwrap();
    assert_eq!(output.bytes, b"A\tB\r\n-2.5\t-5\r\n\t000023\r\n");
    let report = output.report;
    assert_eq!(report.version, snapshot.version());
    assert_eq!(report.sheet, id);
    assert_eq!(report.name, "Sheet1");
    assert_eq!(report.omitted_sheets, 1);
    assert_eq!((report.hidden_rows, report.hidden_columns), (2, 1));
    assert_eq!((report.rows, report.columns), (3, 2));
    assert_eq!((report.styled_cells, report.formula_cells), (1, 1));
    opts.formulas = FormulaOutput::Formatted;
    opts.newline = Newline::Lf;
    opts.area = Some(PrintArea {
        rows: 1..2,
        columns: 2..3,
    });
    let cells = export_text(&snapshot, id, &opts, 6, &mut || false).unwrap();
    assert_eq!(cells.bytes, b"-5.00\n");
    assert!(matches!(
        export_text(&snapshot, id, &opts, 5, &mut || false),
        Err(SheetError::Limit)
    ));
    opts.area = Some(PrintArea {
        rows: 2..4,
        columns: 0..1,
    });
    assert!(matches!(
        export_text(&snapshot, id, &opts, 256, &mut || false),
        Err(SheetError::InvalidArea)
    ));
    assert_eq!(doc.snapshot()?.version(), snapshot.version());
    assert!(matches!(
        export_text(&setup, id, &opts, 256, &mut || true),
        Err(SheetError::Cancelled)
    ));
    Ok(())
}

#[test]
fn data_cannot_introduce_a_formula_through_the_export_delimiter_or_quotes() -> Result<()> {
    let mut opts = TextOptions::new(Dialect::CSV, FormulaOutput::Values);
    for (input, expected) in [
        ("=1+2", "'=1+2"),
        ("+123", "'+123"),
        ("-EOC", "'-EOC"),
        ("@EOC", "'@EOC"),
        ("  =1", "'  =1"),
        ("\tEOC", "'\tEOC"),
        ("＝1", "'＝1"),
        ("\u{200b}＋A", "'\u{200b}＋A"),
        ("\n@1", "'\n@1"),
        ("\r=2", "'\r=2"),
    ] {
        let mut import = Options::new(Dialect::CSV);
        import.columns = vec![Kind::Text];
        let src = imported(format!("\"{input}\"").as_bytes(), &import)?;
        let id = src.model().order()[0];
        opts.prefix = PrefixPolicy::Reject;
        assert!(
            matches!(export_text(&src,id,&opts,512,&mut||false),Err(SheetError::Prefix(a)) if a==at(id,0,0))
        );
        opts.prefix = PrefixPolicy::Apostrophe;
        let out = export_text(&src, id, &opts, 512, &mut || false).unwrap();
        assert_eq!(out.report.dangerous_fields, 1);
        let res = import.preview(&out.bytes)?;
        assert_eq!(res.table().value(0, 0), V::Text(expected.into()));
        assert_eq!(res.dimensions(), (1, 1));
    }
    let quoted = b"\"A,\"\"=1\"\",B\",\"D\n=1\"\r\n";
    let src = imported(quoted, &Options::new(Dialect::CSV))?;
    let id = src.model().order()[0];
    let out = export_text(&src, id, &opts, 512, &mut || false).unwrap();
    assert_eq!(out.bytes, quoted);
    opts.dialect.quote = None;
    assert!(
        matches!(export_text(&src,id,&opts,512,&mut||false),Err(SheetError::Quoting(a)) if a==at(id,0,0))
    );
    Ok(())
}

#[test]
fn cancellation_after_output_starts_and_sparse_cell_limits_dont_publish_a_partial_file()
-> Result<()> {
    let src = imported(b"A\n001\n002\n003", &Options::new(Dialect::CSV))?;
    let id = src.model().order()[0];
    let mut opts = TextOptions::new(Dialect::CSV, FormulaOutput::Values);
    let mut calls = 0;
    assert!(matches!(
        export_text(&src, id, &opts, 2048, &mut || {
            calls += 1;
            calls == 3
        }),
        Err(SheetError::Cancelled)
    ));
    assert_eq!(calls, 3);
    opts.area = Some(PrintArea {
        rows: 0..1_048_576,
        columns: 0..16_384,
    });
    assert!(matches!(
        export_text(&src, id, &opts, 8192, &mut || false),
        Err(SheetError::Limit)
    ));
    opts.area = Some(PrintArea {
        rows: 0..1,
        columns: 0..16_385,
    });
    assert!(matches!(
        export_text(&src, id, &opts, 8192, &mut || false),
        Err(SheetError::InvalidArea)
    ));
    Ok(())
}

#[test]
fn padded_quoted_identifiers_and_line_pairs_match_the_imported_table() -> Result<()> {
    let bytes = b"Id,Code\n\r \"00123\",1\r\n\n2,\"B\"  \rC,  3";
    let options = Options::new(Dialect::CSV);
    let preview = options.preview(bytes)?;
    assert_eq!(preview.dimensions(), (5, 2));
    let table = preview.table();
    assert_eq!(table.value(1, 0), V::Text("00123".into()));
    assert_eq!(table.value(2, 0), V::Blank);
    assert_eq!(table.value(3, 1), V::Text("B  ".into()));
    assert_eq!(table.value(4, 1), V::Text("  3".into()));
    imported(bytes, &options)?;
    let spaced = Options::new(Dialect {
        delimiter: ' ',
        ..Dialect::CSV
    });
    let preview = spaced.preview(b"A  \"B\" C")?;
    assert_eq!(preview.dimensions(), (1, 4));
    assert_eq!(preview.table().value(0, 1), V::Blank);
    assert_eq!(preview.table().value(0, 2), V::Text("B".into()));
    Ok(())
}

#[test]
fn explicit_numeric_import_exposes_significant_digit_loss_without_truncation() -> Result<()> {
    let mut settings = Options::new(Dialect::TSV);
    for text in [
        "1234567890123456",
        "1.234567890123456e5",
        "0.000123456789012345678%",
        "-1,234,567,890,123,456",
    ] {
        settings.columns = vec![Kind::Standard];
        let preview = settings.preview(text.as_bytes())?;
        assert_eq!(preview.table().value(0, 0), V::Text(text.into()));
        settings.columns = vec![Kind::Number];
        assert_eq!(
            settings.preview(text.as_bytes()).err(),
            Some(Error::InvalidTextCell { row: 0, column: 0 })
        );
    }
    let preview = settings.preview(b"00001\n1000000000000000\n1.23456789012345e2")?;
    assert_eq!(preview.table().value(0, 0), V::Number(1.));
    assert_eq!(preview.table().value(1, 0), V::Number(1e15));
    assert_eq!(preview.table().value(2, 0), V::Number(123.456789012345));
    Ok(())
}

#[test]
fn long_encoded_records_span_buffers_without_replacement_or_bom_loss() -> Result<()> {
    for (encoding, value) in [
        (Encoding::Gb18030, "形式"),
        (Encoding::Utf16Be, "形势"),
        (Encoding::Windows1252, "é"),
    ] {
        let value = value.repeat(12000);
        let bytes = encoding.encode(&value, false)?;
        let preview = Options::new(Dialect {
            encoding,
            ..Dialect::CSV
        })
        .preview(&bytes)?;
        assert_eq!(preview.table().value(0, 0), V::Text(value));
    }
    for encoding in [Encoding::Utf8, Encoding::Utf16Be, Encoding::Utf16Le] {
        assert_eq!(
            encoding.encode_fragment("\u{feff}A")?,
            encoding.encode("A", true)?
        );
        assert_eq!(
            encoding.encode("\u{feff}A", false),
            Err(Error::Unrepresentable)
        );
    }
    Ok(())
}

#[test]
fn preview_borrows_a_file_without_moving_the_cursor_or_retaining_ownership() -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/baseline/wire.csv");
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(5))?;
    let options = Options::new(Dialect::CSV);
    let preview = options.preview_file(&file)?;
    assert_eq!(file.stream_position()?, 5);
    drop(file);
    assert_eq!(preview.dimensions(), (48, 12));
    assert_eq!(preview.table().value(1, 0), V::Number(18.));
    let mut session = Session::default();
    let id = session.import_delimited(preview)?;
    assert!(session.source(id)?.is_none());
    let state = session.document(id)?.snapshot()?;
    let sheet = state.model().order()[0];
    assert_eq!(
        workbook::table(state.model(), sheet)?.value(1, 1),
        V::Number(1.)
    );
    Ok(())
}
