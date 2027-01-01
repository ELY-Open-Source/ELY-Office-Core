use eoc_model::{FilterColumn, FilterCondition};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{configure, set_value},
    organize::apply_filter,
    workbook::new_workbook,
};

use super::*;

#[test]
fn manual_hiding_filtering_nested_totals_and_computed_arrays_remain_distinct() {
    let doc = new_workbook().unwrap();
    let initial = doc.snapshot().unwrap();
    let id = initial.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let data = doc
        .edit(initial.version(), |tx| {
            set_value(tx, at(0, 0), text("N"))?;
            set_value(tx, at(0, 1), text("X"))?;
            for (i, n) in [1., 2., 4.].into_iter().enumerate() {
                set_value(tx, at(i as u32 + 1, 0), V::Number(n))?;
            }
            for row in 1..8 {
                set_value(tx, at(row, 1), text(if row == 3 { "B" } else { "A" }))?;
            }
            set_value(tx, at(4, 0), V::Formula("=SUBTOTAL(9,A2:A4)".into()))?;
            set_value(tx, at(5, 0), V::Formula(r#"=IF(TRUE,8,"SUBTOTAL")"#.into()))?;
            set_value(
                tx,
                at(6, 0),
                V::Formula("=_xlfn.AGGREGATE(9,0,A2:A4)".into()),
            )?;
            set_value(tx, at(7, 0), V::Error("#REF!".into()))?;
            configure(tx, id, |g| g.rows.set_hidden(2..3, true))
        })
        .unwrap();
    let area = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 8,
        column_count: 2,
    };
    let filtered = apply_filter(
        &doc,
        &data,
        area,
        vec![FilterColumn {
            column: 1,
            condition: FilterCondition::Values {
                items: vec!["A".into()],
                blank: false,
            },
        }],
    )
    .unwrap();
    let sheet = table(filtered.model(), id).unwrap();
    assert!(sheet.is_filtered_out(3));
    assert!(sheet.grid().unwrap().rows.is_hidden(2));
    let tests = [
        ("=SUBTOTAL(9,A2:A7)", 11.),
        ("=SUBTOTAL(109,A2:A7)", 9.),
        ("=SUBTOTAL(103,A2:A8)", 3.),
        ("=SUBTOTAL(102,A2:A8)", 2.),
        ("=AGGREGATE(9,0,A2:A7)", 11.),
        ("=AGGREGATE(9,1,A2:A7)", 9.),
        ("=AGGREGATE(9,2,A2:A8)", 11.),
        ("=AGGREGATE(9,3,A2:A8)", 9.),
        ("=AGGREGATE(9,4,A2:A7)", 17.),
        ("=AGGREGATE(9,5,A2:A7)", 15.),
        ("=AGGREGATE(9,6,A2:A8)", 17.),
        ("=AGGREGATE(9,7,A2:A8)", 15.),
        ("=AGGREGATE(14,3,A2:A8,2)", 1.),
        ("=AGGREGATE(14,3,A2:A8*1,2)", 4.),
    ];
    let pending = doc
        .edit(filtered.version(), |tx| {
            for (i, (source, _)) in tests.iter().enumerate() {
                set_value(tx, at(i as u32, 4), V::Formula((*source).into()))?;
            }
            Ok(())
        })
        .unwrap();
    let report = Calculator::default()
        .calculate(&doc, pending.version(), Command::Full, CLOCK)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    for (i, (source, expected)) in tests.iter().enumerate() {
        assert_eq!(
            report.snapshot.confirmed_result(at(i as u32, 4)),
            Some(&Number(*expected)),
            "{source}"
        );
    }
    assert_eq!(
        report.snapshot.confirmed_result(at(4, 0)),
        Some(&Number(3.))
    );
    assert_eq!(
        report.snapshot.confirmed_result(at(6, 0)),
        Some(&Number(3.))
    );
    assert!(pending.confirmed_result(at(4, 0)).is_none());
}

#[test]
fn every_numbered_subtotal_uses_the_same_reference_and_statistic() {
    let model = book([
        (0, 0, V::Number(1.)),
        (1, 0, V::Number(3.)),
        (2, 0, V::Number(5.)),
        (3, 0, text("A")),
    ]);
    for (i, n) in [
        3.,
        3.,
        4.,
        5.,
        1.,
        15.,
        2.,
        (8.0_f64 / 3.).sqrt(),
        9.,
        4.,
        8. / 3.,
    ]
    .into_iter()
    .enumerate()
    {
        for code in [i + 1, i + 101] {
            check(&model, &format!("=SUBTOTAL({code},A1:A2,A3:A4)"), Number(n));
        }
        check(&model, &format!("=AGGREGATE({},0,A1:A4)", i + 1), Number(n));
    }
    errors(
        &model,
        &[
            ("=SUBTOTAL(0,A1:A4)", "#VALUE!"),
            ("=SUBTOTAL(112,A1:A4)", "#VALUE!"),
            ("=SUBTOTAL(9,12)", "#VALUE!"),
            ("=AGGREGATE(20,0,A1:A4)", "#VALUE!"),
            ("=AGGREGATE(9,8,A1:A4)", "#VALUE!"),
            ("=AGGREGATE(14,0,A1:A4)", "#VALUE!"),
            ("=AGGREGATE(9,0,{1,#N/A})", "#VALUE!"),
            ("=AGGREGATE(13,0,A1:A4)", "#N/A"),
        ],
    );
}

#[test]
fn aggregate_rank_quartile_and_percentile_choose_correct_open_or_closed_endpoints() {
    let mut cells = vec![(2, 0, V::Error("#N/A".into()))];
    cells.extend([(0, 1.), (1, 3.), (3, 5.), (4, 7.)].map(|(row, n)| (row, 0, V::Number(n))));
    cells.extend(
        [5., 2., 5., 2., 1.]
            .into_iter()
            .zip(0..)
            .map(|(n, row)| (row, 1, V::Number(n))),
    );
    let model = book(cells);
    numbers(
        &model,
        &[
            ("=AGGREGATE(12,2,A1:A5)", 4.),
            ("=AGGREGATE(13,0,B1:B5)", 5.),
            ("=AGGREGATE(14,2,{1,3,#REF!,5,7},2)", 5.),
            ("=AGGREGATE(15,0,{1,3,5,7},2)", 3.),
            ("=AGGREGATE(16,0,{1,3,5,7},0.25)", 2.5),
            ("=AGGREGATE(17,0,{1,3,5,7},3)", 5.5),
            ("=AGGREGATE(18,0,{1,3,5,7},0.25)", 1.5),
            ("=AGGREGATE(19,0,{1,3,5,7},3)", 6.5),
        ],
    );
    errors(
        &model,
        &[
            ("=AGGREGATE(12,2,{1,3,#N/A,5,7})", "#VALUE!"),
            ("=AGGREGATE(16,0,{1,3,5,7},1.2)", "#NUM!"),
            ("=AGGREGATE(17,0,{1,3,5,7},5)", "#NUM!"),
            ("=AGGREGATE(18,0,{1,3,5,7},0.1)", "#NUM!"),
            ("=AGGREGATE(19,0,{1,3,5,7},4)", "#NUM!"),
        ],
    );
}
