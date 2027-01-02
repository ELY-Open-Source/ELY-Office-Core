use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, Document, PivotCache, PivotField, PivotForm,
    PivotFunction, PivotItem, PivotLayout, PivotMeasure, PivotReport, PivotSort, TableError,
};
use eoc_table::pivot::{self, Error, ItemKind, Report};
use eoc_table::workbook::new_workbook;

const RECORDS: [(&str, &str, &str, f64); 5] = [
    ("East", "a", "X", 1.),
    ("East", "b", "Y", 2.),
    ("West", "a", "X", 4.),
    ("West", "b", "X", 8.),
    ("West", "b", "Y", 16.),
];

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn key(s: &str) -> PivotItem {
    PivotItem::try_from(text(s)).unwrap()
}

fn cache() -> PivotCache {
    let rows = RECORDS.map(|(region, item, month, n)| {
        vec![text(region), text(item), text(month), Value::Number(n)]
    });
    PivotCache::new(["K", "P", "M", "N"].map(String::from).to_vec(), rows).unwrap()
}

fn measure(caption: &str, function: PivotFunction) -> PivotMeasure {
    PivotMeasure::new(3, function, caption)
}

fn texts() -> PivotReport {
    PivotReport {
        rows: Some("Rows".into()),
        columns: Some("Columns".into()),
        values: Some("Values".into()),
        grand_total: Some("Grand".into()),
        blank: Some("(blank)".into()),
        all: Some("(All)".into()),
        several: Some("(Several)".into()),
        subtotal: Some([String::new(), " Total".into()]),
        ..PivotReport::default()
    }
}

fn layout(document: &Document, form: PivotForm, top: bool) -> PivotLayout {
    let table = document.snapshot().unwrap().model().order()[0];
    let source = CellRange {
        table,
        first_row: 0,
        first_column: 0,
        row_count: 6,
        column_count: 4,
    };
    let anchor = CellAddress {
        table,
        row: 0,
        column: 6,
    };
    let mut layout = PivotLayout::new("P", source, anchor);
    for field in [0, 1] {
        layout.rows.push(PivotField {
            subtotal: true,
            subtotal_top: top,
            form,
            ..PivotField::new(field)
        });
    }
    layout.values.push(measure("Sum", PivotFunction::Sum));
    layout.report = Some(texts());
    layout
}

