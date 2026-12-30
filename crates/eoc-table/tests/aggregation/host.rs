use eoc_model::{Document, ObjectId, Snapshot};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::set_value,
};

use super::*;

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn calculate(doc: &Document) -> Snapshot {
    let report = Calculator::default()
        .calculate(doc, doc.snapshot().unwrap().version(), Command::Full, CLOCK)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report.snapshot
}

#[test]
fn independent_session_values_keep_the_exact_date_error_text_and_sum_on_a_new_calculation() {
    // b5ba82aa independent.rs:97–115 and tests/scripts/ooxml.py:161–173.
    let formulas = [
        ("=H1*H2", Number(35.)),
        ("=H1/3", Number(7. / 3.)),
        ("=DATE(2024,2,29)", Number(45_351.)),
        ("=1/0", Error("#DIV/0!".into())),
        (r#"="Ely"&"-"&TEXT(H1,"0")"#, Value::Text("Ely-7".into())),
        ("=SUM(H1:H2)", Number(12.)),
    ];
    let entries = [(0, 7, V::Number(7.)), (1, 7, V::Number(5.))]
        .into_iter()
        .chain(
            formulas
                .iter()
                .enumerate()
                .map(|(i, (source, _))| (i as u32 + 2, 7, V::Formula((*source).into()))),
        );
    let doc = Document::new(book(entries)).unwrap();
    let initial = calculate(&doc);
    let id = initial.model().order()[0];
    let h9 = cell(id, 8, 7);
    doc.edit(initial.version(), |tx| {
        set_value(tx, h9, V::Formula("=H3+1".into()))
    })
    .unwrap();
    let later = calculate(&doc);
    for snapshot in [&initial, &later] {
        let sheet = table(snapshot.model(), id).unwrap();
        for (i, (source, expected)) in formulas.iter().enumerate() {
            let at = cell(id, i as u32 + 2, 7);
            assert_eq!(sheet.formula(at.row, at.column), Some(*source));
            let value = snapshot.confirmed_result(at).unwrap();
            if let (4, Number(n)) = (at.row + 1, value) {
                assert!((n - 7. / 3.).abs() <= 1e-12);
            } else {
                assert_eq!(value, expected, "{source}");
            }
        }
    }
    assert_eq!(initial.confirmed_result(h9), None);
    assert_eq!(later.confirmed_result(h9), Some(&Number(36.)));
}

#[test]
fn dashboard_uses_the_first_matching_sale_for_each_maximum_in_two_thousand_rows() {
    // b5ba82aa tests/perf/sheets.py:69–100, with independently calculated maxima and positions.
    let expected = [
        ("Desk", 10_972.5, 246., 46_347., "November"),
        ("Chair", 11_322., 125., 46_273., "September"),
        ("Lamp", 11_673.5, 4., 46_199., "June"),
        ("Shelf", 12_027., 483., 46_320., "October"),
        ("Monitor", 12_382.5, 362., 46_246., "August"),
        ("Cable", 12_740., 241., 46_172., "May"),
    ];
    let entries = (2_u32..=2001).flat_map(|r| {
        let k = 7919 * r + 1;
        let row = r - 1;
        [
            (row, 0, V::Number(f64::from(46_023 + k % 365))),
            (
                row,
                1,
                text(["North", "South", "East", "West"][(k % 4) as usize]),
            ),
            (row, 2, text(expected[(k % 6) as usize].0)),
            (row, 3, V::Number(f64::from(1 + k % 40))),
            (row, 4, V::Number(19.5 + f64::from(k % 300))),
            (row, 5, V::Formula(format!("=D{r}*E{r}"))),
        ]
    });
    let mut model = book(entries);
    let sales = model.order()[0];
    let mut info = model.sheet(sales).unwrap().clone();
    info.name = "Sales".into();
    model.set_sheet(sales, info.clone()).unwrap();
    let mut summary = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for (i, &(product, ..)) in expected.iter().enumerate() {
        let r = i as u32 + 9;
        summary.set_value(r - 1, 0, text(product)).unwrap();
        let max = format!("_xlfn.MAXIFS(Sales!$F$2:$F$2001,Sales!$C$2:$C$2001,A{r})");
        let position = format!("MATCH({max},Sales!$F$2:$F$2001,0)");
        let day = format!("INDEX(Sales!$A$2:$A$2001,{position})");
        let month = format!(r#"TEXT({day},"mmmm")"#);
        for (col, expression) in [month, max, position, day].into_iter().enumerate() {
            summary
                .set_value(r - 1, col as u32 + 3, V::Formula(format!("={expression}")))
                .unwrap();
        }
    }
    let dashboard = model.insert(Object::Table(summary)).unwrap();
    info.name = "Dashboard".into();
    model.set_sheet(dashboard, info).unwrap();
    model.move_to(dashboard, 0).unwrap();
    let snapshot = calculate(&Document::new(model).unwrap());
    for (i, &(product, max, position, day, month)) in expected.iter().enumerate() {
        let row = i as u32 + 8;
        let results = [
            Value::Text(month.into()),
            Number(max),
            Number(position),
            Number(day),
        ];
        for (j, value) in results.iter().enumerate() {
            let at = cell(dashboard, row, j as u32 + 3);
            assert_eq!(
                snapshot.confirmed_result(at),
                Some(value),
                "{product} {at:?}"
            );
        }
        let first = cell(sales, position as u32, 5);
        assert_eq!(snapshot.confirmed_result(first), Some(&Number(max)));
        assert_eq!(
            table(snapshot.model(), sales).unwrap().value(first.row, 2),
            text(product)
        );
    }
}
