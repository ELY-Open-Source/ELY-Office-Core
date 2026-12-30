use eoc_model::{
    CalculatedValue::{Boolean, Error, Number, Text},
    CellAddress, CellRange, CellValue, Document, Snapshot,
};
use eoc_table::{
    calculation::{Calculator, Command},
    edit::{set_number_format, set_value},
    eval::{self, Context, Output},
    formula::parse,
    grid::GridView,
    remap::{SortKey, sort_rows},
    workbook::{new_workbook, table},
};

const CLOCK: Context = Context {
    now: 45_123.75,
    seed: 7,
    cell_limit: 1024,
};

fn literal(source: &str) -> Output {
    let snapshot = new_workbook().unwrap().snapshot().unwrap();
    let at = CellAddress {
        table: snapshot.model().order()[0],
        row: 0,
        column: 0,
    };
    eval::evaluate(
        &parse(source).unwrap(),
        at,
        snapshot.model(),
        &CLOCK,
        |_| panic!("{source}"),
        |_| panic!("{source}"),
        |_| panic!("{source}"),
    )
    .unwrap()
}

fn full(doc: &Document) -> Snapshot {
    let report = Calculator::default()
        .calculate(doc, doc.snapshot().unwrap().version(), Command::Full, CLOCK)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    report.snapshot
}

// PRD 7.2 and Microsoft Learn, Floating-point arithmetic may give inaccurate results in Excel.
#[test]
fn finite_results_preserve_zero_sign_normal_range_and_exact_integers_before_tolerance() {
    for (source, reference) in [
        ("=0.1+0.2", 0.3),
        ("=1/3", 0.333333333333333),
        ("=-1/3", -0.333333333333333),
        ("=1000000000/3", 333_333_333.333_333),
        ("=-1000000000/3", -333_333_333.333_333),
        ("=1E-300*1E-7", 1e-307),
        ("=-1E-300*1E-7", -1e-307),
        ("=2^-1022", f64::MIN_POSITIVE),
        ("=-(2^-1022)", -f64::MIN_POSITIVE),
        ("=2^-1023", 0.),
        ("=-(2^-1023)", 0.),
        ("=1E-300*1E-10", 0.),
        ("=-1E-300*1E-10", 0.),
        ("=-0", 0.),
        ("=1E14+1", 100_000_000_000_001.),
        ("=-1E14-1", -100_000_000_000_001.),
    ] {
        let output = literal(source);
        assert_eq!((output.rows, output.columns), (1, 1), "{source}");
        let [Number(actual)] = output.values[..] else {
            panic!("{source} {output:?}")
        };
        assert!(actual.is_finite() && !actual.is_subnormal(), "{source}");
        assert_eq!(actual == 0., reference == 0., "{source}");
        assert_eq!(
            actual.is_sign_negative(),
            reference.is_sign_negative(),
            "{source}"
        );
        if reference.fract() == 0. || reference.abs() == f64::MIN_POSITIVE {
            assert_eq!(actual.to_bits(), reference.to_bits(), "{source}");
        } else {
            let limit = 1e-12_f64.max(reference.abs() * 1e-12);
            assert!(
                (actual - reference).abs() <= limit,
                "{source} {actual} {reference}"
            );
        }
    }
}

#[test]
fn overflow_and_division_by_zero_remain_distinct_typed_errors() {
    for (source, code) in [
        ("=1E308*10", "#NUM!"),
        ("=-1E308*10", "#NUM!"),
        ("=1/0", "#DIV/0!"),
        ("=-1/(-0)", "#DIV/0!"),
        ("=0/0", "#DIV/0!"),
        ("=1/(1E-300*1E-10)", "#DIV/0!"),
        ("=(1/0)+(1E308*10)", "#DIV/0!"),
        ("=(1E308*10)+(1/0)", "#NUM!"),
    ] {
        let output = literal(source);
        assert_eq!((output.rows, output.columns), (1, 1), "{source}");
        assert_eq!(output.values, [Error(code.into())], "{source}");
    }
}

