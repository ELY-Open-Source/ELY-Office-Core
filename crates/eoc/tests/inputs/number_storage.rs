use super::*;
use eoc::model::{CalculatedValue as Value, CellAddress, CellValue, Document};
use eoc::table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::Context,
    format::{FormatError, Locale, display, number_text, parse_number},
    workbook::table,
};

const OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const RAW: [(&str, f64); 6] = [
    ("1234567890123456", 1_234_567_890_123_456.),
    ("1.2345678901234567", 1.234_567_890_123_456_7),
    ("-0.0000", -0.),
    ("1.0000E-310", 1e-310),
    ("2.2250738585072014E-308", f64::MIN_POSITIVE),
    ("0.12500", 0.125),
];
const IDS: [&str; 2] = ["12345678901234567890", "00012345678901234567"];
const ENTRIES: [(&str, Locale, f64); 10] = [
    (RAW[0].0, Locale::EnUs, 1_234_567_890_123_450.),
    (RAW[1].0, Locale::EnUs, 1.234_567_890_123_45),
    (RAW[2].0, Locale::EnUs, 0.),
    (RAW[3].0, Locale::EnUs, 0.),
    ("1E-307", Locale::EnUs, 1e-307),
    ("12,50 %", Locale::DeDe, 0.125),
    ("1.234.567,50", Locale::DeDe, 1_234_567.5),
    ("1,23,45,678.25", Locale::EnIn, 12_345_678.25),
    ("1\u{202f}234,5", Locale::FrFr, 1_234.5),
    ("1,234.5", Locale::EnUs, 1_234.5),
];
const FORMULAS: [(&str, f64); 10] = [
    ("=A1-A2", 6.),
    ("=B1", RAW[1].1),
    ("=C1", 0.),
    ("=D1*1E300", 0.),
    ("=E1", f64::MIN_POSITIVE),
    ("=F1+F2", 0.25),
    ("=LEN(G1)", 20.),
    ("=LEN(H1)", 20.),
    ("=I2-J2", 0.),
    ("=G2-H2", -11_111_110.75),
];

fn path(format: FileFormat) -> &'static str {
    match format {
        Xlsx(_) => "xl/worksheets/sheet1.xml",
        Ods(_) => "content.xml",
        _ => unreachable!(),
    }
}

