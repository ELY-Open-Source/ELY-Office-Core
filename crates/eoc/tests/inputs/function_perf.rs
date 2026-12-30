#[path = "../../../eoc-table/tests/functions_perf/fixture.rs"]
mod fixture;

use super::*;
use eoc::model::{CellRange, CellValue, Document};
use eoc::table::{
    calculation::{Calculator, Command},
    workbook::{add_sheet, rename_sheet, table},
};
use fixture::{Book, CONTEXT, SORT, UNIQUE, cell, sheets};

fn install(document: &Document, rows: u32) -> Result<()> {
    let before = document.snapshot()?;
    let data = before.model().order()[0];
    let (source, formulas, amounts) = sheets(rows, 0);
    document.edit(before.version(), |tx| {
        rename_sheet(tx, data, "Data")?;
        let calc = add_sheet(tx, "Calc")?;
        tx.replace(data, Object::Table(source))?;
        tx.replace(calc, Object::Table(formulas))?;
        tx.set_defined_name(amounts)
    })?;
    Ok(())
}

fn calculate_scalars(book: &Book<'_>, first: u32) -> Snapshot {
    let mut calculator = Calculator::default();
    let mut snapshot = book.document.snapshot().unwrap();
    // Calculate the source column before its whole-range aggregates. D1 and E1 stay pending.
    for (table, first_column, column_count, row_count, count) in [
        (book.data, 5, 1, book.rows, book.rows),
        (book.calc, 0, 3, book.rows + 1, book.rows + 17),
    ] {
        let area = CellRange {
            table,
            first_row: 0,
            first_column,
            row_count,
            column_count,
        };
        let report = calculator
            .calculate(
                book.document,
                snapshot.version(),
                Command::Range(area),
                CONTEXT,
            )
            .unwrap();
        assert!(
            report.failures.is_empty(),
            "{:?}",
            report.failures.first_key_value()
        );
        assert!(report.cycles.is_empty());
        assert_eq!(report.evaluated.len(), count as usize);
        snapshot = report.snapshot;
    }
    let pending = [cell(book.calc, 0, 3), cell(book.calc, 0, 4)];
    assert!(calculator.pending().iter().copied().eq(pending));
    assert!(snapshot.pending_formulas().eq(pending));
    assert!(snapshot.spills().next().is_none());
    book.check_scalars(first, |at| snapshot.confirmed_result(at));
    snapshot
}

fn check_xml_cells(xml: &str, count: u32, checks: &[(&str, Option<&str>, Option<&str>)]) {
    let document = roxmltree::Document::parse(xml).unwrap();
    let mut formulas = 0;
    let mut checked = 0;
    for node in document.descendants().filter(|n| n.has_tag_name("c")) {
        let coordinate = node.attribute("r").unwrap();
        let field = |name: &str| {
            node.children()
                .find(|n| n.has_tag_name(name))
                .and_then(|n| n.text())
        };
        let formula = field("f");
        let value = field("v");
        if formula.is_some() {
            formulas += 1;
            if matches!(coordinate, "D1" | "E1") {
                assert!(value.is_none());
            } else {
                assert!(value.is_some(), "{coordinate}");
            }
        }
        if let Some((_, source, cached)) = checks.iter().find(|(at, _, _)| *at == coordinate) {
            assert_eq!(formula, *source, "{coordinate}");
            assert_eq!(value, *cached, "{coordinate}");
            checked += 1;
        }
    }
    assert_eq!(formulas, count);
    assert_eq!(checked, checks.len());
}