fn grid(report: &Report) -> Vec<String> {
    (0..report.range.row_count)
        .map(|row| {
            let cells = (0..report.range.column_count).map(|column| {
                match report.cell(row, column).unwrap() {
                    Value::Text(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Blank => String::new(),
                    other => panic!("{other:?}"),
                }
            });
            cells.collect::<Vec<_>>().join("|")
        })
        .collect()
}

#[test]
fn each_form_places_items_and_subtotals_as_its_own_rows_and_columns() {
    use PivotForm::{Compact, Outline, Tabular};
    let document = new_workbook().unwrap();
    for (form, top, expected) in [
        (
            Compact,
            true,
            &[
                "Rows|Sum", "East|3", "a|1", "b|2", "West|28", "a|4", "b|24", "Grand|31",
            ][..],
        ),
        (
            Compact,
            false,
            &[
                "Rows|Sum",
                "East|",
                "a|1",
                "b|2",
                "East Total|3",
                "West|",
                "a|4",
                "b|24",
                "West Total|28",
                "Grand|31",
            ],
        ),
        (
            Outline,
            true,
            &[
                "K|P|Sum",
                "East||3",
                "|a|1",
                "|b|2",
                "West||28",
                "|a|4",
                "|b|24",
                "Grand||31",
            ],
        ),
        (
            Tabular,
            true,
            &[
                "K|P|Sum",
                "East|a|1",
                "|b|2",
                "East Total||3",
                "West|a|4",
                "|b|24",
                "West Total||28",
                "Grand||31",
            ],
        ),
    ] {
        let mut layout = layout(&document, form, top);
        let report = pivot::summarize(&layout, &cache()).unwrap();
        assert_eq!(grid(&report), expected, "{form:?} {top}");
        assert_eq!(report.rows.last().unwrap().kind, ItemKind::GrandTotal);
        // Without the subtotal the group keeps its heading and loses only the numbers.
        layout.rows[0].subtotal = false;
        layout.column_grand_totals = false;
        let plain = grid(&pivot::summarize(&layout, &cache()).unwrap());
        let bare: Vec<_> = expected
            .iter()
            .filter(|line| !line.contains("Total") && !line.starts_with("Grand"))
            .map(
                |line| match line.strip_suffix("|3").or(line.strip_suffix("|28")) {
                    Some(rest) => format!("{rest}|"),
                    None => line.to_string(),
                },
            )
            .collect();
        assert_eq!(plain, bare, "{form:?} {top}");
    }
}

#[test]
fn columns_values_and_filters_have_the_headings_of_an_excel_report() {
    let document = new_workbook().unwrap();
    let mut layout = layout(&document, PivotForm::Compact, true);
    layout.rows.truncate(1);
    layout.columns.push(PivotField {
        subtotal: true,
        ..PivotField::new(2)
    });
    layout.pages.push(PivotField::new(1));
    assert_eq!(
        grid(&pivot::summarize(&layout, &cache()).unwrap()),
        [
            "P|(All)||",
            "|||",
            "Sum|Columns||",
            "Rows|X|Y|Grand",
            "East|1|2|3",
            "West|12|16|28",
            "Grand|13|18|31",
        ]
    );
    layout.values.push(measure("Count", PivotFunction::Count));
    layout.pages[0].include = Some(vec![key("b")]);
    layout.report.as_mut().unwrap().totals = vec![("Count".into(), "All counts".into())];
    let report = pivot::summarize(&layout, &cache()).unwrap();
    assert_eq!(
        grid(&report),
        [
            "P|b|||||",
            "||||||",
            "|Columns|||||",
            "|X||Y||Grand|All counts",
            "Rows|Sum|Count|Sum|Count|Sum|",
            "East|||2|1|2|1",
            "West|8|1|16|1|24|2",
            "Grand|8|1|18|2|26|3",
        ]
    );
    assert_eq!((report.first_data_row, report.first_data_column), (5, 1));
    assert_eq!(report.value(1, 2, 1), Some(&Value::Number(2.)));
    // Two column fields carry their names and a subtotal per value.
    layout.pages.clear();
    layout.rows[0].form = PivotForm::Tabular;
    layout.columns = [2, 1]
        .map(|field| PivotField {
            subtotal: true,
            form: PivotForm::Tabular,
            ..PivotField::new(field)
        })
        .to_vec();
    layout.row_grand_totals = false;
    layout.column_grand_totals = false;
    assert_eq!(
        grid(&pivot::summarize(&layout, &cache()).unwrap()),
        [
            "|M|P|Values|||||||",
            "|X||||X Sum|X Count|Y||Y Sum|Y Count",
            "|a||b||||b|||",
            "K|Sum|Count|Sum|Count|||Sum|Count||",
            "East|1|1|||1|1|2|1|2|1",
            "West|4|1|8|1|12|2|16|1|16|1",
        ]
    );
}

#[test]
fn several_values_without_columns_may_have_a_row_of_their_own() {
    let document = new_workbook().unwrap();
    let mut layout = layout(&document, PivotForm::Tabular, true);
    layout.rows.truncate(1);
    layout.values.push(measure("Count", PivotFunction::Count));
    let body = ["K|Sum|Count", "East|3|2", "West|28|3", "Grand|31|5"];
    let report = pivot::summarize(&layout, &cache()).unwrap();
    assert_eq!(grid(&report), body);
    layout.report.as_mut().unwrap().values_row = true;
    let report = pivot::summarize(&layout, &cache()).unwrap();
    assert_eq!(grid(&report)[0], "|Values|");
    assert_eq!(grid(&report)[1..], body);
}

#[test]
fn stored_and_descending_orders_decide_and_new_or_blank_items_come_last() {
    let document = new_workbook().unwrap();
    let mut layout = layout(&document, PivotForm::Compact, true);
    layout.rows.truncate(1);
    let labels = |layout: &PivotLayout, keys: &[&str]| {
        let rows = keys.iter().map(|&k| {
            let key = if k.is_empty() { Value::Blank } else { text(k) };
            vec![key, text("a"), text("X"), Value::Number(1.)]
        });
        let names = ["K", "P", "M", "N"].map(String::from).to_vec();
        let report = pivot::summarize(layout, &PivotCache::new(names, rows).unwrap()).unwrap();
        let grid = grid(&report);
        let rows = grid[1..grid.len() - 1].iter();
        rows.map(|line| line.split('|').next().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let keys = ["b", "", "d", "a", "c"];
    assert_eq!(labels(&layout, &keys), ["a", "b", "c", "d", "(blank)"]);
    layout.rows[0].sort = PivotSort::Descending;
    assert_eq!(labels(&layout, &keys), ["d", "c", "b", "a", "(blank)"]);
    layout.rows[0].sort = PivotSort::Manual;
    layout.rows[0].order = vec![key("c"), key("a"), key("z")];
    assert_eq!(labels(&layout, &keys), ["c", "a", "b", "d", "(blank)"]);
    layout.values.clear();
    assert_eq!(
        pivot::summarize(&layout, &cache()),
        Err(Error::Table(TableError::InvalidLayout))
    );
}

#[test]
fn a_formula_reads_only_the_totals_that_the_report_shows() {
    use eoc_model::CellValue;
    let document = new_workbook().unwrap();
    let mut layout = layout(&document, PivotForm::Compact, true);
    layout.columns.push(PivotField::new(2));
    let id = layout.anchor.table;
    let edited = document
        .edit(document.snapshot().unwrap().version(), |tx| {
            for (column, title) in ["K", "P", "M", "N"].into_iter().enumerate() {
                let at = CellAddress {
                    table: id,
                    row: 0,
                    column: column as u32,
                };
                eoc_table::edit::set_value(tx, at, CellValue::Text(title.into()))?;
            }
            for (row, (region, item, month, n)) in RECORDS.into_iter().enumerate() {
                let values = [region, item, month].map(|s| CellValue::Text(s.into()));
                for (column, value) in values.into_iter().chain([CellValue::Number(n)]).enumerate()
                {
                    let at = CellAddress {
                        table: id,
                        row: row as u32 + 1,
                        column: column as u32,
                    };
                    eoc_table::edit::set_value(tx, at, value)?;
                }
            }
            Ok(())
        })
        .unwrap();
    let snapshot = pivot::create(&document, &edited, layout).unwrap();
    let context = eoc_table::eval::Context {
        now: 0.0,
        seed: 1,
        cell_limit: 1000,
    };
    let at = CellAddress {
        table: id,
        row: 40,
        column: 0,
    };
    let missing = || Value::Error("#REF!".into());
    for (arguments, expected) in [
        ("\"N\",G1", Value::Number(31.)),
        ("\"sum\",G2", Value::Number(31.)),
        ("\"N\",G1,\"K\",\"west\"", Value::Number(28.)),
        ("\"N\",G1,\"P\",\"b\",\"K\",\"West\"", Value::Number(24.)),
        (
            "\"N\",G1,\"K\",\"West\",\"P\",\"b\",\"M\",\"X\"",
            Value::Number(8.),
        ),
        (
            "\"N\",G1,\"K\",\"West\",\"P\",\"a\",\"M\",\"Y\"",
            Value::Number(0.),
        ),
        ("\"N\",G1,\"M\",\"Y\"", Value::Number(18.)),
        ("\"N\",G1,\"P\",\"b\"", missing()),
        ("\"N\",G1,\"K\",\"North\"", missing()),
        ("\"Q\",G1", missing()),
        ("\"N\",A30", missing()),
        ("G1,\"West b\"", Value::Number(24.)),
    ] {
        let source = format!("=GETPIVOTDATA({arguments})");
        let output = eoc_table::eval::evaluate(
            &eoc_table::formula::parse(&source).unwrap(),
            at,
            snapshot.model(),
            &context,
            |_| Ok(Value::Blank),
            |_| None,
            |_| Ok(Vec::new()),
        )
        .unwrap();
        assert_eq!(output.values, [expected], "{source}");
    }
}
