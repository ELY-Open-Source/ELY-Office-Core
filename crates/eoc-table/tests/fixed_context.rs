use std::num::NonZeroUsize;

use eoc_model::{
    CalculatedValue as Value, CalculationSettings, CellAddress, CellRange, CellValue, DateSystem,
    Document, Model, Object, ObjectId, SheetProtection, SheetVisibility, Snapshot, Table,
    WORKSHEET_COLUMNS, WORKSHEET_ROWS, Worksheet,
};
use eoc_table::calculation::{Calculator, Command, Report};
use eoc_table::edit::set_value;
use eoc_table::eval::{Context, evaluate};
use eoc_table::formula::parse;
use eoc_table::workbook::{add_sheet, define_name, move_sheet};

const CLOCK: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 16_384,
};

fn empty() -> Table {
    Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap()
}

fn book(table: Table, language: Option<&str>, date_system: DateSystem) -> (Document, ObjectId) {
    let mut model = Model::default();
    let sheet = model.insert(Object::Table(table)).unwrap();
    model
        .set_sheet(
            sheet,
            Worksheet {
                name: "Sheet1".into(),
                visibility: SheetVisibility::Visible,
                protection: SheetProtection::None,
            },
        )
        .unwrap();
    model
        .set_document_language(language.map(str::to_owned))
        .unwrap();
    model
        .set_calculation_settings(CalculationSettings {
            date_system,
            ..CalculationSettings::default()
        })
        .unwrap();
    (Document::new(model).unwrap(), sheet)
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn run(calc: &mut Calculator, doc: &Document, command: Command, context: Context) -> Report {
    let report = calc
        .calculate(doc, doc.snapshot().unwrap().version(), command, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report
}

fn number(snapshot: &Snapshot, address: CellAddress) -> f64 {
    match snapshot.confirmed_result(address) {
        Some(Value::Number(value)) => *value,
        other => panic!("{address:?} {other:?}"),
    }
}

fn formula(model: &Model, address: CellAddress, source: &str, context: Context) -> Value {
    let output = evaluate(
        &parse(source).unwrap(),
        address,
        model,
        &context,
        |_| panic!("{source}"),
        |_| None,
        |_| panic!("{source}"),
    )
    .unwrap();
    assert_eq!((output.rows, output.columns), (1, 1));
    output.values.into_iter().next().unwrap()
}

fn random_book() -> (Document, [ObjectId; 2]) {
    let (doc, first) = book(empty(), None, DateSystem::Excel1900);
    let snapshot = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            let second = add_sheet(tx, "Sheet2")?;
            define_name(tx, None, "Grid_1", "=RAND()")?;
            define_name(tx, None, "Grid_2", "=LAMBDA(n,Grid_1+n)")?;
            define_name(tx, None, "Grid_3", "=Grid_1")?;
            for sheet in [first, second] {
                set_value(tx, at(sheet, 0, 0), CellValue::Boolean(true))?;
                for (i, source) in [
                    "=RAND()",
                    "=RAND()-RAND()",
                    "=Grid_3-Grid_3",
                    "=Grid_2(0)-Grid_2(0)",
                    "=LET(z,Grid_3,z-z)",
                    "=IF(A1,RAND(),0)*0+RAND()",
                    "=IF(A1,Grid_3,Grid_3)",
                    "=NOW()-TODAY()",
                    "=B1+B1",
                    "=NOW()",
                    "=TODAY()",
                ]
                .iter()
                .enumerate()
                {
                    set_value(
                        tx,
                        at(sheet, 0, i as u32 + 1),
                        CellValue::Formula((*source).into()),
                    )?;
                }
            }
            Ok(())
        })
        .unwrap();
    (
        doc,
        [first, snapshot.model().sheet_by_name("Sheet2").unwrap()],
    )
}

fn results(snapshot: &Snapshot, sheet: ObjectId) -> [f64; 11] {
    std::array::from_fn(|index| number(snapshot, at(sheet, 0, index as u32 + 1)))
}

