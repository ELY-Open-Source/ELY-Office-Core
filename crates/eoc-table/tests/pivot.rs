use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    AutoFilter, CalculatedValue as Value, CellAddress as Address, CellRange, CellValue, Document,
    ModelError, Object, ObjectId, PivotAxis, PivotCache, PivotField, PivotFunction as F,
    PivotGroup, PivotItem, PivotLayout, PivotMeasure, PivotPeriod, Snapshot, StructuredColumn,
    StructuredTable, Table, TableError, TableTotal,
};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::edit::{merge, set_number_format, set_value};
use eoc_table::eval::Context;
use eoc_table::format::DateSystem;
use eoc_table::pivot::{self, Error, ItemKind, Status};
use eoc_table::workbook::{add_sheet, new_workbook, table};

fn addr(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn area(first: Address, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table: first.table,
        first_row: first.row,
        first_column: first.column,
        row_count: rows,
        column_count: columns,
    }
}

fn source_id(doc: &Document) -> ObjectId {
    doc.snapshot().unwrap().model().order()[0]
}

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn item(value: Value) -> PivotItem {
    PivotItem::try_from(value).unwrap()
}

fn measure(field: u32, function: F, caption: &str) -> PivotMeasure {
    PivotMeasure::new(field, function, caption)
}

fn change(
    doc: &Document,
    id: ObjectId,
    entries: impl IntoIterator<Item = (u32, u32, CellValue)>,
) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        for (row, column, value) in entries {
            set_value(tx, addr(id, row, column), value)?;
        }
        Ok(())
    })
    .unwrap()
}

fn alter(doc: &Document, id: ObjectId, edit: impl FnOnce(&mut Table)) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        let mut next = table(tx.model(), id)?.clone();
        edit(&mut next);
        tx.replace(id, Object::Table(next))
    })
    .unwrap()
}

fn sample() -> (Document, PivotLayout) {
    let doc = new_workbook().unwrap();
    let id = source_id(&doc);
    change(
        &doc,
        id,
        [
            (0, 0, CellValue::Text("K".into())),
            (0, 1, CellValue::Text("N".into())),
            (1, 0, CellValue::Text("A".into())),
            (1, 1, CellValue::Number(4.)),
            (2, 0, CellValue::Text("B".into())),
            (2, 1, CellValue::Number(3.)),
            (3, 0, CellValue::Text("A".into())),
            (3, 1, CellValue::Number(2.)),
        ],
    );
    let mut layout = PivotLayout::new("Pivot", area(addr(id, 0, 0), 4, 2), addr(id, 0, 4));
    layout.rows.push(PivotField::new(0));
    layout.values.push(measure(1, F::Sum, "N"));
    (doc, layout)
}

fn value(snapshot: &Snapshot, first: Address, row: u32, column: u32) -> CellValue {
    table(snapshot.model(), first.table)
        .unwrap()
        .value(first.row + row, first.column + column)
}

