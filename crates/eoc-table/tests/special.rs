use eoc_model::{
    CalculatedValue::{self as Value, Error, Number, Text},
    CellAddress, CellValue,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::set_value,
    eval::{Context, EvalError, Output, evaluate},
    formula::parse,
    workbook::new_workbook,
};

const CONTEXT: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 4096,
};

fn run(source: &str) -> Result<Output, EvalError> {
    let doc = new_workbook().unwrap();
    let snapshot = doc.snapshot().unwrap();
    let model = snapshot.model();
    let at = CellAddress {
        table: model.order()[0],
        row: 0,
        column: 0,
    };
    evaluate(
        &parse(source).unwrap(),
        at,
        model,
        &CONTEXT,
        |_| Ok(Value::Blank),
        |_| None,
        |_| Ok(Vec::new()),
    )
}

fn single(source: &str) -> Value {
    let output = run(source).unwrap();
    assert_eq!((output.rows, output.columns), (1, 1), "{source}");
    output.values.into_iter().next().unwrap()
}

/// What Excel gives for a yearly rate of 10 %, because XIRR stops halving early.
const TENTH: f64 = 0.09999999403953552;

fn close(value: &Value, expected: f64) {
    let Number(actual) = value else {
        panic!("{value:?}")
    };
    assert!(
        (actual - expected).abs() <= 1e-12 * expected.abs().max(1.0),
        "{actual} {expected}"
    );
}

fn check_errors(cases: &[(&str, &str)]) {
    for &(source, code) in cases {
        assert_eq!(single(source), Error(code.into()), "{source}");
    }
}