#[test]
fn named_calls_are_independent_and_only_selected_branches_change_their_draw() {
    let (doc, [first, second]) = random_book();
    let mut calc = Calculator::default();
    let before = run(&mut calc, &doc, Command::Full, CLOCK).snapshot;
    let original = results(&before, first);
    let other = results(&before, second);
    assert_ne!(original[0], other[0]);
    for row in [original, other] {
        assert!((0.0..1.0).contains(&row[0]));
        assert!(row[1..4].iter().all(|v| *v != 0.0 && v.abs() < 1.0));
        assert_eq!(row[4], 0.0);
        assert_eq!(row[7], 0.75);
        assert_eq!(row[8], row[0] * 2.0);
    }
    doc.edit(before.version(), |tx| {
        set_value(tx, at(first, 0, 0), CellValue::Boolean(false))
    })
    .unwrap();
    let after = run(&mut calc, &doc, Command::Edit, CLOCK).snapshot;
    let switched = results(&after, first);
    assert_ne!(switched[6], original[6]);
    assert_eq!(&switched[..6], &original[..6]);
    assert_eq!(&switched[7..], &original[7..]);
    assert_eq!(results(&after, second), other);
    let next = Context {
        seed: CLOCK.seed + 1,
        ..CLOCK
    };
    let changed = run(&mut calc, &doc, Command::Recalculate, next);
    let new = results(&changed.snapshot, first);
    for i in [0, 1, 2, 3, 5, 6] {
        assert!(changed.evaluated.contains(&at(first, 0, i as u32 + 1)));
        assert_ne!(new[i], switched[i]);
    }
    assert_eq!(new[8], new[0] * 2.0);
    let later = Context {
        now: CLOCK.now + 0.5,
        ..next
    };
    let times = run(&mut calc, &doc, Command::Recalculate, later).snapshot;
    let timed = results(&times, first);
    assert_eq!(&timed[..7], &new[..7]);
    assert_eq!(timed[7], 0.25);
    assert_eq!(timed[9], later.now);
    assert_eq!(timed[10], later.now.floor());
    assert_eq!(results(&before, first), original);
}

#[test]
fn workbook_reconstruction_sheet_order_and_formula_spelling_do_not_renumber_random_calls() {
    let (doc, sheets) = random_book();
    let base = run(&mut Calculator::default(), &doc, Command::Rebuild, CLOCK).snapshot;
    let (reopened, ids) = random_book();
    assert_ne!(sheets, ids);
    reopened
        .edit(reopened.snapshot().unwrap().version(), |tx| {
            move_sheet(tx, ids[1], 0)
        })
        .unwrap();
    let mut calc = Calculator::default();
    for i in [1, 0] {
        let part = run(
            &mut calc,
            &reopened,
            Command::Range(CellRange {
                table: ids[i],
                first_row: 0,
                first_column: 1,
                row_count: 1,
                column_count: 11,
            }),
            CLOCK,
        );
        assert_eq!(results(&part.snapshot, ids[i]), results(&base, sheets[i]));
    }
    let rebuilt = run(&mut calc, &reopened, Command::Rebuild, CLOCK).snapshot;
    assert_eq!(rebuilt.model().order()[0], ids[1]);
    for i in [0, 1] {
        assert_eq!(results(&rebuilt, ids[i]), results(&base, sheets[i]));
    }
    let value = |s| formula(base.model(), at(sheets[0], 0, 0), s, CLOCK);
    assert_eq!(value("=1+RAND()"), value("=1 + _xlfn.RAND()"));
    assert_eq!(
        value("=IF(FALSE,A9,Grid_1)"),
        value("=IF(FALSE,A1000,Grid_1)")
    );
}