#[test]
fn create_edit_reorder_refresh_delete_and_undo_preserve_the_source_and_the_old_snapshot() {
    let (doc, layout) = sample();
    let first = layout.anchor;
    let id = first.table;
    let base = doc.snapshot().unwrap();
    assert_eq!(pivot::fields(&base, layout.source).unwrap(), ["K", "N"]);
    let created = pivot::create(&doc, &base, layout.clone()).unwrap();
    let saved = pivot::get(&created, first).unwrap();
    assert_eq!(saved.layout.source, layout.source);
    assert_eq!(saved.output, area(first, 4, 2));
    assert_eq!(saved.cache.position("k"), Some(0));
    assert_eq!(saved.cache.position("Z"), None);
    assert_eq!(saved.cache.value(2, 1), Some(Value::Number(2.)));
    assert_eq!(pivot::status(&created, first), Ok(Status::Current));
    assert_eq!(value(&created, first, 0, 0), CellValue::Text("K".into()));
    assert_eq!(value(&created, first, 1, 0), CellValue::Text("A".into()));
    for (r, n) in [(1, 6.), (2, 3.), (3, 9.)] {
        assert_eq!(value(&created, first, r, 1), CellValue::Number(n));
    }
    assert!(
        doc.edit(created.version(), |tx| {
            set_value(tx, addr(id, 1, 5), CellValue::Number(7.))
        })
        .is_err()
    );
    let outside = change(&doc, id, [(8, 8, CellValue::Boolean(true))]);
    assert_eq!(pivot::status(&outside, first), Ok(Status::Current));
    let edited = change(&doc, id, [(1, 1, CellValue::Number(8.))]);
    assert_eq!(
        pivot::status(&edited, first),
        Ok(Status::SourceChanged(addr(id, 1, 1)))
    );
    assert!(matches!(
        pivot::refresh(&doc, &created, first),
        Err(Error::Model(ModelError::StaleRevision { .. }))
    ));
    let mut view = layout.clone();
    view.place(0, PivotAxis::Columns, 0).unwrap();
    assert!(view.rows.is_empty());
    let reordered = pivot::update(&doc, &edited, view).unwrap();
    assert!(Arc::ptr_eq(
        &saved.cache,
        &pivot::get(&reordered, first).unwrap().cache
    ));
    // Without row fields the first column is kept for the name of the value.
    assert_eq!(value(&reordered, first, 2, 0), CellValue::Blank);
    assert_eq!(value(&reordered, first, 2, 1), CellValue::Number(6.));
    assert_eq!(value(&reordered, first, 3, 1), CellValue::Blank);
    assert_eq!(
        pivot::status(&reordered, first),
        Ok(Status::SourceChanged(addr(id, 1, 1)))
    );
    let refreshed = pivot::refresh(&doc, &reordered, first).unwrap();
    assert_eq!(value(&refreshed, first, 2, 1), CellValue::Number(10.));
    assert_eq!(value(&refreshed, first, 2, 3), CellValue::Number(13.));
    assert_eq!(pivot::status(&refreshed, first), Ok(Status::Current));
    assert_eq!(value(&created, first, 1, 1), CellValue::Number(6.));
    let removed = pivot::delete(&doc, &refreshed, first).unwrap();
    assert!(matches!(
        pivot::get(&removed, first),
        Err(Error::Missing(_))
    ));
    assert_eq!(value(&removed, first, 2, 3), CellValue::Blank);
    assert_eq!(
        table(removed.model(), id).unwrap().value(1, 1),
        CellValue::Number(8.)
    );
    assert_eq!(
        table(removed.model(), id).unwrap().value(8, 8),
        CellValue::Boolean(true)
    );
    let undo = doc.undo(removed.version()).unwrap();
    assert_eq!(
        table(undo.model(), id).unwrap(),
        table(refreshed.model(), id).unwrap()
    );
    let undo = doc.undo(undo.version()).unwrap();
    assert_eq!(
        table(undo.model(), id).unwrap(),
        table(reordered.model(), id).unwrap()
    );
    let redo = doc.redo(undo.version()).unwrap();
    assert_eq!(
        table(redo.model(), id).unwrap(),
        table(refreshed.model(), id).unwrap()
    );
}

#[test]
fn every_row_column_measure_and_subtotal_uses_only_matching_source_records() {
    let rows = [
        ("A", 1., "X", 2., true),
        ("A", 1., "X", 4., true),
        ("A", 2., "Y", 8., true),
        ("A", 2., "Y", 100., false),
        ("B", 1., "X", 6., true),
        ("B", 2., "X", 10., true),
        ("B", 2., "Y", 20., true),
    ];
    let cache = PivotCache::new(
        ["K", "Q", "J", "N", "S"].map(String::from).to_vec(),
        rows.map(|(k, q, j, n, s)| {
            vec![
                text(k),
                Value::Number(q),
                text(j),
                Value::Number(n),
                Value::Boolean(s),
            ]
        }),
    )
    .unwrap();
    let (_, mut layout) = sample();
    layout.source.row_count = 8;
    layout.source.column_count = 5;
    layout.width = 5;
    layout.rows[0].subtotal = true;
    layout.place(1, PivotAxis::Rows, 1).unwrap();
    layout.place(2, PivotAxis::Columns, 0).unwrap();
    layout.place(4, PivotAxis::Pages, 0).unwrap();
    layout.pages[0].include = Some(vec![item(Value::Boolean(true))]);
    layout.values = vec![
        measure(3, F::Sum, "N"),
        measure(3, F::Average, "M"),
        measure(3, F::CountNumbers, "C"),
    ];
    let report = pivot::summarize(&layout, &cache).unwrap();
    assert_eq!(
        (report.rows.len(), report.columns.len(), report.records),
        (7, 3, 6)
    );
    assert_eq!((report.first_data_row, report.first_data_column), (5, 2));
    assert_eq!(report.cell(0, 0), Some(&text("S")));
    assert_eq!(report.cell(0, 1), Some(&Value::Boolean(true)));
    assert_eq!(report.rows[2].kind, ItemKind::Subtotal);
    assert_eq!(report.rows[6].kind, ItemKind::GrandTotal);
    assert_eq!(report.columns[2].kind, ItemKind::GrandTotal);
    for (r, (key, q)) in [
        ("A", 1.),
        ("A", 2.),
        ("A", 0.),
        ("B", 1.),
        ("B", 2.),
        ("B", 0.),
        ("", 0.),
    ]
    .into_iter()
    .enumerate()
    {
        for (c, col) in ["X", "Y", ""].into_iter().enumerate() {
            let numbers: Vec<_> = rows
                .iter()
                .filter(|&&(k, x, j, _, s)| {
                    s && (key.is_empty() || k == key)
                        && (q == 0. || x == q)
                        && (col.is_empty() || j == col)
                })
                .map(|row| row.3)
                .collect();
            let sum: f64 = numbers.iter().sum();
            let count = numbers.len() as f64;
            for (m, n) in [sum, sum / count, count].into_iter().enumerate() {
                let expected = if count == 0. {
                    Value::Blank
                } else {
                    Value::Number(n)
                };
                assert_eq!(report.value(r, c, m), Some(&expected), "{r} {c} {m}");
                assert_eq!(
                    report.cell(5 + r as u32, 2 + (3 * c + m) as u32),
                    Some(&expected)
                );
            }
        }
    }
    assert!(report.value(0, 3, 0).is_none());
    assert!(report.value(0, 0, 3).is_none());
    assert!(report.cell(u32::MAX, u32::MAX).is_none());
    layout.place(1, PivotAxis::Columns, 1).unwrap();
    layout.columns[0].subtotal = true;
    layout.move_value(1, 0).unwrap();
    let moved = pivot::summarize(&layout, &cache).unwrap();
    assert_eq!(moved.columns[2].kind, ItemKind::Subtotal);
    assert_eq!(moved.value(0, 2, 0), Some(&Value::Number(3.)));
    assert_eq!(moved.value(0, 2, 1), Some(&Value::Number(6.)));
    layout.remove(4).unwrap();
    layout.column_grand_totals = false;
    layout.row_grand_totals = false;
    layout.values.remove(1);
    let plain = pivot::summarize(&layout, &cache).unwrap();
    assert_eq!(
        (plain.records, plain.rows.len(), plain.columns.len()),
        (7, 2, 5)
    );
    assert_eq!(plain.value(0, 3, 0), Some(&Value::Number(54.)));
    let unchanged = layout.clone();
    assert!(layout.place(1, PivotAxis::Rows, 3).is_err());
    assert!(layout.move_value(3, 0).is_err());
    assert_eq!(layout, unchanged);
}