#[test]
fn date_normalization_and_month_end_use_the_serial_calendar() {
    for (source, serial) in [
        ("=DATE(1900,1,0)", 0),
        ("=DATE(0,1,1)", 1),
        ("=DATE(1900,2,29)", 60),
        ("=DATE(1900,3,0)", 60),
        ("=DATE(112,1,1)", 40909),
        ("=DATE(2024,2,29)", 45351),
        ("=DATE(2024,3,1)", 45352),
        ("=DATE(2023,14,29)", 45351),
        ("=DATE(2025,-10,29)", 45351),
        ("=DATE(2025,1,-1)", 45656),
        ("=DATE(9999,12,31)", 2958465),
        ("=EDATE(31,1)", 59),
        ("=EDATE(45322.75,1.9)", 45351),
        ("=EDATE(DATE(2024,3,31),-1.9)", 45351),
        (r#"=EDATE("2024-02-29",-12)"#, 44985),
        ("=EDATE(DATE(2100,1,31),1)", 73109),
        ("=EDATE(2958465,0)", 2958465),
    ] {
        assert_eq!(single(source), Number(f64::from(serial)), "{source}");
    }
    let grid = run("=DATE({2023;2024},2,{28,29})").unwrap();
    assert_eq!((grid.rows, grid.columns), (2, 2));
    assert_eq!(
        grid.values,
        [44985.0, 44986.0, 45350.0, 45351.0].map(Number)
    );
    check_errors(&[
        ("=DATE(-1,1,1)", "#NUM!"),
        ("=DATE(10000,1,1)", "#NUM!"),
        ("=DATE(1900,1,-1)", "#NUM!"),
        ("=DATE(2024,1E99,1)", "#NUM!"),
        ("=DATE(2024,1)", "#VALUE!"),
        ("=EDATE(2958465,1)", "#NUM!"),
        (r#"=EDATE("2024-02-30",1)"#, "#VALUE!"),
        ("=EDATE(#N/A,1)", "#N/A"),
    ]);
}

#[test]
fn datedif_uses_complete_months_and_the_preceding_month_for_borrowing() {
    for (unit, expected) in [
        ("d", 440),
        ("Y", 1),
        ("yd", 75),
        ("M", 14),
        ("YM", 2),
        ("MD", 14),
    ] {
        let source = format!(r#"=DATEDIF("6/1/2001","8/15/2002","{unit}")"#);
        assert_eq!(single(&source), Number(f64::from(expected)), "{source}");
    }
    for (source, expected) in [
        (r#"=DATEDIF(59,61,"D")"#, 2),
        (r#"=DATEDIF(DATE(2023,1,31),DATE(2023,3,1),"MD")"#, -2),
        (r#"=DATEDIF(DATE(2023,12,31),DATE(2025,1,30),"YM")"#, 0),
        (r#"=DATEDIF(DATE(2024,2,29),DATE(2025,2,28),"Y")"#, 0),
        (r#"=DATEDIF(DATE(2024,2,29),DATE(2025,2,28),"M")"#, 11),
        (r#"=DATEDIF(59.99,60.25,"D")"#, 1),
    ] {
        assert_eq!(single(source), Number(f64::from(expected)), "{source}");
    }
    check_errors(&[
        (r#"=DATEDIF(61,60,"Y")"#, "#NUM!"),
        (r#"=DATEDIF(1,2,"EOC")"#, "#NUM!"),
        (r#"=DATEDIF("EOC",2,"D")"#, "#VALUE!"),
    ]);
}

#[test]
fn engineering_functions_keep_signed_40_bit_limits_and_per_element_errors() {
    for (source, expected) in [
        ("=DELTA(1,1)", 1),
        ("=DELTA(1)", 0),
        ("=DELTA(0)", 1),
        ("=GESTEP(-1)", 0),
        ("=GESTEP(-2,-2)", 1),
        ("=GESTEP(1,0)", 1),
        ("=HEX2DEC(10)", 16),
        (r#"=HEX2DEC("ffffffffFF")"#, -1),
        (r#"=HEX2DEC("8000000000")"#, -549755813888_i64),
        (r#"=HEX2DEC("7FFFFFFFFF")"#, 549755813887),
        ("=HEX2DEC(DEC2HEX(-549755813888))", -549755813888),
    ] {
        assert_eq!(single(source), Number(expected as f64), "{source}");
    }
    for (source, expected) in [
        ("=DEC2HEX(-1,1)", "FFFFFFFFFF"),
        ("=DEC2HEX(-549755813888)", "8000000000"),
        ("=DEC2HEX(549755813887)", "7FFFFFFFFF"),
        ("=DEC2HEX(0)", "0"),
        ("=DEC2HEX(255.99,4.9)", "00FF"),
    ] {
        assert_eq!(single(source), Text(expected.into()), "{source}");
    }
    let grid = run("=DEC2HEX({15;16},{1,2})").unwrap();
    assert_eq!(
        grid.values,
        [
            Text("F".into()),
            Text("0F".into()),
            Error("#NUM!".into()),
            Text("10".into())
        ]
    );
    check_errors(&[
        (r#"=GESTEP("EOC")"#, "#VALUE!"),
        (r#"=DELTA(1,"EOC")"#, "#VALUE!"),
        ("=DEC2HEX(-549755813889)", "#NUM!"),
        ("=DEC2HEX(549755813888)", "#NUM!"),
        ("=DEC2HEX(0,0)", "#NUM!"),
        ("=DEC2HEX(1,11)", "#NUM!"),
        (r#"=DEC2HEX(1,"EOC")"#, "#VALUE!"),
        (r#"=HEX2DEC("00000000000")"#, "#NUM!"),
        (r#"=HEX2DEC("+1")"#, "#NUM!"),
        (r#"=HEX2DEC("0x1")"#, "#NUM!"),
        ("=HEX2DEC(1/0)", "#DIV/0!"),
    ]);
}

#[test]
fn conversion_uses_dimensions_metric_powers_binary_information_and_affine_temperatures() {
    for (value, from, to, expected) in [
        (1.0, "lbm", "kg", 0.45359237),
        (1.0, "Nmi", "m", 1852.0),
        (1.0, "Pica", "in", 1.0 / 72.0),
        (1.0, "pica", "in", 1.0 / 6.0),
        (1.0, "hr", "ms", 3_600_000.0),
        (1.0, "atm", "kPa", 101.325),
        (1.0, "lbf", "N", 4.4482216152605),
        (1.0, "kWh", "MJ", 3.6),
        (1.0, "HP", "W", 745.69987158227),
        (1.0, "T", "ga", 10_000.0),
        (68.0, "F", "C", 20.0),
        (0.0, "cel", "K", 273.15),
        (100.0, "C", "Reau", 80.0),
        (491.67, "Rank", "F", 32.0),
        (1.0, "cm^3", "mL", 1.0),
        (1.0, "gal", "L", 3.785411784),
        (1.0, "uk_gal", "l", 4.54609),
        (1.0, "km2", "ha", 100.0),
        (1.0, "ft^2", "cm2", 929.0304),
        (1.0, "Mibyte", "kibit", 8192.0),
        (1.0, "kbyte", "bit", 8000.0),
        (36.0, "km/h", "m/s", 10.0),
        (1.0, "mph", "m/sec", 0.44704),
        (1.0, "dam", "cm", 1000.0),
    ] {
        let formula = format!(r#"=CONVERT({value},"{from}","{to}")"#);
        close(&single(&formula), expected);
    }
    check_errors(&[
        (r#"=CONVERT(1,"ft","sec")"#, "#N/A"),
        (r#"=CONVERT(1,"kft","m")"#, "#N/A"),
        (r#"=CONVERT(1,"Mim","m")"#, "#N/A"),
        (r#"=CONVERT(1,"Byte","bit")"#, "#N/A"),
        (r#"=CONVERT(1,"kkm","m")"#, "#N/A"),
        (r#"=CONVERT(1,"形式","m")"#, "#N/A"),
        (r#"=CONVERT("EOC","m","cm")"#, "#VALUE!"),
        (r#"=CONVERT(1E300,"km^3","cm3")"#, "#NUM!"),
    ]);
    let grid = run(r#"=CONVERT({1;2},"m",{"cm","mm","s"})"#).unwrap();
    assert_eq!(
        grid.values,
        [
            Number(100.0),
            Number(1000.0),
            Error("#N/A".into()),
            Number(200.0),
            Number(2000.0),
            Error("#N/A".into()),
        ]
    );
}

#[test]
fn loan_payments_handle_beginning_end_zero_rates_and_very_long_terms() {
    for (source, expected) in [
        ("=PMT(8%/12,10,10000)", -1037.0320893591625),
        ("=PMT(8%/12,10,10000,,1)", -1030.164327177976),
        ("=PMT(0,12,10000,2000)", -1000.0),
        ("=PMT(1E-16,12,12000)", -1000.0),
        ("=PMT(10%,1000000,100)", -10.0),
        ("=PMT(10%,2,0,21)", -10.0),
        ("=PMT(-10%,2,100,0)", -81.0 / 1.9),
        ("=PMT(10%,1,-100,110)", 0.0),
    ] {
        close(&single(source), expected);
    }
    check_errors(&[
        ("=PMT(1,0,10)", "#NUM!"),
        ("=PMT(-1,10,10,0,1)", "#NUM!"),
        (r#"=PMT(0,1,"EOC")"#, "#VALUE!"),
    ]);
}

#[test]
fn regular_cash_flows_skip_non_numeric_range_entries_and_distinguish_initial_guess() {
    for (source, expected) in [
        ("=NPV(10%,-10000,3000,4200,6800)", 1188.4434123352207),
        ("=NPV(0,{1E16,1,-1E16})", 0.0),
        (r#"=NPV(10%,{-100,"1",TRUE},110)"#, 0.0),
        (r#"=IRR({-100,"1",TRUE,121})"#, 0.21),
        (
            "=IRR({-70000,12000,15000,18000,21000,26000})",
            0.0866309480365316,
        ),
        ("=IRR({-70000,12000,15000},-10%)", -0.44350694133474045),
        ("=IRR({-100,230,-132},0.05)", 0.1),
        ("=IRR({-100,230,-132},0.3)", 0.2),
        ("=IRR({-100,0,121},)", 0.1),
        ("=IRR({-100,100})", 0.0),
        ("=IRR({-1E9,5E8,8E8})", 0.17870878105033539),
        ("=IRR({-1E20,1.1E20})", 0.1),
    ] {
        close(&single(source), expected);
    }
    let rates = run("=NPV({0;1},{10,20})").unwrap();
    assert_eq!((rates.rows, rates.columns), (2, 1));
    close(&rates.values[0], 30.0);
    close(&rates.values[1], 10.0);
    check_errors(&[
        ("=NPV(-1,2)", "#DIV/0!"),
        (r#"=NPV(10%,{-100,"1",TRUE,#N/A},110)"#, "#N/A"),
        ("=IRR({100,0,10})", "#NUM!"),
        // Excel cannot balance these amounts to less than its tolerance.
        ("=IRR({-1E12,1.1E12})", "#NUM!"),
        ("=IRR({-1E300,1.1E300})", "#NUM!"),
        ("=IRR({-10,1,-10})", "#NUM!"),
        ("=IRR({-100,#DIV/0!,110})", "#VALUE!"),
        ("=IRR({-100,110},-1)", "#VALUE!"),
    ]);
}

#[test]
fn irregular_returns_discount_by_365_days_retain_pairings_and_reject_invalid_schedules() {
    let data = "{-10000,2750,4250,3250,2750},{39448,39508,39751,39859,39904}";
    // Microsoft documents 0.373362535 for this schedule. The exact rate is 0.373362533519.
    close(&single(&format!("=XIRR({data})")), 0.3733625352382659);
    close(&single(&format!("=XNPV(9%,{data})")), 2086.647602031535);
    assert_eq!(
        single(&format!("=ROUND(XNPV(XIRR({data}),{data}),2)")),
        Number(0.0)
    );
    close(&single("=XIRR({-100,121,0},{1.99,731.01,366})"), TENTH);
    close(&single("=XIRR({-100,90},{1,366},0)"), -0.0999999975534901);
    // Without a day between the amounts every rate fits, and Excel halves its first bracket to the end.
    for (guess, expected) in [("", 2.9802322387695314e-9), (",0.5", 3.725290298461914e-9)] {
        assert_eq!(
            single(&format!("=XIRR({{-1,1}},{{1,1}}{guess})")),
            Number(expected)
        );
    }
    close(&single("=XNPV(10%,{-100,121,11},{1,731,366})"), 10.0);
    close(&single("=XNPV(1,{1,2},{1,366})"), 2.0);
    check_errors(&[
        ("=XIRR({-1,1},{1,2,3})", "#NUM!"),
        ("=XIRR({-1,1},{2,1})", "#NUM!"),
        ("=XIRR({-1,1},{-1,1})", "#NUM!"),
        ("=XNPV(1,{-1,1},{2,2958466})", "#NUM!"),
        ("=XNPV(1,{-1,1},{3,2})", "#NUM!"),
        (r#"=XNPV(1,{-1,"1"},{1,2})"#, "#NUM!"),
        ("=XIRR({-1,1},{1,#N/A})", "#N/A"),
    ]);
}

#[test]
fn sparse_whole_column_flows_recalculate_after_fill_inserting_a_zero_period() {
    let doc = new_workbook().unwrap();
    let initial = doc.snapshot().unwrap();
    let table = initial.model().order()[0];
    let cell = |row, column| CellAddress { table, row, column };
    let npv = cell(0, 1);
    let irr = cell(0, 2);
    let first = doc
        .edit(initial.version(), |tx| {
            for (address, value) in [
                (cell(0, 0), CellValue::Number(-100.0)),
                (cell(2, 0), CellValue::Boolean(true)),
                (cell(5, 0), CellValue::Text("EOC".into())),
                (cell(1_048_575, 0), CellValue::Number(121.0)),
                (npv, CellValue::Formula("=NPV(10%,A:A)".into())),
                (irr, CellValue::Formula("=IRR(A:A)".into())),
            ] {
                set_value(tx, address, value)?;
            }
            Ok(())
        })
        .unwrap();
    let mut calculator = Calculator::default();
    let report = calculator
        .calculate(&doc, first.version(), Command::Full, CONTEXT)
        .unwrap();
    close(report.snapshot.confirmed_result(npv).unwrap(), 10.0 / 1.1);
    close(report.snapshot.confirmed_result(irr).unwrap(), 0.21);
    for address in [npv, irr] {
        assert_eq!(calculator.dependencies(address).len(), 1);
        assert_eq!(calculator.dependencies(address)[0].row_count, 1_048_576);
    }
    let next = doc
        .edit(report.snapshot.version(), |tx| {
            set_value(tx, cell(1_048_574, 0), CellValue::Number(0.0))
        })
        .unwrap();
    let report = calculator
        .calculate(&doc, next.version(), Command::Edit, CONTEXT)
        .unwrap();
    close(report.snapshot.confirmed_result(npv).unwrap(), 0.0);
    close(report.snapshot.confirmed_result(irr).unwrap(), 0.1);
    assert!(report.evaluated.contains(&npv) && report.evaluated.contains(&irr));
}

#[test]
fn paired_date_columns_track_missing_cells_and_formula_dependencies() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let table = base.model().order()[0];
    let cell = |row, column| CellAddress { table, row, column };
    let rate = cell(0, 2);
    let result = cell(1, 2);
    let first = doc
        .edit(base.version(), |tx| {
            for (address, value) in [
                (cell(0, 0), CellValue::Number(-100.0)),
                (cell(1, 0), CellValue::Number(0.0)),
                (cell(2, 0), CellValue::Number(121.0)),
                (cell(0, 1), CellValue::Formula("=DATE(2021,1,1)".into())),
                (cell(2, 1), CellValue::Formula("=B1+730".into())),
                (rate, CellValue::Formula("=XIRR(A1:A3,B1:B3)".into())),
                (result, CellValue::Formula("=XNPV(C1,A1:A3,B1:B3)".into())),
            ] {
                set_value(tx, address, value)?;
            }
            Ok(())
        })
        .unwrap();
    let mut calc = Calculator::default();
    let report = calc
        .calculate(&doc, first.version(), Command::Full, CONTEXT)
        .unwrap();
    for address in [rate, result] {
        assert_eq!(
            report.snapshot.confirmed_result(address),
            Some(&Error("#VALUE!".into()))
        );
    }
    let next = doc
        .edit(report.snapshot.version(), |tx| {
            set_value(tx, cell(1, 1), CellValue::Formula("=B1+365".into()))
        })
        .unwrap();
    let report = calc
        .calculate(&doc, next.version(), Command::Edit, CONTEXT)
        .unwrap();
    close(report.snapshot.confirmed_result(rate).unwrap(), TENTH);
    close(
        report.snapshot.confirmed_result(result).unwrap(),
        1.083720817973699e-6,
    );
}

#[test]
fn cash_flow_broadcast_is_charged_for_each_discounted_schedule() {
    assert!(matches!(
        run("=NPV(SEQUENCE(1025,1,0),SEQUENCE(1024))"),
        Err(EvalError::Limit)
    ));
}

// OpenFormula 1.4 §6.16.18 tables 24–26 and Microsoft CONVERT include distinct alias spellings.
#[test]
fn all_unit_symbols_have_the_expected_dimension_and_reference_factor() {
    let mut symbols = std::collections::BTreeSet::new();
    for (names, to, expected) in [
        ("s sec", "ms", 1000.0),
        ("mn min", "s", 60.0),
        ("hr", "min", 60.0),
        ("day d", "hr", 24.0),
        ("yr", "day", 365.25),
        ("kn", "m/h", 1852.0),
        ("admkn", "m/hr", 1853.184),
        ("mph", "m/hr", 1609.344),
        ("m/sec m/s", "m/h", 3600.0),
        ("m/h m/hr", "km/hr", 0.001),
        ("C cel", "K", 274.15),
        ("K kel", "C", -272.15),
        ("F fah", "C", -155.0 / 9.0),
        ("Rank", "K", 5.0 / 9.0),
        ("Reau", "C", 1.25),
        ("Pica Picapt picapt", "in", 1.0 / 72.0),
        ("pica", "in", 1.0 / 6.0),
        ("ell", "in", 45.0),
        ("in", "mm", 25.4),
        ("ft", "in", 12.0),
        ("yd", "ft", 3.0),
        ("mi", "ft", 5280.0),
        ("Nmi", "m", 1852.0),
        ("survey_mi", "m", 6_336_000.0 / 3937.0),
        ("m", "ang", 1e10),
        ("ang", "pm", 100.0),
        ("ly", "m", 9_460_730_472_580_800.0),
        ("parsec pc", "m", 3.085677581281553e16),
        ("g", "mg", 1000.0),
        ("u", "yg", 1.660538782),
        ("lbm", "g", 453.59237),
        ("sg", "kg", 14.59390293720636),
        ("grain", "lbm", 1.0 / 7000.0),
        ("ozm", "lbm", 1.0 / 16.0),
        ("stone", "lbm", 14.0),
        ("cwt shweight", "lbm", 100.0),
        ("uk_cwt lcwt hweight", "lbm", 112.0),
        ("ton", "lbm", 2000.0),
        ("uk_ton LTON brton", "lbm", 2240.0),
        ("lbf", "N", 4.4482216152605),
        ("dyn dy", "uN", 10.0),
        ("pond", "mN", 9.80665),
        ("N", "dyn", 100000.0),
        ("psi", "Pa", 6894.75729316836),
        ("atm at", "Pa", 101325.0),
        ("SI_at", "Pa", 98066.5),
        ("Torr", "Pa", 101325.0 / 760.0),
        ("mmHg", "Pa", 133.322),
        ("Pa p", "mPa", 1000.0),
        ("W w", "mW", 1000.0),
        ("HP h", "W", 745.69987158227),
        ("PS", "W", 735.49875),
        ("e", "nJ", 100.0),
        ("c", "J", 4.184),
        ("cal", "J", 4.1868),
        ("eV ev", "yJ", 160217.6487),
        ("J", "mJ", 1000.0),
        ("HPh hh", "Wh", 745.69987158227),
        ("Wh wh", "J", 3600.0),
        ("flb", "J", 1.3558179483314),
        ("BTU btu", "J", 1055.05585262),
        ("ga", "uT", 100.0),
        ("T", "ga", 10000.0),
        ("byte", "bit", 8.0),
        ("bit", "byte", 0.125),
        ("uk_acre", "m2", 4046.8564224),
        ("us_acre", "m2", 4046.0 + 13525426.0 / 15499969.0),
        ("Morgen", "m^2", 2500.0),
        ("ha", "ar", 100.0),
        ("ar", "m2", 100.0),
        ("GRT regton", "ft3", 100.0),
        ("MTON", "ft3", 40.0),
        ("tsp", "oz", 1.0 / 6.0),
        ("tspm", "ml", 5.0),
        ("tbs", "oz", 0.5),
        ("cup", "oz", 8.0),
        ("oz", "ml", 29.5735295625),
        ("l L lt", "cm3", 1000.0),
        ("pt us_pt", "cup", 2.0),
        ("uk_pt", "ml", 568.26125),
        ("qt", "pt", 2.0),
        ("uk_qt", "uk_pt", 2.0),
        ("gal", "qt", 4.0),
        ("uk_gal", "L", 4.54609),
        ("barrel", "gal", 42.0),
        ("bushel", "in3", 2150.42),
    ] {
        for name in names.split_ascii_whitespace() {
            assert!(symbols.insert(name.to_owned()));
            close(
                &single(&format!(r#"=CONVERT(1,"{name}","{to}")"#)),
                expected,
            );
        }
    }
    for (names, to, ratio) in [
        ("m", "cm", 100.0_f64),
        ("ft", "in", 12.0),
        ("in", "mm", 25.4),
        ("yd", "ft", 3.0),
        ("ly", "m", 9_460_730_472_580_800.0),
        ("mi", "ft", 5280.0),
        ("Nmi", "m", 1852.0),
        ("Pica Picapt picapt", "in", 1.0 / 72.0),
        ("pica", "in", 1.0 / 6.0),
        ("ang", "pm", 100.0),
    ] {
        for root in names.split_ascii_whitespace() {
            for (suffix, n) in [("2", 2), ("^2", 2), ("3", 3), ("^3", 3)] {
                let name = format!("{root}{suffix}");
                let source = format!(r#"=CONVERT(1,"{name}","{to}{n}")"#);
                assert!(symbols.insert(name));
                close(&single(&source), ratio.powi(n));
            }
        }
    }
    assert_eq!(symbols.len(), 163);
}

#[test]
fn prefixes_follow_symbol_precedence_and_cannot_be_chained() {
    for (prefix, exponent) in [
        ("Y", 24),
        ("Z", 21),
        ("E", 18),
        ("P", 15),
        ("T", 12),
        ("G", 9),
        ("M", 6),
        ("k", 3),
        ("h", 2),
        ("da", 1),
        ("e", 1),
        ("d", -1),
        ("c", -2),
        ("m", -3),
        ("u", -6),
        ("n", -9),
        ("p", -12),
        ("f", -15),
        ("a", -18),
        ("z", -21),
        ("y", -24),
    ] {
        let source = format!(r#"=CONVERT(1E{},"{prefix}m","m")"#, -exponent);
        close(&single(&source), 1.0);
    }
    for (n, prefix) in ["Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"]
        .into_iter()
        .enumerate()
    {
        let source = format!(r#"=CONVERT(1,"{prefix}byte","byte")"#);
        assert_eq!(single(&source), Number(1024.0_f64.powi(n as i32 + 1)));
    }
    assert_eq!(single(r#"=CONVERT(1,"kibit","bit")"#), Number(1024.0));
    close(&single(r#"=CONVERT(1,"matm","Pa")"#), 101.325);
    close(&single(r#"=CONVERT(1,"kly","ly")"#), 1000.0);
    close(&single(r#"=CONVERT(1,"mmHg","Pa")"#), 133.322);
    check_errors(&[
        (r#"=CONVERT(1,"Kig","kg")"#, "#N/A"),
        (r#"=CONVERT(1,"kkg","kg")"#, "#N/A"),
        (r#"=CONVERT(1,"Kibit","g")"#, "#N/A"),
    ]);
}