fn check_parts(bytes: &[u8], rows: u32, round: u32) -> Result<()> {
    let xml = part(bytes, "xl/workbook.xml")?;
    let workbook = roxmltree::Document::parse(&xml).unwrap();
    let names = workbook
        .descendants()
        .filter(|n| n.has_tag_name("sheet"))
        .map(|n| n.attribute("name").unwrap())
        .collect::<Vec<_>>();
    assert_eq!(names, ["Data", "Calc"]);
    let name = workbook
        .descendants()
        .find(|n| n.has_tag_name("definedName") && n.attribute("name") == Some("Amounts"))
        .unwrap();
    assert!(name.attribute("localSheetId").is_none());
    assert_eq!(name.text().unwrap(), format!("Data!$F$1:$F${rows}"));
    let calc = workbook
        .descendants()
        .find(|n| n.has_tag_name("calcPr"))
        .unwrap();
    assert!(matches!(
        calc.attribute("fullCalcOnLoad"),
        Some("1" | "true")
    ));

    let (amount, formatted, dot) = match (rows, round) {
        (500, 1) => ("-1159", "-1,244", "1378880"),
        (500, 2) => ("1160", "1,075", "1378900"),
        (500, 3) => ("-1161", "-1,246", "1378920"),
        (20_000, 3) => ("-1161", "-10,996", "54379920"),
        _ => unreachable!(),
    };
    let first = 1000 + round;
    check_xml_cells(
        &part(bytes, "xl/worksheets/sheet1.xml")?,
        rows,
        &[
            ("A1", None, Some(&first.to_string())),
            ("F1", Some("SUM(A1:E1)*IF(MOD(A1,2)=0,1,-1)"), Some(amount)),
            ("H1", None, Some(&round.to_string())),
            (
                &format!("F{rows}"),
                Some(&format!("SUM(A{rows}:E{rows})*IF(MOD(A{rows},2)=0,1,-1)")),
                Some("130"),
            ),
        ],
    );
    let last = if rows == 500 { "12385" } else { "495010" };
    check_xml_cells(
        &part(bytes, "xl/worksheets/sheet2.xml")?,
        rows + 19,
        &[
            ("A1", Some("Data!A1*2"), Some(&(first * 2).to_string())),
            (
                "A8",
                Some(r##"TEXT(SUM(Amounts),"#,##0")"##),
                Some(formatted),
            ),
            (
                "A15",
                Some("SUM(OFFSET(Data!$A$1,0,0,10,1))"),
                Some(&(first + 378).to_string()),
            ),
            ("A16", Some(r#"INDIRECT("Data!B2")"#), Some("27")),
            (
                &format!("B{rows}"),
                Some(&format!("B{}+Data!B{rows}*0.5", rows - 1)),
                Some(last),
            ),
            (
                &format!("C{}", rows + 1),
                Some(&format!("SUM(Data!$A$1:$A${rows}*Data!$B$1:$B${rows})")),
                Some(dot),
            ),
            ("D1", Some(&SORT[1..]), None),
            ("E1", Some(&UNIQUE[1..]), None),
        ],
    );
    Ok(())
}

fn check_loaded(book: &Book<'_>, round: u32) -> Result<()> {
    let snapshot = book.document.snapshot()?;
    let model = snapshot.model();
    let data = table(model, book.data)?;
    let calc = table(model, book.calc)?;
    assert_eq!(data.value(0, 0), CellValue::Number(f64::from(1000 + round)));
    assert_eq!(data.value(0, 7), CellValue::Number(f64::from(round)));
    assert_eq!(
        model.defined_name(None, "Amounts").unwrap().formula,
        format!("=Data!$F$1:$F${}", book.rows)
    );
    book.check_scalars(1000 + round, |at| {
        assert!(snapshot.confirmed_result(at).is_none(), "{at:?}");
        model.formula_cache(at)
    });
    for (column, source) in [(3, SORT), (4, UNIQUE)] {
        let anchor = cell(book.calc, 0, column);
        assert_eq!(calc.formula(0, column), Some(source));
        assert!(model.formula_cache(anchor).is_none());
        assert!(snapshot.spill(anchor).is_none());
        assert_eq!(calc.value(1, column), CellValue::Blank);
    }
    Ok(())
}

fn round_trip(class: Conformance, rows: u32, rounds: std::ops::RangeInclusive<u32>) -> Result<()> {
    let mut session = Session::default();
    let mut id = session.create(Xlsx(class))?;
    install(session.document(id)?, rows)?;
    for round in rounds {
        let book = Book::open(session.document(id)?, rows);
        book.edit(&book.document.snapshot()?, round);
        let ready = calculate_scalars(&book, 1000 + round);
        let bytes = session.encode(&ready, SaveTarget::NewFile)?;
        session.close(id)?;
        check_parts(&bytes, rows, round)?;
        id = session.open_bytes(&bytes)?;
        assert_eq!(session.input(id)?, Input::Document(Xlsx(class)));
        check_loaded(&Book::open(session.document(id)?, rows), round)?;
    }
    let book = Book::open(session.document(id)?, rows);
    let mut calculator = Calculator::default();
    let full = book.calculate(&mut calculator, Command::Full);
    book.check_values(&full, 1003);
    let encoded = session.encode(&full, SaveTarget::NewFile)?;
    let (_, reopened) = Package::open(&encoded)?;
    let copy = Book::open(&reopened, rows);
    let saved = reopened.snapshot()?;
    let restored = table(saved.model(), copy.calc)?;
    for column in [3, 4] {
        let at = cell(book.calc, 0, column);
        let span = full.spill(at).unwrap();
        let expected = CellRange {
            table: copy.calc,
            ..span
        };
        assert_eq!(
            restored.formula_region(0, column).unwrap().range(copy.calc),
            expected
        );
        for row in 0..span.row_count {
            assert_eq!(
                saved.model().formula_cache(cell(copy.calc, row, column)),
                full.confirmed_result(cell(book.calc, row, column))
            );
        }
    }
    let refreshed = copy.calculate(&mut Calculator::default(), Command::Full);
    copy.check_values(&refreshed, 1003);
    let after = book.document.snapshot()?;
    assert_eq!(after.version(), full.version());
    assert!(after.spills().eq(full.spills()));
    if rows == 500 {
        book.edit(&after, 2);
        let changed = book.calculate(&mut calculator, Command::Edit);
        book.check_values(&changed, 1002);
    }
    Ok(())
}

#[test]
fn perf10_small_xlsx_three_edits_cache_reopen_and_full_recalculation() -> Result<()> {
    for class in [Strict, Transitional] {
        round_trip(class, 500, 1..=3)?;
    }
    Ok(())
}

#[test]
fn perf10_big_xlsx_preserves_the_twenty_thousand_row_ranges_and_chain() -> Result<()> {
    round_trip(Transitional, 20_000, 3..=3)
}