#[test]
fn typed_cache_separates_blank_empty_text_boolean_numeric_errors_and_counting_modes() {
    let (_, mut layout) = sample();
    layout.rows.clear();
    layout.values = [
        F::Sum,
        F::Count,
        F::CountNumbers,
        F::Average,
        F::Min,
        F::Max,
        F::Product,
        F::StdDev,
        F::StdDevP,
        F::Variance,
        F::VarianceP,
    ]
    .into_iter()
    .enumerate()
    .map(|(i, function)| measure(1, function, &format!("N{i}")))
    .collect();
    let mut source = vec![
        Value::Number(1.),
        Value::Number(2.),
        Value::Number(4.),
        Value::Blank,
        text(""),
        Value::Boolean(false),
    ];
    layout.source.row_count = source.len() as u32 + 1;
    let cache = |source: &[Value]| {
        PivotCache::new(
            vec!["K".into(), "N".into()],
            source.iter().map(|n| vec![text("A"), n.clone()]),
        )
        .unwrap()
    };
    let raw = cache(&source);
    assert_eq!(raw.value(3, 1), Some(Value::Blank));
    assert_eq!(raw.value(4, 1), Some(text("")));
    assert_eq!(raw.value(5, 1), Some(Value::Boolean(false)));
    assert_eq!(raw.value(usize::MAX, 0), None);
    assert_eq!(raw.value(0, u32::MAX), None);
    let report = pivot::summarize(&layout, &raw).unwrap();
    let sample = 7.0_f64 / 3.;
    let population = 14.0_f64 / 9.;
    for (j, n) in [
        7.,
        5.,
        3.,
        7. / 3.,
        1.,
        4.,
        8.,
        sample.sqrt(),
        population.sqrt(),
        sample,
        population,
    ]
    .into_iter()
    .enumerate()
    {
        let Some(Value::Number(actual)) = report.value(0, 0, j) else {
            panic!()
        };
        assert!((actual - n).abs() < 1.0e-12, "{j} {actual} {n}");
    }
    source.push(Value::Error("#REF!".into()));
    let failed = pivot::summarize(&layout, &cache(&source)).unwrap();
    assert_eq!(failed.value(0, 0, 0), Some(&Value::Error("#REF!".into())));
    assert_eq!(failed.value(0, 0, 1), Some(&Value::Number(6.)));
    assert_eq!(failed.value(0, 0, 2), Some(&Value::Number(3.)));
    assert!(PivotItem::number(f64::NAN).is_err());
    assert!(PivotCache::new(vec!["K".into(), "k".into()], []).is_err());
    assert!(PivotCache::new(vec!["K".into()], [vec![]]).is_err());
    assert!(PivotCache::new(vec!["K".into()], [vec![Value::Number(f64::INFINITY)]]).is_err());
    assert!(PivotCache::new(vec!["K".into()], []).unwrap().available());
}

