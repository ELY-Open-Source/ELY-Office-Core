use eoc_model::{
    CalculatedValue::{self as Value, Error, Number, Text},
    CalculationSettings, CellAddress, CellValue, Document, Model, Object, SheetProtection,
    SheetVisibility, Table, WORKSHEET_COLUMNS, WORKSHEET_ROWS, Worksheet,
};
use eoc_table::{
    calculation::{Calculator, Command},
    eval::Context,
    format::DateSystem::{self, Excel1900, Excel1904, Odf},
};

const MARCH: DateSystem = Odf {
    year: 2000,
    month: 3,
    day: 1,
};

fn check(system: DateSystem, now: f64, cases: &[(&str, Value)]) {
    let mut data = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for (column, label) in [(0, "D"), (1, "V"), (3, "D")] {
        data.set_value(0, column, CellValue::Text(label.into()))
            .unwrap();
    }
    for (row, serial) in [-1.0, 0.0, 1.0, 60.0].into_iter().enumerate() {
        data.set_value(row as u32 + 1, 0, CellValue::Number(serial))
            .unwrap();
        data.set_value(
            row as u32 + 1,
            1,
            CellValue::Number(f64::from(1_u32 << row)),
        )
        .unwrap();
    }
    data.set_value(1, 3, CellValue::Text(">=1904-01-01".into()))
        .unwrap();
    for (i, &(source, _)) in cases.iter().enumerate() {
        data.set_value(i as u32, 5, CellValue::Formula(source.into()))
            .unwrap();
    }
    let mut model = Model::default();
    model
        .set_calculation_settings(CalculationSettings {
            date_system: system,
            ..Default::default()
        })
        .unwrap();
    let table = model.insert(Object::Table(data)).unwrap();
    model
        .set_sheet(
            table,
            Worksheet {
                name: "Data".into(),
                visibility: SheetVisibility::Visible,
                protection: SheetProtection::None,
            },
        )
        .unwrap();
    let doc = Document::new(model).unwrap();
    let version = doc.snapshot().unwrap().version();
    let context = Context {
        now,
        seed: 57,
        cell_limit: 128,
    };
    let report = Calculator::default()
        .calculate(&doc, version, Command::Full, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert_eq!(report.evaluated.len(), cases.len());
    for (i, (source, expected)) in cases.iter().enumerate() {
        let at = CellAddress {
            table,
            row: i as u32,
            column: 5,
        };
        let actual = report.snapshot.confirmed_result(at).unwrap();
        if let (Number(a), Number(b)) = (actual, expected)
            && (source.starts_with("=XIRR") || source.starts_with("=XNPV"))
        {
            assert!(
                (a - b).abs() <= 1e-12 * b.abs().max(1.0),
                "{system:?} {source} {a} {b}"
            );
        } else {
            assert_eq!(actual, expected, "{system:?} {source}");
        }
    }
}

/// What Excel gives for a yearly rate of 10 %, because XIRR stops halving early.
const TENTH: f64 = 0.09999999403953552;

#[test]
fn date_serials_text_and_clock_share_the_workbook_epoch() {
    for (system, zero, sixty, date, leap) in [
        (Excel1900, "1900-01-00", "1900-02-29", 1462.0, 45351.0),
        (Excel1904, "1904-01-01", "1904-03-01", 0.0, 43889.0),
        (DateSystem::ODF, "1899-12-30", "1900-02-28", 1462.0, 45351.0),
        (MARCH, "2000-03-01", "2000-04-30", -35124.0, 8765.0),
    ] {
        // Excel subtracts the epoch twice from a date typed as text into EDATE, and then counts from 1900.
        let (typed, month) = if system == Excel1904 {
            (1462.0, 42428.0)
        } else {
            (0.0, leap)
        };
        check(
            system,
            60.75,
            &[
                (r#"=TEXT(0,"yyyy-mm-dd")"#, Text(zero.into())),
                (r#"=TEXT(60,"yyyy-mm-dd")"#, Text(sixty.into())),
                ("=NOW()", Number(60.75)),
                ("=TODAY()", Number(60.0)),
                (
                    r#"=TEXT(NOW(),"yyyy-mm-dd hh:mm")"#,
                    Text(format!("{sixty} 18:00")),
                ),
                ("=DATE(1904,1,1)", Number(date)),
                (r#"=EDATE("1/1/1904",0)"#, Number(date - typed)),
                ("=DATE(2024,2,29)", Number(leap)),
                (r#"=EDATE("2024-01-31",1)"#, Number(month)),
                (r#"=TEXT("2024-02-29","0")"#, Text(leap.to_string())),
                (r#"=DATEDIF("2024-02-29",DATE(2024,3,1),"D")"#, Number(1.0)),
                (
                    "=SUM(DATE({2024;2024},2,{28;29}))",
                    Number(2.0 * leap - 1.0),
                ),
            ],
        );
    }
}

#[test]
fn excel_1904_allows_day_zero_but_has_no_1900_leap_label_or_negative_dates() {
    check(
        Excel1904,
        0.0,
        &[
            ("=DATE(4,1,1)", Number(0.0)),
            ("=DATE(1904,3,0)", Number(59.0)),
            (r#"=TEXT(59,"yyyy-mm-dd")"#, Text("1904-02-29".into())),
            ("=EDATE(30,1)", Number(59.0)),
            (r#"=DATEDIF("1904-02-29",60,"D")"#, Number(1.0)),
            ("=DATE(1903,12,31)", Error("#NUM!".into())),
            ("=DATE(1900,2,29)", Error("#NUM!".into())),
            (r#"=EDATE("1900-02-29",0)"#, Error("#VALUE!".into())),
            ("=EDATE(-0.25,0)", Error("#NUM!".into())),
            ("=EDATE(0,-1)", Number(-31.0)),
            ("=EDATE(0,-600)", Error("#NUM!".into())),
            (r#"=TEXT(-1,"yyyy-mm-dd")"#, Text("-1904-01-02".into())),
            (r#"=DATEDIF(-1,0,"D")"#, Error("#NUM!".into())),
            ("=DATE(9999,12,31)", Number(2957003.0)),
            ("=EDATE(2957003.99,0)", Number(2957003.0)),
            ("=EDATE(2957004,0)", Error("#NUM!".into())),
            ("=DATE(9999,12,32)", Error("#NUM!".into())),
        ],
    );
}

#[test]
fn odf_supports_pre_epoch_dates_and_bounds_the_civil_calendar() {
    check(
        DateSystem::ODF,
        -0.25,
        &[
            ("=DATE(1899,12,30)", Number(0.0)),
            ("=DATE(1899,12,29)", Number(-1.0)),
            ("=DATE(1900,2,29)", Number(61.0)),
            ("=DATE(1900,3,0)", Number(60.0)),
            (r#"=EDATE("1900-02-29",0)"#, Error("#VALUE!".into())),
            (r#"=DATEDIF("1900-02-28","1900-03-01","D")"#, Number(1.0)),
            ("=EDATE(32,1)", Number(60.0)),
        ],
    );
    check(
        MARCH,
        -0.25,
        &[
            ("=TODAY()", Number(-1.0)),
            ("=NOW()", Number(-0.25)),
            (
                r#"=TEXT(NOW(),"yyyy-mm-dd hh:mm")"#,
                Text("2000-02-29 18:00".into()),
            ),
            ("=DATE(2000,3,0)", Number(-1.0)),
            ("=EDATE(-0.25,0)", Number(0.0)),
            ("=EDATE(-1.75,0)", Number(-1.0)),
            (r#"=EDATE("2000-01-31",1)"#, Number(-1.0)),
            (r#"=DATEDIF("2000-02-29",0,"D")"#, Number(1.0)),
            (r#"=DATEDIF(-1,DATE(2001,3,1),"M")"#, Number(12.0)),
            ("=DATE(1,1,1)", Number(-730179.0)),
            (r#"=EDATE("0001-01-01",0)"#, Number(-730179.0)),
            ("=EDATE(-730179,-1)", Error("#NUM!".into())),
            ("=DATE(1,1,0)", Error("#NUM!".into())),
            ("=DATE(0,1,1)", Error("#NUM!".into())),
            ("=DATE(9999,12,31)", Number(2921879.0)),
            ("=EDATE(2921879,0)", Number(2921879.0)),
            ("=EDATE(2921879,1)", Error("#NUM!".into())),
            ("=DATE(9999,13,1)", Error("#NUM!".into())),
        ],
    );
}

#[test]
fn ordinary_and_database_criteria_parse_the_same_literal_in_each_epoch() {
    for (system, total, count) in [
        (Excel1900, 0.0, 0.0),
        (Excel1904, 14.0, 2.0),
        (DateSystem::ODF, 0.0, 0.0),
        (
            Odf {
                year: 1904,
                month: 1,
                day: 2,
            },
            15.0,
            2.0,
        ),
    ] {
        check(
            system,
            0.0,
            &[
                (r#"=SUMIF(A2:A5,">=1904-01-01",B2:B5)"#, Number(total)),
                (r#"=SUMIFS(B2:B5,A2:A5,">="&DATE(1904,1,1))"#, Number(total)),
                (
                    r#"=COUNTIFS(A2:A5,">=1/1/1904",A2:A5,"<1904-01-03")"#,
                    Number(count),
                ),
                ("=DSUM(A1:B5,2,D1:D2)", Number(total)),
            ],
        );
    }
    for (system, leap, last) in [(Excel1900, 1.0, 0.0), (DateSystem::ODF, 0.0, 1.0)] {
        check(
            system,
            0.0,
            &[
                (r#"=COUNTIF(A2:A5,"1900-02-29")"#, Number(leap)),
                (r#"=COUNTIF(A2:A5,"1900-02-28")"#, Number(last)),
            ],
        );
    }
}

#[test]
fn dated_cash_flows_validate_serial_bounds_in_the_active_system() {
    check(
        Excel1904,
        0.0,
        &[
            ("=XIRR({-100,110},{0,365})", Number(TENTH)),
            ("=XNPV(10%,{-100,110},{2956638,2957003.99})", Number(0.0)),
            ("=XIRR({-100,110},{2956639,2957004})", Error("#NUM!".into())),
            ("=XNPV(10%,{-100,110},{-1,364})", Error("#NUM!".into())),
        ],
    );
    check(
        MARCH,
        0.0,
        &[
            ("=XIRR({-100,110},{-365,0})", Number(TENTH)),
            ("=XNPV(10%,{-100,110},{-730179,-729814})", Number(0.0)),
            ("=XIRR({-100,110},{-730180,0})", Error("#NUM!".into())),
            ("=XIRR({-100,110},{0,-1})", Error("#NUM!".into())),
            ("=XNPV(10%,{-100,110},{0,2921880})", Error("#NUM!".into())),
        ],
    );
}

#[test]
fn null_date_at_either_end_of_the_supported_years_moves_both_serial_limits() {
    check(
        Odf {
            year: 1,
            month: 1,
            day: 1,
        },
        0.0,
        &[
            ("=DATE(1,1,1)", Number(0.0)),
            ("=DATE(9999,12,31)", Number(3652058.0)),
            ("=EDATE(-1,0)", Error("#NUM!".into())),
            (r#"=TEXT(3652058,"yyyy-mm-dd")"#, Text("9999-12-31".into())),
        ],
    );
    check(
        Odf {
            year: 9999,
            month: 12,
            day: 31,
        },
        0.0,
        &[
            ("=DATE(9999,12,31)", Number(0.0)),
            ("=DATE(1,1,1)", Number(-3652058.0)),
            (r#"=TEXT(-3652058,"yyyy-mm-dd")"#, Text("0001-01-01".into())),
            ("=EDATE(0,0)", Number(0.0)),
            ("=EDATE(1,0)", Error("#NUM!".into())),
            ("=XIRR({-100,110},{-365,0.5})", Number(TENTH)),
        ],
    );
}