fn fixture(format: FileFormat) -> Result<(Vec<u8>, String)> {
    let mut session = Session::default();
    let id = session.create(format)?;
    let blank = session.encode(&session.document(id)?.snapshot()?, SaveTarget::NewFile)?;
    let path = path(format);
    let xml = part(&blank, path)?;
    let mut cells = String::new();
    let xml = match format {
        Xlsx(_) => {
            for (column, (raw, _)) in RAW.into_iter().enumerate() {
                let letter = char::from(b'A' + column as u8);
                cells.push_str(&format!(r#"<c r="{letter}1" t="n"><v>{raw}</v></c>"#));
            }
            for (address, value) in ["G1", "H1"].into_iter().zip(IDS) {
                cells.push_str(&format!(
                    r#"<c r="{address}" t="inlineStr"><is><t>{value}</t></is></c>"#
                ));
            }
            xml.replace(
                "<sheetData/>",
                &format!(r#"<sheetData><row r="1">{cells}</row></sheetData>"#),
            )
        }
        Ods(_) => {
            for (column, (raw, _)) in RAW.into_iter().enumerate() {
                let (kind, shown) = match column {
                    1 => ("float", "1,23456789012346"),
                    5 => ("percentage", "12,50%"),
                    _ => ("float", raw),
                };
                cells.push_str(&format!(r#"<table:table-cell office:value-type="{kind}" office:value="{raw}"><text:p>{shown}</text:p></table:table-cell>"#));
            }
            for value in IDS {
                cells.push_str(&format!(r#"<table:table-cell office:value-type="string"><text:p>{value}</text:p></table:table-cell>"#));
            }
            xml.replace("<table:table-cell/>", &cells)
        }
        _ => unreachable!(),
    };
    assert!(xml.contains(&cells));
    Ok((with_parts(&blank, &[(path, xml.as_bytes())])?, cells))
}

fn at(s: &Snapshot, row: u32, column: usize) -> CellAddress {
    CellAddress {
        table: s.model().order()[0],
        row,
        column: column as u32,
    }
}

fn number(value: CellValue, expected: f64) {
    let CellValue::Number(n) = value else {
        panic!("{value:?}")
    };
    assert_eq!(n.to_bits(), expected.to_bits(), "{n:e} {expected:e}");
}

fn check_original(s: &Snapshot) -> Result<()> {
    let grid = table(s.model(), s.model().order()[0])?;
    assert!(s.model().calculation_settings().full_precision);
    for (column, (token, expected)) in RAW.into_iter().enumerate() {
        number(grid.value(0, column as u32), expected);
        assert_eq!(grid.cell(0, column as u32).unwrap().text, token);
    }
    for (offset, id) in IDS.into_iter().enumerate() {
        assert_eq!(grid.value(0, 6 + offset as u32), CellValue::Text(id.into()));
    }
    Ok(())
}

fn check_rows(s: &Snapshot, confirmed: bool) -> Result<()> {
    check_original(s)?;
    let grid = table(s.model(), s.model().order()[0])?;
    for (column, (_, _, expected)) in ENTRIES.into_iter().enumerate() {
        number(grid.value(1, column as u32), expected);
    }
    number(grid.value(1, 10), -0.);
    number(grid.value(1, 11), 1e-310);
    assert_eq!(grid.value(1, 12), CellValue::Text(IDS[1].into()));
    for (column, (formula, expected)) in FORMULAS.into_iter().enumerate() {
        let cell = at(s, 2, column);
        assert_eq!(grid.formula(2, column as u32), Some(formula));
        let result = if confirmed {
            s.confirmed_result(cell)
        } else {
            assert_eq!(s.confirmed_result(cell), None);
            s.model().formula_cache(cell)
        };
        let Some(Value::Number(n)) = result else {
            panic!("{formula} {result:?}")
        };
        assert_eq!(n.to_bits(), expected.to_bits(), "{formula}");
    }
    Ok(())
}

fn rebuild(doc: &Document, s: &Snapshot) -> Result<Snapshot> {
    let report = Calculator::default()
        .calculate(
            doc,
            s.version(),
            Command::Rebuild,
            Context {
                now: 45_030.25,
                seed: 11,
                cell_limit: 128,
            },
        )
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    assert!(report.snapshot.pending_formulas().next().is_none());
    check_rows(&report.snapshot, true)?;
    Ok(report.snapshot)
}

fn stored_numbers(xml: &str, format: FileFormat) {
    let doc = roxmltree::Document::parse(xml).unwrap();
    let xlsx = matches!(format, Xlsx(_));
    let ns = if xlsx {
        doc.root_element().tag_name().namespace().unwrap()
    } else {
        TABLE
    };
    let row = if xlsx { "row" } else { "table-row" };
    let cell = if xlsx { "c" } else { "table-cell" };
    let mut rows = doc
        .descendants()
        .filter(|n| n.has_tag_name((ns, row)))
        .skip(1);
    for formula in [false, true] {
        let row = rows.next().unwrap();
        let mut cells = row.children().filter(|n| n.has_tag_name((ns, cell)));
        for ((_, _, entry), (_, result)) in ENTRIES.into_iter().zip(FORMULAS) {
            let node = cells.next().unwrap();
            let raw = if xlsx {
                assert_eq!(node.attribute("t").unwrap_or("n"), "n");
                assert_eq!(node.children().any(|n| n.has_tag_name((ns, "f"))), formula);
                node.children()
                    .find(|n| n.has_tag_name((ns, "v")))
                    .unwrap()
                    .text()
                    .unwrap()
            } else {
                assert_eq!(node.attribute((OFFICE, "value-type")), Some("float"));
                assert_eq!(node.has_attribute((TABLE, "formula")), formula);
                node.attribute((OFFICE, "value")).unwrap()
            };
            let expected = if formula { result } else { entry };
            assert_eq!(raw.parse::<f64>().unwrap().to_bits(), expected.to_bits());
        }
    }
}

#[test]
fn xml_storage_entry_display_and_formula_results_are_distinct_in_all_sheet_formats() -> Result<()> {
    assert_eq!(
        number_text(RAW[1].1, Locale::DeDe).unwrap(),
        "1,23456789012346"
    );
    assert!(RAW[3].1.is_subnormal());
    for format in formats().filter(|f| f.app() == Table) {
        let (source, original) = fixture(format)?;
        let mut session = Session::default();
        let id = session.open_bytes(&source)?;
        let doc = session.document(id)?;
        let base = doc.snapshot()?;
        check_original(&base)?;
        let unrelated = doc.edit(base.version(), |tx| {
            set_value(tx, at(&base, 0, 8), CellValue::Number(42.))
        })?;
        let untouched = session.encode(&unrelated, SaveTarget::NewFile)?;
        assert!(part(&untouched, path(format))?.contains(&original));
        session.close(id)?;

        let id = session.open_bytes(&untouched)?;
        let doc = session.document(id)?;
        let loaded = doc.snapshot()?;
        check_original(&loaded)?;
        let entered = doc.edit(loaded.version(), |tx| {
            for (column, (raw, locale, expected)) in ENTRIES.into_iter().enumerate() {
                let n = parse_number(raw, locale).unwrap();
                assert_eq!(n.to_bits(), expected.to_bits(), "{raw}");
                set_value(tx, at(&loaded, 1, column), CellValue::Number(n))?;
            }
            set_value(tx, at(&loaded, 1, 10), CellValue::Number(-0.))?;
            set_value(tx, at(&loaded, 1, 11), CellValue::Number(1e-310))?;
            set_value(tx, at(&loaded, 1, 12), CellValue::Text(IDS[1].into()))?;
            for (column, (formula, _)) in FORMULAS.into_iter().enumerate() {
                set_value(
                    tx,
                    at(&loaded, 2, column),
                    CellValue::Formula(formula.into()),
                )?;
            }
            Ok(())
        })?;
        let ready = rebuild(doc, &entered)?;
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        let xml = part(&bytes, path(format))?;
        assert!(xml.contains(&original));
        stored_numbers(&xml, format);
        session.close(id)?;
        let id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(format));
        let doc = session.document(id)?;
        let reopened = doc.snapshot()?;
        check_rows(&reopened, false)?;
        let recalculated = rebuild(doc, &reopened)?;
        let saved = session.encode(&recalculated, SaveTarget::NewFile)?;
        assert_eq!(part(&saved, path(format))?, xml);
    }
    Ok(())
}

#[test]
fn localized_percent_and_grouping_affect_display_but_not_the_native_decimal_token() -> Result<()> {
    for format in formats().filter(|f| f.app() == Table) {
        let mut session = Session::default();
        let id = session.create(format)?;
        let doc = session.document(id)?;
        let initial = doc.snapshot()?;
        let cases = [
            ("12,50 %", "0.00%", 0.125, "12,50%", "12.50%"),
            (
                "1.234.567,50",
                "#,##0.00",
                1_234_567.5,
                "1.234.567,50",
                "1,234,567.50",
            ),
        ];
        let entered = doc.edit(initial.version(), |tx| {
            for (column, (raw, code, expected, _, _)) in cases.into_iter().enumerate() {
                let cell = at(&initial, 0, column);
                let n = parse_number(raw, Locale::DeDe).unwrap();
                assert_eq!(n, expected);
                set_value(tx, cell, CellValue::Number(n))?;
                set_number_format(tx, cell, Some(code.into()))?;
            }
            Ok(())
        })?;
        let bytes = session.encode(&entered, SaveTarget::NewFile)?;
        let native = part(&bytes, path(format))?;
        let xml = roxmltree::Document::parse(&native).unwrap();
        let ns = xml.root_element().tag_name().namespace().unwrap();
        let tokens: Vec<_> = xml
            .descendants()
            .filter_map(|node| match format {
                Xlsx(_) if node.has_tag_name((ns, "v")) => node.text(),
                Ods(_) if node.has_tag_name((TABLE, "table-cell")) => {
                    node.attribute((OFFICE, "value"))
                }
                _ => None,
            })
            .collect();
        assert_eq!(tokens, ["0.125", "1234567.5"]);
        let (package, reopened) = Package::open(&bytes)?;
        assert_eq!(package.input(), Input::Document(format));
        let s = reopened.snapshot()?;
        let grid = table(s.model(), s.model().order()[0])?;
        for (column, (_, code, expected, de, en)) in cases.into_iter().enumerate() {
            number(grid.value(0, column as u32), expected);
            assert_eq!(grid.number_format(0, column as u32), Some(code));
            for (locale, shown) in [(Locale::DeDe, de), (Locale::EnUs, en)] {
                let system = s.model().calculation_settings().date_system;
                assert_eq!(
                    display(&Value::Number(expected), code, locale, system).unwrap(),
                    shown
                );
            }
        }
    }
    Ok(())
}

#[test]
fn localized_or_nonfinite_xml_is_rejected_and_invalid_numeric_edits_are_atomic() -> Result<()> {
    assert_eq!(
        parse_number("1,23", Locale::EnUs),
        Err(FormatError::InvalidNumber)
    );
    assert_eq!(
        parse_number("1E309", Locale::EnUs),
        Err(FormatError::Overflow)
    );
    for format in formats().filter(|f| f.app() == Table) {
        let (source, _) = fixture(format)?;
        let path = path(format);
        let xml = part(&source, path)?;
        for invalid in ["1,234.5", "12,5%", "1E309", "NaN"] {
            let bad = xml.replacen(RAW[0].0, invalid, 1);
            let bytes = with_parts(&source, &[(path, bad.as_bytes())])?;
            assert!(
                matches!(Package::open(&bytes), Err(Error::InvalidXml)),
                "{format:?} {invalid}"
            );
        }
        let (_, doc) = Package::open(&source)?;
        let base = doc.snapshot()?;
        for value in [f64::INFINITY, f64::NAN] {
            let invalid = at(&base, 1, 1);
            let result = doc.edit(base.version(), |tx| {
                set_value(tx, at(&base, 0, 0), CellValue::Number(0.))?;
                set_value(tx, invalid, CellValue::Number(value))
            });
            assert_eq!(result.err(), Some(ModelError::InvalidNumber(invalid)));
            let after = doc.snapshot()?;
            assert_eq!(after.version(), base.version());
            check_original(&after)?;
        }
    }
    Ok(())
}