#[test]
fn numeric_calendar_and_named_grouping_keep_boundaries_and_the_ungrouped_records() {
    let (_, mut layout) = sample();
    let cache = |keys: Vec<Value>| {
        PivotCache::new(
            vec!["K".into(), "N".into()],
            keys.into_iter().map(|key| vec![key, Value::Number(1.)]),
        )
        .unwrap()
    };
    let values = cache([-1., 0., 4.9, 5., 10., 11.].map(Value::Number).to_vec());
    layout.rows[0].group = Some(PivotGroup::numbers(0., 10., 5.).unwrap());
    let report = pivot::summarize(&layout, &values).unwrap();
    for (key, count) in [
        (Value::Number(0.), 2.),
        (Value::Number(5.), 2.),
        (text("<0"), 1.),
        (text(">10"), 1.),
    ] {
        let row = report
            .rows
            .iter()
            .position(|r| r.path == [item(key.clone())])
            .unwrap();
        assert_eq!(report.value(row, 0, 0), Some(&Value::Number(count)));
    }
    assert_eq!(report.value(4, 0, 0), Some(&Value::Number(6.)));
    assert!(PivotGroup::numbers(0., 1., 0.).is_err());
    assert!(PivotGroup::numbers(1., 0., 1.).is_err());
    let names = cache(vec![text("A"), text("B"), text("C"), text("A")]);
    layout.rows[0].group = Some(PivotGroup::Items(vec![(
        "AB".into(),
        vec![item(text("A")), item(text("B"))],
    )]));
    let grouped = pivot::summarize(&layout, &names).unwrap();
    assert_eq!(grouped.rows[0].path, [item(text("AB"))]);
    assert_eq!(grouped.value(0, 0, 0), Some(&Value::Number(3.)));
    assert_eq!(grouped.value(1, 0, 0), Some(&Value::Number(1.)));
    layout.rows[0].include = Some(vec![item(text("B"))]);
    assert_eq!(pivot::summarize(&layout, &names).unwrap().records, 1);
    layout.rows[0].include = None;
    layout.rows[0].group = None;
    assert_eq!(pivot::summarize(&layout, &names).unwrap().rows.len(), 4);
    for system in [DateSystem::Excel1900, DateSystem::Excel1904] {
        let mut dates = Vec::new();
        for month in [1, 3, 4, 12] {
            dates.push(Value::Number(
                system.serial(2024, month, 1).unwrap() as f64 + 0.75,
            ));
        }
        let data = cache(dates);
        layout.rows[0].group = Some(PivotGroup::Date {
            period: PivotPeriod::Quarter,
            excel1904: system == DateSystem::Excel1904,
        });
        let report = pivot::summarize(&layout, &data).unwrap();
        assert_eq!(report.rows[0].path, [item(Value::Number(1.))]);
        assert_eq!(report.value(0, 0, 0), Some(&Value::Number(2.)));
        assert_eq!(report.rows[2].path, [item(Value::Number(4.))]);
    }
    layout.rows[0].group = Some(PivotGroup::Date {
        period: PivotPeriod::Month,
        excel1904: false,
    });
    assert_eq!(
        pivot::summarize(&layout, &cache(vec![Value::Number(60.)]))
            .unwrap()
            .rows[0]
            .path,
        [item(Value::Number(2.))]
    );
    assert_eq!(pivot::summarize(&layout, &names), Err(Error::Grouping(0)));
    layout.rows[0].group = Some(PivotGroup::Date {
        period: PivotPeriod::Day,
        excel1904: false,
    });
    let days = cache(vec![
        Value::Number(1.),
        Value::Number(1.75),
        Value::Number(32.),
    ]);
    let report = pivot::summarize(&layout, &days).unwrap();
    assert_eq!(report.rows.len(), 3);
    assert_eq!(report.value(0, 0, 0), Some(&Value::Number(2.)));
    assert_eq!(report.rows[1].path, [item(Value::Number(32.))]);
}

fn recalc(calc: &mut Calculator, doc: &Document) -> Snapshot {
    let context = Context {
        now: 45_888.,
        seed: 7,
        cell_limit: 65_536,
    };
    let report = calc
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            Command::Full,
            context,
        )
        .unwrap();
    assert!(report.failures.is_empty());
    report.snapshot
}