#[test]
fn array_shape_order_and_types_cannot_be_replaced_by_coerced_scalars() {
    let typed = literal(r#"=TRANSPOSE({"001",1,TRUE;FALSE,#NUM!,#N/A})"#);
    assert_eq!((typed.rows, typed.columns), (3, 2));
    assert_eq!(
        typed.values,
        [
            Text("001".into()),
            Boolean(false),
            Number(1.),
            Error("#NUM!".into()),
            Boolean(true),
            Error("#N/A".into()),
        ]
    );
    let divide = literal("=1/{1,0;-1,2}");
    assert_eq!((divide.rows, divide.columns), (2, 2));
    assert_eq!(
        divide.values,
        [
            Number(1.),
            Error("#DIV/0!".into()),
            Number(-1.),
            Number(0.5),
        ]
    );
    let integers = literal("=SEQUENCE(2,3,100000000000000)");
    assert_eq!((integers.rows, integers.columns), (2, 3));
    assert_eq!(
        integers.values,
        [
            Number(100_000_000_000_000.),
            Number(100_000_000_000_001.),
            Number(100_000_000_000_002.),
            Number(100_000_000_000_003.),
            Number(100_000_000_000_004.),
            Number(100_000_000_000_005.),
        ]
    );
}

#[test]
fn close_keys_choose_exact_branches_lookup_positions_and_row_order() {
    let keys = [
        1.0000000000005_f64,
        1.,
        1.0000000000002,
        0.,
        1e-300,
        -1e-300,
    ];
    assert!((keys[0] - keys[1]).abs() < 1e-12);
    let doc = new_workbook().unwrap();
    let initial = doc.snapshot().unwrap();
    let id = initial.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    let cases = [
        ("=IF(A1=A2,0,1)", Number(1.)),
        ("=IF(A3<A1,TRUE,FALSE)", Boolean(true)),
        ("=IF(A5=0,0,1)", Number(1.)),
        ("=IF(A6<0,-1,1)", Number(-1.)),
        ("=MATCH(1,A1:A6,0)", Number(2.)),
        ("=XMATCH(1.0000000000002,A1:A6,0)", Number(3.)),
        ("=XLOOKUP(1.0000000000005,A1:A6,B1:B6)", Number(1.)),
        ("=VLOOKUP(1,A1:B6,2,FALSE)", Number(2.)),
        (
            "=XLOOKUP(1.0000000000003,A1:A6,B1:B6)",
            Error("#N/A".into()),
        ),
        ("=XLOOKUP(0,A1:A6,B1:B6)", Number(4.)),
        ("=XLOOKUP(-1E-300,A1:A6,B1:B6)", Number(6.)),
    ];
    doc.edit(initial.version(), |tx| {
        for (i, key) in keys.into_iter().enumerate() {
            set_value(tx, at(i as u32, 0), CellValue::Number(key))?;
            set_value(tx, at(i as u32, 1), CellValue::Number((i + 1) as f64))?;
        }
        for (i, (source, _)) in cases.iter().enumerate() {
            set_value(tx, at(i as u32, 3), CellValue::Formula((*source).into()))?;
        }
        set_value(tx, at(0, 5), CellValue::Formula("=SORT(A1:B6,1,1)".into()))?;
        set_value(
            tx,
            at(0, 8),
            CellValue::Formula("=SORTBY(B1:B6,A1:A6,-1)".into()),
        )
    })
    .unwrap();
    let calculated = full(&doc);
    for (i, (source, expected)) in cases.iter().enumerate() {
        assert_eq!(
            calculated.confirmed_result(at(i as u32, 3)),
            Some(expected),
            "{source}"
        );
    }
    let data = CellRange {
        table: id,
        first_row: 0,
        first_column: 0,
        row_count: 6,
        column_count: 2,
    };
    assert_eq!(
        calculated.spill(at(0, 5)),
        Some(CellRange {
            first_column: 5,
            ..data
        })
    );
    assert_eq!(
        calculated.spill(at(0, 8)),
        Some(CellRange {
            first_column: 8,
            column_count: 1,
            ..data
        })
    );
    let edited = doc
        .edit(calculated.version(), |tx| {
            sort_rows(
                tx,
                data,
                &[SortKey {
                    column: 0,
                    descending: false,
                }],
            )
        })
        .unwrap();
    let sorted = table(edited.model(), id).unwrap();
    for (row, label) in [6, 4, 5, 2, 3, 1].into_iter().enumerate() {
        let key = keys[(label - 1) as usize];
        let row = row as u32;
        let label = f64::from(label);
        assert_eq!(calculated.confirmed_result(at(row, 5)), Some(&Number(key)));
        assert_eq!(
            calculated.confirmed_result(at(row, 6)),
            Some(&Number(label))
        );
        assert_eq!(
            calculated.confirmed_result(at(5 - row, 8)),
            Some(&Number(label))
        );
        assert_eq!(sorted.value(row, 0), CellValue::Number(key));
        assert_eq!(sorted.value(row, 1), CellValue::Number(label));
    }
}

#[test]
fn amounts_on_opposite_sides_of_half_a_cent_round_and_render_to_distinct_cents() {
    let cases = [
        ("=1.0049999999998", 1.00, "1.00"),
        ("=1.0050000000002", 1.01, "1.01"),
        ("=-1.0049999999998", -1.00, "-1.00"),
        ("=-1.0050000000002", -1.01, "-1.01"),
        ("=-1.475", -1.48, "-1.48"),
        ("=ROUND(10.005,2)*2", 20.02, "20.02"),
        ("=10.005*2", 20.01, "20.01"),
    ];
    let doc = new_workbook().unwrap();
    let initial = doc.snapshot().unwrap();
    let id = initial.model().order()[0];
    let at = |row, column| CellAddress {
        table: id,
        row,
        column,
    };
    doc.edit(initial.version(), |tx| {
        for (i, (source, _, _)) in cases.iter().enumerate() {
            let row = i as u32;
            set_value(tx, at(row, 0), CellValue::Formula((*source).into()))?;
            set_value(
                tx,
                at(row, 1),
                CellValue::Formula(format!("=ROUND(A{},2)", row + 1)),
            )?;
            set_value(
                tx,
                at(row, 2),
                CellValue::Formula(format!(r#"=TEXT(A{},"0.00")"#, row + 1)),
            )?;
            for column in 0..=1 {
                set_number_format(tx, at(row, column), Some("0.00".into()))?;
            }
        }
        Ok(())
    })
    .unwrap();
    let snapshot = full(&doc);
    let view = GridView::new(192, 160, 1., 1.).unwrap();
    let layout = view.layout(&snapshot, id).unwrap();
    for (i, (_, amount, shown)) in cases.into_iter().enumerate() {
        let row = i as u32;
        assert_eq!(snapshot.confirmed_result(at(row, 1)), Some(&Number(amount)));
        assert_eq!(
            snapshot.confirmed_result(at(row, 2)),
            Some(&Text(shown.into()))
        );
        for column in 0..=1 {
            let index = layout
                .visible()
                .iter()
                .position(|c| c.address == at(row, column))
                .unwrap();
            assert_eq!(layout.formatted(index).unwrap().text, shown);
        }
    }
}
