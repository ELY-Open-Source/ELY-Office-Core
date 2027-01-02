mod catalog;
mod complex;
mod dispatch;
mod web;

use super::*;
use crate::formula::parse;
use Value::{Boolean, Error, Number, Text};
use eoc_model::{
    CellValue, DefinedName, SheetProtection, SheetVisibility, WORKSHEET_COLUMNS, WORKSHEET_ROWS,
    Worksheet,
};

const CLOCK: Context = Context {
    now: 45_123.75,
    seed: 57,
    cell_limit: 64,
};

fn add_sheet(model: &mut Model, name: &str) -> ObjectId {
    let sheet = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    let id = model.insert(Object::Table(sheet)).unwrap();
    model
        .set_sheet(
            id,
            Worksheet {
                name: name.to_owned(),
                visibility: SheetVisibility::Visible,
                protection: SheetProtection::None,
            },
        )
        .unwrap();
    id
}

fn book() -> (Model, CellAddress) {
    let mut model = Model::default();
    let table = add_sheet(&mut model, "Sheet1");
    let at = CellAddress {
        table,
        row: 1,
        column: 4,
    };
    (model, at)
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn put(
    model: &mut Model,
    sheet: ObjectId,
    values: impl IntoIterator<Item = (u32, u32, CellValue)>,
) {
    let mut data = table(model, sheet).unwrap().clone();
    for (row, column, value) in values {
        data.set_value(row, column, value).unwrap();
    }
    model.replace(sheet, Object::Table(data)).unwrap();
}

fn name(model: &mut Model, sheet: Option<ObjectId>, name: &str, formula: &str) {
    model
        .set_defined_name(DefinedName {
            sheet,
            name: name.into(),
            formula: formula.into(),
        })
        .unwrap();
}

fn read(model: &Model, at: CellAddress) -> Result<Value> {
    Ok(match table(model, at.table)?.value(at.row, at.column) {
        CellValue::Blank => Value::Blank,
        CellValue::Text(s) => Text(s),
        CellValue::Number(x) => Number(x),
        CellValue::Boolean(b) => Boolean(b),
        CellValue::Error(code) => Error(code),
        CellValue::Formula(_) => return Err(EvalError::Pending(at)),
    })
}

fn run(model: &Model, at: CellAddress, source: &str) -> Result<Output> {
    evaluate(
        &parse(source).unwrap(),
        at,
        model,
        &CLOCK,
        |at| read(model, at),
        |_| None,
        |area| {
            let mut addresses: Vec<_> = table(model, area.table)?
                .cells()
                .filter_map(|((row, col), _)| {
                    ((area.first_row..area.first_row + area.row_count).contains(&row)
                        && (area.first_column..area.first_column + area.column_count)
                            .contains(&col))
                    .then_some(cell(area.table, row, col))
                })
                .collect();
            addresses.reverse();
            Ok(addresses)
        },
    )
}

#[test]
fn cancellation_after_a_read_interrupts_dispatch_generation_and_output_before_another_read() {
    let (model, at) = book();
    let context = Context {
        cell_limit: 4096,
        ..CLOCK
    };
    let first = cell(at.table, 0, 0);
    let second = cell(at.table, 0, 1);
    for (source, expected) in [
        ("=A1".to_owned(), 4096.0),
        (format!("=IF(A1,B1{},0)", "+1".repeat(1024)), 1029.0),
        ("=IFERROR(SUM(SEQUENCE(A1),B1),0)".to_owned(), 8_390_661.0),
        (
            "=SUM(IF(MOD(SEQUENCE(1024),512)=1,A1,0))".to_owned(),
            8192.0,
        ),
    ] {
        let formula = parse(&source).unwrap();
        let flag = AtomicBool::new(false);
        let calculate = |stop: bool, reads: &mut Vec<CellAddress>| {
            evaluate_scanned(
                &formula,
                at,
                (&model, None, None, Some(&flag)),
                (&context, &locale(&model).unwrap().into()),
                |address| {
                    reads.push(address);
                    if address == first {
                        flag.store(stop, Ordering::Relaxed);
                        Ok(Number(4096.0))
                    } else {
                        assert_eq!(address, second);
                        Ok(Number(5.0))
                    }
                },
                |_| None,
                |_| panic!(),
            )
        };
        let mut reads = Vec::new();
        assert_eq!(calculate(true, &mut reads), Err(EvalError::Limit));
        assert_eq!(reads, [first]);
        reads.clear();
        flag.store(false, Ordering::Relaxed);
        assert_eq!(
            calculate(false, &mut reads).unwrap().values,
            [Number(expected)]
        );
        assert_eq!(reads.len(), if source == "=A1" { 1 } else { 2 });
    }
}

#[test]
fn operators_preserve_types_and_spreadsheet_error_codes() {
    let (model, at) = book();
    for (formula, value) in [
        ("=2+3*4", Number(14.0)),
        ("=-2^2", Number(4.0)),
        ("=2^3^2", Number(64.0)),
        ("=25%*8", Number(2.0)),
        (r#"="1,200"+"50%"+TRUE"#, Number(1201.5)),
        (r#"=1&TRUE&"2""3""#, Text("1TRUE2\"3".into())),
        (r#"="a"="A""#, Boolean(true)),
        (r#"=1<"1""#, Boolean(true)),
        (r#"=TRUE>"1""#, Boolean(true)),
        (r#"=A1="""#, Boolean(true)),
        ("=A1=0", Boolean(true)),
        (r#"=""=0"#, Boolean(false)),
        ("=A1", Number(0.0)),
        ("=1/0", Error("#DIV/0!".into())),
        ("=0^0", Error("#NUM!".into())),
        ("=0^(-2)", Error("#DIV/0!".into())),
        ("=(-1)^0.5", Error("#NUM!".into())),
        ("=1E308*10", Error("#NUM!".into())),
        ("=1E-300*1E-10", Number(0.0)),
        ("=12345678901234567", Number(12_345_678_901_234_500.0)),
        (
            r#"="0012345678901234567""#,
            Text("0012345678901234567".into()),
        ),
        ("=#REF!+#N/A", Error("#REF!".into())),
        (r#"="A"+2"#, Error("#VALUE!".into())),
        ("=MissingName", Error("#NAME?".into())),
        ("=Sheet2!A1", Error("#REF!".into())),
    ] {
        let output = run(&model, at, formula).unwrap();
        assert_eq!(output.values, [value], "{formula}");
        assert_eq!((output.rows, output.columns), (1, 1));
    }
}

#[test]
fn a_skipped_branch_never_requests_its_inputs_or_masks_scheduling_errors() {
    let (mut model, at) = book();
    let dependency = cell(at.table, 0, 0);
    let pending = cell(at.table, 0, 1);
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(2.0)),
            (0, 1, CellValue::Formula("=1".into())),
        ],
    );
    for f in [
        "=IF(A1=2,7,B1)",
        "=IFERROR(A1+5,B1)",
        "=IF(FALSE,B1,A1+5)",
        "=IFERROR(1/0,A1+5)",
    ] {
        let output = run(&model, at, f).unwrap();
        assert_eq!(output.values, [Number(7.0)]);
        assert_eq!(output.dependencies, [single(dependency)]);
    }
    assert_eq!(
        run(&model, at, "=IFERROR(B1,2)"),
        Err(EvalError::Pending(pending))
    );
    assert_eq!(
        run(&model, at, "=IF(0,1)").unwrap().values,
        [Boolean(false)]
    );
    assert_eq!(
        run(&model, at, "=IF(FALSE,1,)").unwrap().values,
        [Number(0.0)]
    );
    assert_eq!(
        run(&model, at, "=IF(TRUE,1,X_UNKNOWN(B1))").unwrap().values,
        [Number(1.0)]
    );
    assert!(
        matches!(run(&model, at, "=X_UNKNOWN(1)"), Err(EvalError::Unsupported(name)) if name == "X_UNKNOWN")
    );
}

fn range(at: CellAddress, rows: u32, columns: u32) -> CellRange {
    CellRange {
        row_count: rows,
        column_count: columns,
        ..single(at)
    }
}

#[test]
fn a_whole_column_uses_sparse_index_order_and_registers_the_entire_area() {
    let (model, at) = book();
    let all = range(cell(at.table, 0, 0), WORKSHEET_ROWS, 1);
    let mut visits = vec![];
    let output = evaluate(
        &parse("=SUM(A:A)").unwrap(),
        at,
        &model,
        &Context {
            cell_limit: 3,
            ..CLOCK
        },
        |address| {
            visits.push(address.row);
            Ok(Number(match address.row {
                0 => 1.0e16,
                5 => 3.0,
                _ => -1.0e16,
            }))
        },
        |_| None,
        |area| {
            assert_eq!(area, all);
            Ok([WORKSHEET_ROWS - 1, 0, 5]
                .map(|r| cell(at.table, r, 0))
                .to_vec())
        },
    )
    .unwrap();
    assert_eq!(visits, [0, 5, WORKSHEET_ROWS - 1]);
    assert_eq!(output.values, [Number(3.0)]);
    assert_eq!(output.dependencies, [all]);
    let blank = run(&model, at, "=SUM(3:3)").unwrap();
    assert_eq!(blank.values, [Number(0.0)]);
    assert_eq!(
        blank.dependencies,
        [range(cell(at.table, 2, 0), 1, WORKSHEET_COLUMNS)]
    );
}

#[test]
fn aggregates_distinguish_direct_arguments_from_references_and_array_items() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(0.0)),
            (1, 0, CellValue::Boolean(true)),
            (2, 0, CellValue::Text("7".into())),
            (3, 0, CellValue::Number(6.0)),
            (4, 0, CellValue::Text(String::new())),
            (5, 0, CellValue::Error("#N/A".into())),
            (6, 0, CellValue::Error("#REF!".into())),
        ],
    );
    for (source, expected) in [
        ("=SUM(A1:A5)", Number(6.0)),
        (r#"=SUM(A1:A5,TRUE,"7")"#, Number(14.0)),
        (r#"=SUM({6,TRUE,"7"})"#, Number(6.0)),
        ("=AVERAGE(A1:A5)", Number(3.0)),
        ("=AVERAGE(B:B)", Error("#DIV/0!".into())),
        ("=MIN(A:A)", Error("#N/A".into())),
        ("=MAX(A1:A5)", Number(6.0)),
        ("=MIN(A3:A5)", Number(6.0)),
        ("=MIN(B1:B2)", Number(0.0)),
        (r#"=COUNT(A:A,TRUE,"7")"#, Number(4.0)),
        ("=AND(A1:A4)", Boolean(false)),
        ("=OR(A1:A4)", Boolean(true)),
        ("=NOT(A2)", Boolean(false)),
        ("=A5=0", Boolean(false)),
        ("=SUM((A1,A4))", Number(6.0)),
        ("=SUM(A1:B4 A4:C5)", Number(6.0)),
        ("=SUM(A1:A2 B1:B2)", Error("#NULL!".into())),
    ] {
        assert_eq!(
            run(&model, at, source).unwrap().values,
            [expected],
            "{source}"
        );
    }
}

#[test]
fn local_names_shadow_global_names_and_three_dimensional_areas_follow_sheet_order() {
    let (mut model, at) = book();
    let middle = add_sheet(&mut model, "A' B");
    let last = add_sheet(&mut model, "Sheet3");
    for (sheet, n) in [(at.table, 1.0), (middle, 3.0), (last, 5.0)] {
        put(&mut model, sheet, [(0, 0, CellValue::Number(n))]);
    }
    name(&mut model, None, "Grid_1", "='Sheet3'!$A$1");
    name(&mut model, Some(middle), "Grid_1", "=A1");
    name(&mut model, Some(middle), "Grid_2", "=GRID_1+1");
    let output = run(&model, at, "=Grid_1+'A'' B'!Grid_2").unwrap();
    assert_eq!(output.values, [Number(9.0)]);
    assert!(output.dependencies.contains(&single(cell(last, 0, 0))));
    assert!(output.dependencies.contains(&single(cell(middle, 0, 0))));
    let output = run(&model, at, "=SUM('Sheet1:Sheet3'!$A$1)").unwrap();
    assert_eq!(output.values, [Number(9.0)]);
    assert_eq!(
        output.dependencies,
        [at.table, middle, last].map(|sheet| single(cell(sheet, 0, 0)))
    );
    name(&mut model, Some(at.table), "Area_1", "='A'' B'!A1:A3");
    let output = run(&model, at, r#"=SUM(INDIRECT("Area_1"))"#).unwrap();
    assert_eq!(output.values, [Number(3.0)]);
    assert_eq!(output.dependencies, [range(cell(middle, 0, 0), 3, 1)]);
}

#[test]
fn offset_and_indirect_use_only_the_selected_region_and_the_address_arguments() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Formula("=1".into())),
            (0, 1, CellValue::Number(1.0)),
            (0, 2, CellValue::Text("B2:B3".into())),
            (1, 1, CellValue::Number(3.0)),
            (2, 1, CellValue::Number(5.0)),
        ],
    );
    let target = range(cell(at.table, 1, 1), 2, 1);
    for (source, column) in [("=SUM(OFFSET(A1,B1,1,2))", 1), ("=SUM(INDIRECT(C1))", 2)] {
        let parsed = parse(source).unwrap();
        assert!(volatile(&parsed, at, &model));
        let output = run(&model, at, source).unwrap();
        assert_eq!(output.values, [Number(8.0)]);
        assert_eq!(
            output.dependencies,
            [single(cell(at.table, 0, column)), target]
        );
    }
    for source in [
        r#"=SUM(INDIRECT("R2C2:R3C2",FALSE))"#,
        r#"=SUM(INDIRECT("RC[-3]:R[1]C[-3]",FALSE()))"#,
        r#"=SUM(INDIRECT("B"&2&":B"&3))"#,
        "=SUM(B2:OFFSET(B2,1,0))",
    ] {
        let output = run(&model, at, source).unwrap();
        assert_eq!(output.values, [Number(8.0)], "{source}");
        assert_eq!(output.dependencies, [target]);
    }
    for source in [
        r#"=INDIRECT("A0")"#,
        r#"=INDIRECT("A1+1")"#,
        r#"=INDIRECT("[1]Sheet1!A1")"#,
        "=OFFSET(A1,-1,0)",
        "=OFFSET(XFD1,0,1)",
        "=OFFSET(A1,0,0,0)",
    ] {
        let output = run(&model, at, source).unwrap();
        assert_eq!(output.values, [Error("#REF!".into())], "{source}");
        assert!(output.dependencies.is_empty());
    }
}

#[test]
fn arrays_broadcast_by_axis_and_select_only_the_required_cells() {
    let (mut model, at) = book();
    put(
        &mut model,
        at.table,
        [
            (0, 0, CellValue::Number(3.0)),
            (0, 1, CellValue::Formula("=2".into())),
            (1, 0, CellValue::Formula("=3".into())),
            (1, 1, CellValue::Number(4.0)),
        ],
    );
    let output = run(&model, at, "=_xlfn.SEQUENCE(2,1,2,3)+{0,1,2}").unwrap();
    assert_eq!((output.rows, output.columns), (2, 3));
    assert_eq!(output.values, [2.0, 3.0, 4.0, 5.0, 6.0, 7.0].map(Number));
    let output = run(&model, at, "=IF({TRUE,FALSE},A1:B1,A2:B2)").unwrap();
    assert_eq!(output.values, [Number(3.0), Number(4.0)]);
    assert_eq!(
        output.dependencies,
        [single(cell(at.table, 0, 0)), single(cell(at.table, 1, 1))]
    );
    let output = run(&model, at, "=IFERROR({1,#N/A;#DIV/0!,4},9)").unwrap();
    assert_eq!(output.values, [1.0, 9.0, 9.0, 4.0].map(Number));
    assert_eq!(run(&model, at, "=@B:B").unwrap().values, [Number(4.0)]);
    assert_eq!(run(&model, at, "=@1:1").unwrap().values, [Number(0.0)]);
    assert_eq!(run(&model, at, "=@{3,4}").unwrap().values, [Number(3.0)]);
    assert_eq!(
        run(&model, at, "=SEQUENCE(,2,,3)").unwrap().values,
        [Number(1.0), Number(4.0)]
    );
    assert_eq!(
        run(&model, at, "=SEQUENCE(0)").unwrap().values,
        [Error("#CALC!".into())]
    );
    assert_eq!(run(&model, at, "=SEQUENCE(9,8)"), Err(EvalError::Limit));
    assert_eq!(run(&model, at, "=A:A"), Err(EvalError::Limit));
}

#[test]
fn spill_references_probe_the_anchor_before_looking_up_shape_and_reuse_its_value() {
    let (model, at) = book();
    let anchor = cell(at.table, 0, 0);
    let area = range(anchor, 2, 2);
    let formula = parse("=A1#").unwrap();
    let pending = evaluate(
        &formula,
        at,
        &model,
        &CLOCK,
        |address| Err(EvalError::Pending(address)),
        |_| panic!(),
        |_| panic!(),
    );
    assert_eq!(pending, Err(EvalError::Pending(anchor)));
    let mut visits = Vec::new();
    let values = evaluate(
        &formula,
        at,
        &model,
        &Context {
            cell_limit: 4,
            ..CLOCK
        },
        |address| {
            visits.push(address);
            Ok(Number(f64::from(address.row * 2 + address.column + 1)))
        },
        |address| (address == anchor).then_some(area),
        |_| panic!(),
    )
    .unwrap();
    assert_eq!(visits.len(), 4);
    assert_eq!((values.rows, values.columns), (2, 2));
    assert_eq!(values.values, [1.0, 2.0, 3.0, 4.0].map(Number));
    assert_eq!(values.dependencies, [single(anchor), area]);
    let aggregate = evaluate(
        &parse("=SUM(A1#)").unwrap(),
        at,
        &model,
        &CLOCK,
        |address| Ok(Number(f64::from(address.row * 2 + address.column + 1))),
        |_| Some(area),
        |requested| {
            assert_eq!(requested, area);
            Ok(visits.clone())
        },
    )
    .unwrap();
    assert_eq!(aggregate.values, [Number(10.0)]);
    let stale = run(&model, at, "=IFERROR(A1#,0)").unwrap();
    assert_eq!(stale.dependencies, [single(anchor)]);
    assert_eq!(stale.values, [Number(0.0)]);
}

#[test]
fn clocks_random_sites_and_nested_volatile_names_use_the_frozen_context() {
    let (mut model, at) = book();
    let second = add_sheet(&mut model, "Sheet2");
    name(&mut model, None, "Grid_1", "=3");
    name(&mut model, Some(second), "Grid_1", "=NOW()");
    name(&mut model, None, "Grid_2", "=Sheet2!Grid_1");
    for (source, expected) in [
        ("=Grid_1", false),
        ("=Grid_2", true),
        ("=RAND()", true),
        ("=TODAY()", true),
    ] {
        assert_eq!(volatile(&parse(source).unwrap(), at, &model), expected);
    }
    assert_eq!(
        run(&model, at, "=Grid_2-TODAY()").unwrap().values,
        [Number(0.75)]
    );
    let random = |site, seed| {
        let f = parse("=RAND()").unwrap();
        let output = evaluate(
            &f,
            site,
            &model,
            &Context { seed, ..CLOCK },
            |_| panic!(),
            |_| panic!(),
            |_| panic!(),
        )
        .unwrap();
        let [Number(n)] = output.values[..] else {
            panic!()
        };
        assert!((0.0..1.0).contains(&n));
        n
    };
    assert_eq!(random(at, 7), random(at, 7));
    assert_ne!(random(at, 7), random(at, 8));
    assert_ne!(random(at, 7), random(cell(second, 1, 4), 7));
    assert_ne!(
        run(&model, at, "=RAND()-RAND()").unwrap().values,
        [Number(0.0)]
    );
}

#[test]
fn long_flat_expressions_name_chains_and_cycles_use_bounded_work_stacks() {
    let (mut model, at) = book();
    let chain = format!("={}1", "1+".repeat(4000));
    assert_eq!(run(&model, at, &chain).unwrap().values, [Number(4001.0)]);
    for n in 0..1024 {
        name(
            &mut model,
            None,
            &format!("N_{n}"),
            &format!("=N_{}", n + 1),
        );
    }
    let formula = parse("=N_0").unwrap();
    name(&mut model, None, "N_1024", "=NOW()");
    assert!(volatile(&formula, at, &model));
    assert_eq!(run(&model, at, "=N_0").unwrap().values, [Number(CLOCK.now)]);
    name(&mut model, None, "N_1024", "=N_0");
    assert!(!volatile(&formula, at, &model));
    assert_eq!(
        run(&model, at, "=N_0").unwrap().values,
        [Error("#NAME?".into())]
    );
}

#[test]
fn cancellation_only_applies_at_the_outer_addition_or_subtraction() {
    let (model, at) = book();
    for (formula, expected) in [
        ("=1.333+1.225-1.333-1.225", 0.0),
        ("=1+2^-52-1", 0.0),
        ("=1+2^-50-1", 0.0),
        ("=1+2^-49-1", 2f64.powi(-49)),
        ("=(1+2^-52-1)", f64::EPSILON),
        ("=1+2^-52-1+0", f64::EPSILON),
        ("=LET(xx,1+2^-52-1,xx)", f64::EPSILON),
        ("=LAMBDA(xx,xx-1)(1+2^-52)", 0.0),
        ("=3300+5E-13", 3300.0 + 5E-13),
        ("=(43.1-43.2)+1", (43.1 - 43.2) + 1.0),
        ("=1E-300*1E-10", 0.0),
        ("=-0", 0.0),
    ] {
        let output = run(&model, at, formula).unwrap();
        let [Number(n)] = output.values.as_slice() else {
            panic!("{formula}: {output:?}")
        };
        assert_eq!(n.to_bits(), expected.to_bits(), "{formula}");
    }
}

#[test]
fn comparison_uses_significant_digits_without_zeroing_intermediate_results() {
    let (model, at) = book();
    for (formula, expected) in [
        ("=1+2^-52-1=0", false),
        ("=(3300+5E-13)=3300", true),
        ("=IF(3300+5E-13=3300,TRUE,FALSE)", true),
        ("=-3300-5E-13=-3300", true),
        ("=1E-300=0", false),
        ("=1+2^-46>1", true),
    ] {
        assert_eq!(
            run(&model, at, formula).unwrap().values,
            [Boolean(expected)],
            "{formula}"
        );
    }
}