#[test]
fn a_different_source_sheet_and_formula_round_are_both_bound_to_the_refresh() {
    let doc = new_workbook().unwrap();
    let id = source_id(&doc);
    let typed = change(
        &doc,
        id,
        [
            (0, 0, CellValue::Text("K".into())),
            (0, 1, CellValue::Text("Q".into())),
            (0, 2, CellValue::Text("P".into())),
            (0, 3, CellValue::Text("N".into())),
            (1, 0, CellValue::Text("A".into())),
            (1, 1, CellValue::Number(2.)),
            (1, 2, CellValue::Number(12500.)),
            (1, 3, CellValue::Formula("=B2*C2".into())),
            (2, 0, CellValue::Text("B".into())),
            (2, 1, CellValue::Number(1.)),
            (2, 2, CellValue::Number(12000.)),
            (2, 3, CellValue::Formula("=B3*C3".into())),
            (3, 0, CellValue::Text("A".into())),
            (3, 1, CellValue::Number(1.)),
            (3, 2, CellValue::Number(8000.)),
            (3, 3, CellValue::Formula("=B4*C4".into())),
        ],
    );
    let before = doc
        .edit(typed.version(), |tx| add_sheet(tx, "Pivot").map(|_| ()))
        .unwrap();
    let anchor = addr(before.model().order()[1], 0, 0);
    let input = addr(id, 1, 3);
    let mut layout = PivotLayout::new("Pivot", area(addr(id, 0, 0), 4, 4), anchor);
    layout.rows.push(PivotField::new(0));
    layout.values.push(measure(3, F::Sum, "N"));
    layout.row_grand_totals = false;
    layout.column_grand_totals = false;
    assert!(
        matches!(pivot::create(&doc,&before,layout.clone()), Err(Error::Model(ModelError::UnconfirmedCell(cell))) if cell == input)
    );
    let mut calc = Calculator::default();
    let ready = recalc(&mut calc, &doc);
    let initial = pivot::create(&doc, &ready, layout).unwrap();
    assert_eq!(
        pivot::get(&initial, anchor).unwrap().output,
        area(anchor, 3, 2)
    );
    assert_eq!(value(&initial, anchor, 1, 1), CellValue::Number(33000.));
    assert_eq!(
        pivot::status(&initial, anchor),
        Ok(Status::Unconfirmed(input))
    );
    let clean = recalc(&mut calc, &doc);
    assert_eq!(pivot::status(&clean, anchor), Ok(Status::Current));
    assert!(matches!(
        pivot::refresh(&doc, &initial, anchor),
        Err(Error::Model(ModelError::StaleCalculation { .. }))
    ));
    let dirty = change(&doc, id, [(1, 1, CellValue::Number(3.))]);
    assert_eq!(dirty.result(input), Some(&Value::Number(25000.)));
    assert_eq!(
        pivot::status(&dirty, anchor),
        Ok(Status::SourceChanged(addr(id, 1, 1)))
    );
    assert!(
        matches!(pivot::refresh(&doc,&dirty,anchor),Err(Error::Model(ModelError::UnconfirmedCell(at))) if at == input)
    );
    assert_eq!(doc.snapshot().unwrap().version(), dirty.version());
    let calculated = recalc(&mut calc, &doc);
    assert_eq!(value(&calculated, anchor, 1, 1), CellValue::Number(33000.));
    assert!(matches!(
        pivot::refresh_until(&doc, &calculated, anchor, &AtomicBool::new(true)),
        Err(Error::Model(ModelError::Cancelled))
    ));
    let refreshed = pivot::refresh(&doc, &calculated, anchor).unwrap();
    assert_eq!(value(&refreshed, anchor, 1, 1), CellValue::Number(45500.));
    assert_eq!(value(&refreshed, anchor, 2, 1), CellValue::Number(12000.));
    assert_eq!(
        pivot::get(&refreshed, anchor).unwrap().cache.value(0, 3),
        Some(Value::Number(37500.))
    );
    assert_eq!(value(&clean, anchor, 1, 1), CellValue::Number(33000.));
    let current = recalc(&mut calc, &doc);
    assert_eq!(pivot::status(&current, anchor), Ok(Status::Current));
}