#[test]
fn regional_numeric_text_is_coerced_only_for_arguments_that_accept_numbers() {
    let mut input = empty();
    input
        .set_value(0, 0, CellValue::Text("1,25".into()))
        .unwrap();
    input.set_value(1, 0, CellValue::Number(1.25)).unwrap();
    input
        .set_value(2, 0, CellValue::Text("2,5".into()))
        .unwrap();
    let cases = [
        ("=A1+1.25", Value::Number(2.5)),
        ("=SUM(A1:A3)", Value::Number(1.25)),
        (r#"=SUM("1,25",A1:A3)"#, Value::Number(2.5)),
        (r#"=COUNTIF(A1:A3,"1,25")"#, Value::Number(2.0)),
        ("=COUNTIF(A1:A3,1.25)", Value::Number(2.0)),
        (r#"=COUNTIF(A1:A3,">1,2")"#, Value::Number(1.0)),
        ("=A1=A2", Value::Boolean(false)),
        ("=A2&A3", Value::Text("1,252,5".into())),
        ("=ROUND(A1,1)", Value::Number(1.3)),
        (
            r##"=TEXT("1.234,5","#,##0.00")"##,
            Value::Text("1.234,50".into()),
        ),
        (
            r#"=TEXT("1.234,5","[$-409]#,##0.00")"#,
            Value::Text("1.234,50".into()),
        ),
        (r#"=HEX2DEC("1,25")"#, Value::Error("#NUM!".into())),
        (
            r#"=TEXT("29.02.2024","yyyy-mm-dd")"#,
            Value::Text("2024-02-29".into()),
        ),
        (r#"=PMT("0,0",2,"2,5")"#, Value::Number(-1.25)),
        (r#"=CONCAT(1.25,"0")"#, Value::Text("1,250".into())),
    ];
    for (i, (source, _)) in cases.iter().enumerate() {
        input
            .set_value(i as u32, 1, CellValue::Formula((*source).into()))
            .unwrap();
    }
    let (doc, sheet) = book(input, Some("de-DE"), DateSystem::Excel1900);
    let report = run(&mut Calculator::default(), &doc, Command::Full, CLOCK);
    assert!(report.scans.aggregate_hits > 0);
    for (i, (source, expected)) in cases.iter().enumerate() {
        assert_eq!(
            report.snapshot.confirmed_result(at(sheet, i as u32, 1)),
            Some(expected),
            "{source}"
        );
    }
    let scalar = formula(
        report.snapshot.model(),
        at(sheet, 0, 2),
        r#"=COUNTIF({"1,25";1.25;"2,5"},"1,25")"#,
        CLOCK,
    );
    assert_eq!(scalar, cases[3].1);
}

#[test]
fn fixed_clock_and_local_date_text_use_the_workbook_calendar() {
    let custom = DateSystem::Odf {
        year: 2024,
        month: 2,
        day: 1,
    };
    for (system, now, date) in [
        (DateSystem::Excel1900, 60.75, "1900-02-29"),
        (DateSystem::Excel1904, 0.75, "1904-01-01"),
        (DateSystem::ODF, 60.75, "1900-02-28"),
        (custom, -0.25, "2024-01-31"),
    ] {
        let (doc, sheet) = book(empty(), Some("en-GB"), system);
        let snap = doc.snapshot().unwrap();
        let value = |source| {
            formula(
                snap.model(),
                at(sheet, 0, 0),
                source,
                Context { now, ..CLOCK },
            )
        };
        assert_eq!(value("=NOW()"), Value::Number(now));
        assert_eq!(value("=TODAY()"), Value::Number(now.floor()));
        assert_eq!(
            value(r#"=TEXT(NOW(),"yyyy-mm-dd")"#),
            Value::Text(date.into())
        );
        assert_eq!(
            value(r#"=DATEDIF("01/02/2024","2024-02-29","D")"#),
            Value::Number(28.0)
        );
        assert_eq!(
            value(r#"=EDATE("01/02/2024",0)=DATE(2024,2,1)"#),
            Value::Boolean(system != DateSystem::Excel1904)
        );
        if system == custom {
            assert_eq!(value("=EDATE(NOW(),0)"), Value::Number(0.0));
            assert_eq!(value("=EDATE(TODAY(),0)"), Value::Number(-1.0));
        }
    }
    for tag in [None, Some("en-US"), Some("und")] {
        let (doc, sheet) = book(empty(), tag, DateSystem::Excel1900);
        let snap = doc.snapshot().unwrap();
        let value = formula(
            snap.model(),
            at(sheet, 0, 0),
            r#"=TEXT("01/02/2024","yyyy-mm-dd")"#,
            CLOCK,
        );
        assert_eq!(value, Value::Text("2024-01-02".into()));
    }
}

#[test]
fn scalar_range_and_parallel_blocks_share_locale_and_leave_volatile_sites_unchanged() {
    let mut data = empty();
    for row in 0..160 {
        data.set_value(row, 0, CellValue::Text("1,25".into()))
            .unwrap();
        data.set_value(row, 1, CellValue::Formula(format!("=A{}+1.25", row + 1)))
            .unwrap();
        data.set_value(row, 2, CellValue::Formula(format!("=B{}*2", row + 1)))
            .unwrap();
        data.set_value(row, 3, CellValue::Formula(format!("=RAND()+C{}", row + 1)))
            .unwrap();
    }
    let (doc, sheet) = book(data, Some("de-DE"), DateSystem::Excel1900);
    let mut calc = Calculator::default();
    calc.parallelism = NonZeroUsize::new(1);
    let single = run(
        &mut calc,
        &doc,
        Command::Range(CellRange {
            table: sheet,
            first_row: 0,
            first_column: 1,
            row_count: 1,
            column_count: 3,
        }),
        CLOCK,
    );
    assert_eq!(single.blocks.formulas, 0);
    let serial = run(&mut calc, &doc, Command::Full, CLOCK);
    assert_eq!(serial.blocks.max_threads, 1);
    calc.parallelism = NonZeroUsize::new(4);
    let parallel = run(&mut calc, &doc, Command::Rebuild, CLOCK);
    assert!(parallel.blocks.max_threads > 1);
    assert_eq!(parallel.blocks.formulas, serial.blocks.formulas);
    for row in 0..160 {
        let value = |snapshot: &Snapshot, column| number(snapshot, at(sheet, row, column));
        let result = value(&parallel.snapshot, 3);
        assert_eq!(value(&parallel.snapshot, 1), 2.5);
        assert_eq!(value(&parallel.snapshot, 2), 5.0);
        assert!((5.0..6.0).contains(&result));
        assert_eq!(value(&serial.snapshot, 3), result);
        if row == 0 {
            assert_eq!(value(&single.snapshot, 3), result);
        } else {
            assert_ne!(number(&parallel.snapshot, at(sheet, row - 1, 3)), result);
        }
    }
}

#[test]
fn changing_locale_recalculates_confirmed_values_without_reinterpreting_formula_literals() {
    use eoc_table::{calculation::Expansion, format::Locale};
    let mut grid = empty();
    for row in 0..129 {
        grid.set_value(row, 0, CellValue::Text("1,234".into()))
            .unwrap();
        grid.set_value(row, 1, CellValue::Formula(format!("=A{}+1.25", row + 1)))
            .unwrap();
    }
    grid.set_value(0, 2, CellValue::Formula(r#"=TEXT(A1,"0.000")"#.into()))
        .unwrap();
    let (doc, sheet) = book(grid, Some("en-US"), DateSystem::Excel1900);
    let mut calc = Calculator::default();
    calc.parallelism = NonZeroUsize::new(3);
    let english = run(&mut calc, &doc, Command::Edit, CLOCK);
    assert_eq!(number(&english.snapshot, at(sheet, 128, 1)), 1235.25);
    assert_eq!(
        english.snapshot.confirmed_result(at(sheet, 0, 2)),
        Some(&Value::Text("1234.000".into()))
    );
    calc.locale_override = Some(Locale::DeDe);
    let german = run(&mut calc, &doc, Command::Edit, CLOCK);
    assert_eq!(german.expanded[&Expansion::CalculationSettings], 130);
    assert_eq!(german.blocks.max_threads, 3);
    assert_eq!(number(&german.snapshot, at(sheet, 128, 1)), 1.234 + 1.25);
    assert_eq!(
        german.snapshot.confirmed_result(at(sheet, 0, 2)),
        Some(&Value::Text("1,234".into()))
    );
    assert_eq!(
        english.snapshot.version().revision,
        german.snapshot.version().revision
    );
    assert!(
        run(&mut calc, &doc, Command::Edit, CLOCK)
            .evaluated
            .is_empty()
    );
    calc.locale_override = None;
    let reset = run(&mut calc, &doc, Command::Edit, CLOCK);
    assert_eq!(
        reset.snapshot.confirmed_result(at(sheet, 0, 2)),
        english.snapshot.confirmed_result(at(sheet, 0, 2))
    );
}

#[test]
fn the_code_page_of_the_host_decides_codes_and_double_width_letters() {
    use eoc_table::{calculation::Expansion, format::CodePage};
    const FORMULAS: [&str; 9] = [
        r#"=CODE("中")"#,
        "=CHAR(54992)",
        "=CHAR(128)",
        "=CHAR(200)",
        r#"=CODE("é")"#,
        r#"=LENB("a中")"#,
        r#"=ASC("ＡＢＣ　１２ガ")"#,
        r#"=DBCS("ABC 12ｶﾞ")"#,
        r#"=MIDB("a中文",2,2)"#,
    ];
    let text = |text: &str| Value::Text(text.into());
    let error = || Value::Error("#VALUE!".into());
    let western = [
        Value::Number(63.0),
        error(),
        text("€"),
        text("È"),
        Value::Number(233.0),
        Value::Number(2.0),
        text("ＡＢＣ　１２ガ"),
        text("ABC 12ｶﾞ"),
        text("中文"),
    ];
    let chinese = [
        Value::Number(54_992.0),
        text("中"),
        text("€"),
        error(),
        Value::Number(43_174.0),
        Value::Number(3.0),
        text("ABC 12ｶﾞ"),
        text("ＡＢＣ　１２ガ"),
        text("中"),
    ];
    for (language, default) in [(Some("en-US"), &western), (Some("zh-CN"), &chinese)] {
        let mut grid = empty();
        for (row, formula) in FORMULAS.iter().enumerate() {
            grid.set_value(row as u32, 0, CellValue::Formula((*formula).into()))
                .unwrap();
        }
        let (doc, sheet) = book(grid, language, DateSystem::Excel1900);
        let mut calc = Calculator::default();
        for (page, expected) in [
            (None, default),
            (CodePage::new(936), &chinese),
            (CodePage::new(1252), &western),
            (None, default),
        ] {
            let before = calc.code_page_override.unwrap_or(
                CodePage::new(if language == Some("zh-CN") { 936 } else { 1252 }).unwrap(),
            );
            calc.code_page_override = page;
            let report = run(&mut calc, &doc, Command::Edit, CLOCK);
            for (row, expected) in expected.iter().enumerate() {
                assert_eq!(
                    report.snapshot.confirmed_result(at(sheet, row as u32, 0)),
                    Some(expected),
                    "{language:?} {page:?} {}",
                    FORMULAS[row]
                );
            }
            if page.is_some_and(|page| page != before) {
                assert_eq!(report.expanded[&Expansion::CalculationSettings], 9);
            }
            // The setting stays, so nothing is built again.
            assert_eq!(calc.code_page_override, page);
            assert!(!run(&mut calc, &doc, Command::Edit, CLOCK).rebuilt);
        }
    }
}

#[test]
fn unknown_region_requires_an_explicit_locale_and_does_not_displace_a_valid_ticket() {
    use eoc_table::{calculation::Error, format::Locale};
    let mut grid = empty();
    grid.set_value(0, 0, CellValue::Formula("=1+2".into()))
        .unwrap();
    let (doc, sheet) = book(grid, Some("xx-ZZ"), DateSystem::Excel1900);
    let version = doc.snapshot().unwrap().version();
    let ticket = doc.begin_calculation(version).unwrap();
    let mut calc = Calculator::default();
    assert!(matches!(
        calc.calculate(&doc, version, Command::Full, CLOCK),
        Err(Error::Model(
            eoc_model::ModelError::InvalidCalculationSettings
        ))
    ));
    doc.publish_calculation(ticket, [(at(sheet, 0, 0), Value::Number(3.))])
        .unwrap();
    calc.locale_override = Some(Locale::EnUs);
    assert_eq!(
        number(
            &run(&mut calc, &doc, Command::Full, CLOCK).snapshot,
            at(sheet, 0, 0)
        ),
        3.
    );
}

#[test]
fn changed_iteration_override_invalidates_a_converged_group_even_without_an_edit() {
    use eoc_table::calculation::{Iteration, Stop};
    let mut grid = empty();
    grid.set_value(0, 0, CellValue::Formula("=A1*0".into()))
        .unwrap();
    let (doc, sheet) = book(grid, None, DateSystem::Excel1900);
    let mut calc = Calculator::default();
    calc.iteration = Some(Iteration {
        max_iterations: 5,
        max_change: 0.,
    });
    let first = calc
        .calculate(
            &doc,
            doc.snapshot().unwrap().version(),
            Command::Edit,
            CLOCK,
        )
        .unwrap();
    assert_eq!(first.cycles[0].stop, Stop::Converged);
    assert_eq!(number(&first.snapshot, at(sheet, 0, 0)), 0.);
    calc.iteration = None;
    let second = calc
        .calculate(&doc, first.snapshot.version(), Command::Edit, CLOCK)
        .unwrap();
    assert_eq!(second.cycles[0].stop, Stop::Disabled);
    assert!(second.snapshot.confirmed_result(at(sheet, 0, 0)).is_none());
    assert_eq!(
        second.snapshot.pending_formulas().collect::<Vec<_>>(),
        [at(sheet, 0, 0)]
    );
}