#[test]
fn shared_cache_missing_records_and_expanding_sources_have_distinct_refresh_states() {
    let (doc, mut layout) = sample();
    let first = layout.anchor;
    let id = first.table;
    let base = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            set_number_format(tx, addr(id, 1, 5), Some("0.00".into()))
        })
        .unwrap();
    let one = pivot::create(&doc, &base, layout.clone()).unwrap();
    let mut second = layout.clone();
    second.name = "Pivot2".into();
    second.anchor = addr(id, 0, 8);
    let two = pivot::create(&doc, &one, second.clone()).unwrap();
    assert!(Arc::ptr_eq(
        &pivot::get(&two, first).unwrap().cache,
        &pivot::get(&two, second.anchor).unwrap().cache
    ));
    let without = alter(&doc, id, |sheet| {
        let mut pivots = sheet.pivots().to_vec();
        pivots[0].cache =
            Arc::new(PivotCache::unavailable(pivots[0].cache.fields().to_vec()).unwrap());
        sheet.set_pivots(pivots).unwrap();
    });
    assert_eq!(pivot::status(&without, first), Ok(Status::CacheUnavailable));
    assert_eq!(pivot::status(&without, second.anchor), Ok(Status::Current));
    assert!(matches!(
        pivot::update(&doc, &without, layout.clone()),
        Err(Error::CacheUnavailable)
    ));
    let ready = pivot::refresh(&doc, &without, first).unwrap();
    assert_eq!(pivot::status(&ready, first), Ok(Status::Current));
    let extra = change(
        &doc,
        id,
        [
            (4, 0, CellValue::Text("C".into())),
            (4, 1, CellValue::Number(7.)),
            (4, 5, CellValue::Text("001".into())),
        ],
    );
    assert_eq!(pivot::status(&extra, first), Ok(Status::Current));
    layout.source.row_count = 5;
    assert!(
        matches!(pivot::update(&doc,&extra,layout.clone()),Err(Error::Conflict(at)) if at == addr(id,4,5))
    );
    assert_eq!(doc.snapshot().unwrap().version(), extra.version());
    let cleared = change(&doc, id, [(4, 5, CellValue::Blank)]);
    let enlarged = pivot::update(&doc, &cleared, layout).unwrap();
    assert_eq!(value(&enlarged, first, 4, 1), CellValue::Number(16.));
    assert_eq!(value(&enlarged, second.anchor, 3, 1), CellValue::Number(9.));
    let edited = change(&doc, id, [(2, 1, CellValue::Number(5.))]);
    let fresh = pivot::refresh(&doc, &edited, first).unwrap();
    assert_eq!(pivot::status(&fresh, first), Ok(Status::Current));
    assert_eq!(
        pivot::status(&fresh, second.anchor),
        Ok(Status::SourceChanged(addr(id, 2, 1)))
    );
    assert_eq!(value(&fresh, first, 4, 1), CellValue::Number(18.));
    assert_eq!(value(&fresh, second.anchor, 3, 1), CellValue::Number(9.));
    let deleted = pivot::delete(&doc, &fresh, first).unwrap();
    assert_eq!(
        table(deleted.model(), id).unwrap().number_format(1, 5),
        Some("0.00")
    );
    assert_eq!(value(&deleted, first, 1, 1), CellValue::Blank);
    assert_eq!(value(&deleted, second.anchor, 3, 1), CellValue::Number(9.));
}

#[test]
fn reordered_source_columns_rebind_by_name_and_bad_inputs_never_partial_publish() {
    let (doc, layout) = sample();
    let first = layout.anchor;
    let id = first.table;
    let base = doc.snapshot().unwrap();
    let mut invalid = layout.clone();
    invalid.rows[0].field = 10;
    assert!(matches!(
        pivot::create(&doc, &base, invalid),
        Err(Error::Table(TableError::InvalidLayout))
    ));
    let foreign = new_workbook().unwrap();
    assert!(matches!(
        pivot::create(&foreign, &base, layout.clone()),
        Err(Error::Model(ModelError::WrongDocument))
    ));
    let created = pivot::create(&doc, &base, layout).unwrap();
    let swapped = change(
        &doc,
        id,
        [
            (0, 0, CellValue::Text("N".into())),
            (0, 1, CellValue::Text("K".into())),
            (1, 0, CellValue::Number(6.)),
            (1, 1, CellValue::Text("A".into())),
            (2, 0, CellValue::Number(3.)),
            (2, 1, CellValue::Text("B".into())),
            (3, 0, CellValue::Number(2.)),
            (3, 1, CellValue::Text("A".into())),
        ],
    );
    assert_eq!(
        pivot::status(&swapped, first),
        Ok(Status::SourceChanged(addr(id, 0, 0)))
    );
    let now = pivot::refresh(&doc, &swapped, first).unwrap();
    assert_eq!(value(&now, first, 1, 1), CellValue::Number(8.));
    assert_eq!(pivot::get(&now, first).unwrap().layout.rows[0].field, 1);
    assert_eq!(value(&created, first, 1, 1), CellValue::Number(6.));
    let invalid = change(&doc, id, [(0, 1, CellValue::Text("n".into()))]);
    assert!(
        matches!(pivot::refresh(&doc,&invalid,first),Err(Error::InvalidHeader(at)) if at==addr(id,0,1))
    );
    assert_eq!(doc.snapshot().unwrap().version(), invalid.version());
    // The field of another or an empty heading leaves, one step brings it back, and nothing is silent.
    for (v, name) in [
        (CellValue::Blank, "Field2"),
        (CellValue::Text("Z".into()), "Z"),
    ] {
        let missing = change(&doc, id, [(0, 1, v)]);
        let fresh = pivot::refresh(&doc, &missing, first).unwrap();
        let report = pivot::get(&fresh, first).unwrap();
        assert!(report.layout.rows.is_empty());
        assert_eq!(report.cache.fields(), ["N", name]);
        let lost = pivot::lost_fields(missing.model(), fresh.model()).unwrap();
        let expected = pivot::LostField {
            report: first,
            name: "K".into(),
        };
        assert_eq!(lost, [expected]);
        assert_eq!(pivot::lost_fields(now.model(), missing.model()), Ok(vec![]));
        let back = doc.undo(fresh.version()).unwrap();
        assert_eq!(back.content_id(), missing.content_id());
        assert_eq!(pivot::get(&back, first), pivot::get(&missing, first));
    }
}

#[test]
fn even_empty_destinations_cannot_overlap_filter_structured_merge_or_spill_ranges() {
    for i in 0..4 {
        let (doc, layout) = sample();
        let id = layout.anchor.table;
        let before = match i {
            0 => alter(&doc, id, |t| {
                t.set_filters(vec![AutoFilter {
                    table_id: None,
                    rows: 1..3,
                    columns: 5..6,
                    criteria: vec![],
                    excluded: vec![],
                }])
                .unwrap()
            }),
            1 => alter(&doc, id, |t| {
                t.set_structured_tables(vec![StructuredTable {
                    id: 1,
                    name: "Table1".into(),
                    rows: 2..4,
                    first_column: 4,
                    columns: vec![StructuredColumn {
                        id: 1,
                        name: "K".into(),
                        calculated: None,
                        array: false,
                        total: TableTotal::None,
                        total_array: false,
                    }],
                    header: false,
                    totals: false,
                    filter: false,
                    appearance: None,
                }])
                .unwrap()
            }),
            2 => doc
                .edit(doc.snapshot().unwrap().version(), |tx| {
                    merge(tx, area(addr(id, 1, 3), 1, 2))
                })
                .unwrap(),
            _ => {
                change(
                    &doc,
                    id,
                    [(1, 3, CellValue::Formula("=SEQUENCE(1,2)".into()))],
                );
                recalc(&mut Calculator::default(), &doc)
            }
        };
        assert!(
            matches!(
                pivot::create(&doc, &before, layout),
                Err(Error::Conflict(_))
            ),
            "{i}"
        );
        assert_eq!(doc.snapshot().unwrap().version(), before.version());
        assert!(table(before.model(), id).unwrap().pivots().is_empty());
    }
}

#[test]
fn a_thousand_groups_twelve_columns_and_two_measures_match_every_slot() {
    let (_, mut layout) = sample();
    layout.source.row_count = 24_001;
    layout.source.column_count = 4;
    layout.width = 4;
    layout.columns.push(PivotField::new(1));
    layout.values = vec![measure(2, F::Sum, "N"), measure(3, F::Max, "P")];
    let cache = PivotCache::from_fn(
        vec!["K".into(), "M".into(), "N".into(), "P".into()],
        24_000,
        |r, c| {
            let n = match c {
                0 => r % 1000,
                1 => (r / 1000) % 12,
                2 => r,
                _ => r + 1,
            };
            Ok::<_, TableError>(Value::Number(n as f64))
        },
    )
    .unwrap();
    let result = pivot::summarize(&layout, &cache).unwrap();
    assert_eq!(result.range, area(layout.anchor, 1004, 27));
    for r in 0..=1000 {
        for c in 0..=12 {
            let rows = if r == 1000 { 0..1000 } else { r..r + 1 };
            let cols = if c == 12 { 0..12 } else { c..c + 1 };
            let (mut sum, mut max) = (0, 0);
            for row in rows {
                for col in cols.clone() {
                    let n = row + col * 1000;
                    sum += n + n + 12_000;
                    max = max.max(n + 12_001);
                }
            }
            assert_eq!(
                result.value(r, c, 0),
                Some(&Value::Number(sum as f64)),
                "{r} {c}"
            );
            assert_eq!(
                result.value(r, c, 1),
                Some(&Value::Number(max as f64)),
                "{r} {c}"
            );
        }
    }
}

#[test]
fn several_reports_change_in_one_step_or_not_at_all() {
    let (doc, mut first) = sample();
    let source = first.source;
    let other = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            add_sheet(tx, "Other")?;
            Ok(())
        })
        .unwrap()
        .model()
        .order()[1];
    first.rows[0].include = Some(vec![item(text("A"))]);
    // The second report starts below the first one, in the column to its left.
    let mut second = first.clone();
    second.name = "Second".into();
    second.anchor = addr(source.table, 3, 3);
    let mut third = first.clone();
    third.name = "Third".into();
    third.anchor = addr(other, 0, 0);
    for layout in [&first, &second, &third] {
        let base = doc.snapshot().unwrap();
        pivot::create(&doc, &base, layout.clone()).unwrap();
    }
    let start = doc.snapshot().unwrap();
    let outputs = |snapshot: &Snapshot| {
        [&first, &second, &third].map(|l| pivot::get(snapshot, l.anchor).unwrap().output)
    };
    let before = outputs(&start);
    let anchors = [first.anchor, second.anchor, third.anchor];

    let all = |layout: &PivotLayout| {
        let mut next = layout.clone();
        next.rows[0].include = None;
        next
    };
    let (wide, far) = (all(&first), all(&third));
    let mut narrow = second.clone();
    narrow.rows.clear();
    // Alone the first report would grow into the second one, which gives the cell up in the same step.
    let conflict = Err(Error::Conflict(second.anchor));
    let refused = pivot::update_all(&doc, &start, vec![far.clone(), wide.clone()]);
    assert_eq!(refused.map(|s| s.version()), conflict);
    assert_eq!(doc.snapshot().unwrap().version(), start.version());

    let layouts = vec![wide.clone(), narrow, far.clone()];
    let next = pivot::update_all(&doc, &start, layouts).unwrap();
    let sizes = outputs(&next).map(|a| (a.row_count, a.column_count));
    assert_eq!(sizes, [(4, 2), (2, 1), (4, 2)]);
    assert_eq!(value(&next, anchors[0], 3, 1), CellValue::Number(9.));
    assert_eq!(value(&next, anchors[1], 1, 0), CellValue::Number(9.));
    assert_eq!(value(&next, anchors[1], 2, 0), CellValue::Blank);
    assert_eq!(value(&next, anchors[2], 2, 1), CellValue::Number(3.));
    let back = doc.undo(next.version()).unwrap();
    assert_eq!(outputs(&back), before);
    for id in [source.table, other] {
        let sheets = [&back, &start].map(|s| table(s.model(), id).unwrap());
        assert_eq!(sheets[0], sheets[1]);
    }

    // The same report twice has no single answer, and one layout is an ordinary update.
    let twice = pivot::update_all(&doc, &back, vec![far.clone(), far.clone()]);
    assert_eq!(
        twice.map(|s| s.version()),
        Err(Error::Conflict(third.anchor))
    );
    let single = pivot::update(&doc, &back, far).unwrap();
    assert_eq!(value(&single, anchors[2], 3, 1), CellValue::Number(9.));
    let same = pivot::update_all(&doc, &single, Vec::new()).unwrap();
    assert_eq!(same.version(), single.version());
}

#[test]
fn a_refresh_corrects_cells_that_a_file_stored_wrongly_although_the_source_is_the_same() {
    let (doc, layout) = sample();
    let first = layout.anchor;
    let created = pivot::create(&doc, &doc.snapshot().unwrap(), layout).unwrap();
    let write = |sheet: &mut Table| {
        let at = (first.row + 1, first.column + 1);
        sheet.set_value(at.0, at.1, CellValue::Number(5.)).unwrap();
    };
    let typed = doc.edit(created.version(), |tx| {
        let mut next = table(tx.model(), first.table)?.clone();
        write(&mut next);
        tx.replace(first.table, Object::Table(next))
    });
    assert!(matches!(typed, Err(ModelError::Restricted { .. })));
    // A loaded report brings a cache of its own.
    let stale = alter(&doc, first.table, |sheet| {
        write(sheet);
        let mut pivots = sheet.pivots().to_vec();
        let cache = &pivots[0].cache;
        let rows = (0..cache.len()).map(|row| {
            vec![0, 1]
                .into_iter()
                .map(|c| cache.value(row, c).unwrap())
                .collect()
        });
        pivots[0].cache =
            Arc::new(PivotCache::new(cache.fields().to_vec(), rows.collect::<Vec<_>>()).unwrap());
        sheet.set_pivots(pivots).unwrap();
    });
    assert_eq!(value(&stale, first, 1, 1), CellValue::Number(5.));
    let fresh = pivot::refresh(&doc, &stale, first).unwrap();
    assert_eq!(value(&fresh, first, 1, 1), CellValue::Number(6.));
    let back = doc.undo(fresh.version()).unwrap();
    assert_eq!(value(&back, first, 1, 1), CellValue::Number(5.));
    let again = doc.redo(back.version()).unwrap();
    let same = pivot::refresh(&doc, &again, first).unwrap();
    assert_eq!(same.version(), again.version());
}

/// Excel 16.0.20625, workbook function_extremes.
#[test]
fn groups_of_blanks_stay_empty_and_groups_of_text_count_as_zero() {
    let (_, mut layout) = sample();
    layout.values = [F::Sum, F::Count, F::Min, F::Product, F::Average]
        .into_iter()
        .enumerate()
        .map(|(i, function)| measure(1, function, &format!("N{i}")))
        .collect();
    let rows = [
        ("A", Value::Blank),
        ("B", text("word")),
        ("C", Value::Number(0.1)),
    ];
    let cache = PivotCache::new(
        vec!["K".into(), "N".into()],
        rows.map(|(key, n)| vec![text(key), n]),
    )
    .unwrap();
    let report = pivot::summarize(&layout, &cache).unwrap();
    let line = |row| [0, 1, 2, 3, 4].map(|k| report.value(row, 0, k).unwrap().clone());
    let n = Value::Number;
    assert_eq!(line(0), [0; 5].map(|_| Value::Blank));
    let empty = Value::Error("#DIV/0!".into());
    assert_eq!(line(1), [n(0.), n(1.), n(0.), n(0.), empty]);
    assert_eq!(line(2), [n(0.1), n(1.), n(0.1), n(0.1), n(0.1)]);
}
