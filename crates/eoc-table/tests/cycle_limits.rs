use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{
    CalculatedValue as Value, CalculationSettings, CellAddress as Address, CellRange, CellValue,
    Document, FormulaKind, FormulaRegion, Model, Object, ObjectId, Table, Worksheet,
};
use eoc_table::{
    calculation::{Calculator, Command, Failure, Iteration, Report, Stop},
    edit::set_value,
    eval::Context,
};

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn single(address: Address) -> CellRange {
    CellRange {
        table: address.table,
        first_row: address.row,
        first_column: address.column,
        row_count: 1,
        column_count: 1,
    }
}

fn add(model: &mut Model, name: &str, table: Table) -> ObjectId {
    let id = model.insert(Object::Table(table)).unwrap();
    model
        .set_sheet(
            id,
            Worksheet {
                name: name.into(),
                visibility: Default::default(),
                protection: Default::default(),
            },
        )
        .unwrap();
    id
}

fn iteration(count: u32, delta: f64) -> CalculationSettings {
    CalculationSettings {
        iterate: true,
        iterate_count: count,
        iterate_delta: delta,
        ..Default::default()
    }
}

fn row<const N: usize>(
    formulas: [&str; N],
    settings: CalculationSettings,
) -> (Document, [Address; N]) {
    let mut table = Table::new(1, N as u32).unwrap();
    for (column, text) in formulas.into_iter().enumerate() {
        table
            .set_value(0, column as u32, CellValue::Formula(text.into()))
            .unwrap();
    }
    let mut model = Model::default();
    let id = add(&mut model, "Sheet1", table);
    model.set_calculation_settings(settings).unwrap();
    (
        Document::new(model).unwrap(),
        std::array::from_fn(|i| at(id, 0, i as u32)),
    )
}

fn run(engine: &mut Calculator, doc: &Document, command: Command) -> Report {
    with_limit(engine, doc, command, 4_096)
}

fn with_limit(
    engine: &mut Calculator,
    doc: &Document,
    command: Command,
    cell_limit: usize,
) -> Report {
    engine
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            command,
            Context {
                now: 45_623.5,
                seed: 57,
                cell_limit,
            },
        )
        .unwrap()
}

fn number(report: &Report, address: Address, expected: f64) {
    assert_eq!(
        report.snapshot.confirmed_result(address),
        Some(&Value::Number(expected)),
        "{address:?}"
    );
}

#[test]
fn disabled_cycles_include_each_live_branch_without_recruiting_lazy_or_downstream_cells() {
    let (doc, [a, b, c, d, e, f, g, h]) = row(
        [
            "=B1+C1",
            "=A1",
            "=IF(TRUE,D1,E1)",
            r#"=INDIRECT("A1")"#,
            "=IF(FALSE,A1,7)",
            "=A1+1",
            "=G1+1",
            "=E1*2",
        ],
        CalculationSettings::default(),
    );
    let mut engine = Calculator::default();
    let result = run(&mut engine, &doc, Command::Rebuild);
    assert_eq!(result.cycles.len(), 2);
    assert_eq!(result.cycles[0].members, [a, b, c, d]);
    assert_eq!(result.cycles[1].members, [g]);
    for cycle in &result.cycles {
        assert_eq!(
            (cycle.stop, cycle.iterations, cycle.change),
            (Stop::Disabled, 0, None)
        );
        assert!(cycle.estimates.is_empty());
        for &cell in &cycle.members {
            assert_eq!(result.failures[&cell], Failure::Cycle(Stop::Disabled));
            assert!(result.snapshot.confirmed_result(cell).is_none());
        }
    }
    assert_eq!(result.failures[&f], Failure::Dependency(a));
    assert_eq!(result.evaluated, BTreeSet::from([e, h]));
    number(&result, e, 7.);
    number(&result, h, 14.);
    assert_eq!(engine.pending(), &BTreeSet::from([a, b, c, d, f, g]));
    doc.edit(result.snapshot.version(), |tx| {
        set_value(tx, a, CellValue::Number(5.))
    })
    .unwrap();
    let next = run(&mut engine, &doc, Command::Edit);
    assert_eq!(next.cycles.len(), 1);
    assert_eq!(next.cycles[0].members, [g]);
    number(&next, b, 5.);
    number(&next, c, 5.);
    number(&next, d, 5.);
    number(&next, f, 6.);
}

#[test]
fn a_suspended_branched_cycle_resumes_after_an_independent_precedent_cycle_converges() {
    let (doc, [a, b, c, d, e, f, g, h]) = row(
        [
            "=(B1+C1+F1)/4",
            "=A1",
            "=A1",
            "=A1+1",
            "=E1+1",
            "=(G1+2)/2",
            "=F1",
            "=IF(FALSE,E1,42)",
        ],
        iteration(5, 0.25),
    );
    let mut engine = Calculator::default();
    let result = run(&mut engine, &doc, Command::Range(single(d)));
    assert_eq!(result.cycles.len(), 2);
    let upstream = &result.cycles[0];
    assert_eq!(upstream.members, [f, g]);
    assert_eq!(
        (upstream.stop, upstream.iterations, upstream.change),
        (Stop::Converged, 3, Some(0.25))
    );
    let downstream = &result.cycles[1];
    assert_eq!(downstream.members, [a, b, c]);
    assert_eq!(
        (downstream.stop, downstream.iterations, downstream.change),
        (Stop::Converged, 2, Some(0.21875))
    );
    assert_eq!(result.evaluated, BTreeSet::from([a, b, c, d, f, g]));
    assert!(result.failures.is_empty());
    for cell in [f, g] {
        number(&result, cell, 1.75);
    }
    for cell in [a, b, c] {
        number(&result, cell, 0.65625);
    }
    number(&result, d, 1.65625);
    assert_eq!(engine.pending(), &BTreeSet::from([e, h]));
    let next = run(&mut engine, &doc, Command::Edit);
    assert_eq!(next.cycles.len(), 1);
    assert_eq!(next.cycles[0].members, [e]);
    assert_eq!(next.cycles[0].stop, Stop::Limit);
    assert_eq!(next.cycles[0].iterations, 5);
    assert_eq!(next.cycles[0].change, Some(1.));
    assert_eq!(next.cycles[0].estimates[&e], Value::Number(5.));
    assert!(next.snapshot.confirmed_result(e).is_none());
    assert_eq!(engine.pending(), &BTreeSet::from([e]));
    number(&next, h, 42.);
    number(&next, d, 1.65625);
}

#[test]
fn workbook_order_and_numeric_cache_determine_the_first_sweep_even_with_reversed_chain_hints() {
    for reverse in [false, true] {
        let mut model = Model::default();
        let mut first = Table::new(1, 1).unwrap();
        first
            .set_value(0, 0, CellValue::Formula("=Sheet2!A1+1".into()))
            .unwrap();
        let a = at(add(&mut model, "Sheet1", first), 0, 0);
        let mut second = Table::new(1, 1).unwrap();
        second
            .set_value(0, 0, CellValue::Formula("=Sheet1!A1*2".into()))
            .unwrap();
        let b = at(add(&mut model, "Sheet2", second), 0, 0);
        if reverse {
            model.move_to(b.table, 0).unwrap();
        }
        model
            .record_formula_cache(single(a), Some(Value::Number(3.)))
            .unwrap();
        model
            .record_formula_cache(single(b), Some(Value::Number(4.)))
            .unwrap();
        model.set_calculation_settings(iteration(1, 0.)).unwrap();
        let (order, x, y, delta) = if reverse {
            ([b, a], 7., 6., 4.)
        } else {
            ([a, b], 5., 10., 6.)
        };
        model
            .record_calculation_chain(vec![order[1], order[0]])
            .unwrap();
        let doc = Document::new(model).unwrap();
        let mut engine = Calculator::default();
        let result = run(&mut engine, &doc, Command::Range(single(order[1])));
        assert_eq!(result.cycles.len(), 1);
        let cycle = &result.cycles[0];
        assert_eq!(cycle.members, order);
        assert_eq!(
            (cycle.stop, cycle.iterations, cycle.change),
            (Stop::Limit, 1, Some(delta))
        );
        assert_eq!(
            cycle.estimates,
            BTreeMap::from([(a, Value::Number(x)), (b, Value::Number(y))])
        );
        assert!(result.evaluated.is_empty());
        for cell in order {
            assert_eq!(result.failures[&cell], Failure::Cycle(Stop::Limit));
            assert!(result.snapshot.confirmed_result(cell).is_none());
        }
        let full = run(&mut engine, &doc, Command::Rebuild);
        assert_eq!(result.cycles, full.cycles);
        assert_eq!(result.failures, full.failures);
    }
}

#[test]
fn the_latest_numeric_result_precedes_the_file_cache_and_the_limit_is_inclusive() {
    let mut model = Model::default();
    let mut table = Table::new(1, 2).unwrap();
    table
        .set_value(0, 0, CellValue::Formula("=A1/2+1".into()))
        .unwrap();
    table
        .set_value(0, 1, CellValue::Formula("=B1/2+1".into()))
        .unwrap();
    let id = add(&mut model, "Sheet1", table);
    let a = at(id, 0, 0);
    let b = at(id, 0, 1);
    model
        .record_formula_cache(single(a), Some(Value::Number(1.)))
        .unwrap();
    model
        .record_formula_cache(single(b), Some(Value::Text("9".into())))
        .unwrap();
    model.set_calculation_settings(iteration(1, 0.5)).unwrap();
    let doc = Document::new(model).unwrap();
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Full);
    assert_eq!(first.cycles[0].stop, Stop::Converged);
    assert_eq!(first.cycles[0].iterations, 1);
    assert_eq!(first.cycles[0].change, Some(0.5));
    number(&first, a, 1.5);
    assert_eq!(first.cycles[1].stop, Stop::Limit);
    assert_eq!(first.cycles[1].estimates[&b], Value::Number(1.));
    assert!(first.snapshot.confirmed_result(b).is_none());
    engine.iteration = Some(Iteration {
        max_iterations: 2,
        max_change: 0.5,
    });
    let second = run(&mut engine, &doc, Command::Full);
    assert!(second.failures.is_empty());
    assert_eq!(second.cycles[0].iterations, 1);
    assert_eq!(second.cycles[1].iterations, 2);
    number(&second, a, 1.75);
    number(&second, b, 1.5);
    number(&first, a, 1.5);
}

#[test]
fn type_changes_require_a_stable_sweep_and_error_values_remain_typed() {
    let (doc, [a, b, c, d]) = row(
        ["=IF(A1=0,TRUE,TRUE)", "=1/B1", "=IF(C1=0,1,0)", "=B1+1"],
        iteration(1, 0.),
    );
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Full);
    assert_eq!(first.cycles.len(), 3);
    assert_eq!(first.cycles[0].change, None);
    assert_eq!(first.cycles[0].estimates[&a], Value::Boolean(true));
    assert_eq!(first.cycles[1].change, None);
    assert_eq!(
        first.cycles[1].estimates[&b],
        Value::Error("#DIV/0!".into())
    );
    assert!(first.cycles.iter().all(|c| c.stop == Stop::Limit));
    assert_eq!(first.failures[&d], Failure::Dependency(b));
    engine.iteration = Some(Iteration {
        max_iterations: 4,
        max_change: 0.,
    });
    let second = run(&mut engine, &doc, Command::Recalculate);
    for group in &second.cycles[..2] {
        assert_eq!(
            (group.stop, group.iterations, group.change),
            (Stop::Converged, 2, Some(0.))
        );
    }
    assert_eq!(
        second.snapshot.confirmed_result(a),
        Some(&Value::Boolean(true))
    );
    for cell in [b, d] {
        assert_eq!(
            second.snapshot.confirmed_result(cell),
            Some(&Value::Error("#DIV/0!".into()))
        );
    }
    let oscillating = &second.cycles[2];
    assert_eq!(oscillating.members, [c]);
    assert_eq!(
        (oscillating.stop, oscillating.iterations, oscillating.change),
        (Stop::Limit, 4, Some(1.))
    );
    assert_eq!(oscillating.estimates[&c], Value::Number(0.));
    assert!(second.snapshot.confirmed_result(c).is_none());
}

#[test]
fn a_branch_first_used_on_a_later_sweep_extends_the_group_but_untaken_branches_stay_out() {
    let (doc, [a, b, c, d, e]) = row(
        [
            "=IF(B1>=1,C1,1)",
            "=A1",
            "=A1",
            "=IF(FALSE,SUM(A1:E1),42)",
            "=IF(A1=0,E1,D1)",
        ],
        iteration(2, 0.),
    );
    let mut engine = Calculator::default();
    let result = run(&mut engine, &doc, Command::Range(single(e)));
    assert!(result.failures.is_empty());
    assert_eq!(result.cycles.len(), 1);
    let cycle = &result.cycles[0];
    assert_eq!(cycle.members, [a, b, c]);
    assert_eq!(
        (cycle.stop, cycle.iterations, cycle.change),
        (Stop::Converged, 2, Some(0.))
    );
    for cell in [a, b, c] {
        number(&result, cell, 1.);
    }
    for cell in [d, e] {
        number(&result, cell, 42.);
    }
    assert_eq!(engine.dependents(c), BTreeSet::from([a]));
    assert!(engine.dependents(e).is_empty());
    assert!(engine.dependencies(d).is_empty());
}

#[test]
fn an_unconverged_precedent_does_not_merge_or_publish_the_waiting_component() {
    let (doc, [a, b, c, d, e, f, g]) = row(
        ["=B1+E1", "=A1", "=A1+1", "=7", "=F1+1", "=E1", "=D1+1"],
        iteration(3, 0.),
    );
    let mut engine = Calculator::default();
    let result = run(&mut engine, &doc, Command::Rebuild);
    assert_eq!(result.cycles.len(), 1);
    let stopped = &result.cycles[0];
    assert_eq!(stopped.members, [e, f]);
    assert_eq!(
        (stopped.stop, stopped.iterations, stopped.change),
        (Stop::Limit, 3, Some(1.))
    );
    assert_eq!(
        stopped.estimates,
        BTreeMap::from([(e, Value::Number(3.)), (f, Value::Number(3.))])
    );
    for dependency in [a, b] {
        assert_eq!(result.failures[&dependency], Failure::Dependency(e));
    }
    assert_eq!(result.failures[&c], Failure::Dependency(a));
    assert_eq!(result.evaluated, BTreeSet::from([d, g]));
    for unresolved in [a, b, c, e, f] {
        assert!(result.snapshot.confirmed_result(unresolved).is_none());
    }
    number(&result, g, 8.);
    doc.edit(result.snapshot.version(), |tx| {
        set_value(tx, e, CellValue::Number(0.))
    })
    .unwrap();
    let recovered = run(&mut engine, &doc, Command::Edit);
    assert!(recovered.failures.is_empty());
    assert_eq!(recovered.cycles.len(), 1);
    assert_eq!(recovered.cycles[0].members, [a, b]);
    assert_eq!(recovered.cycles[0].stop, Stop::Converged);
    number(&recovered, c, 1.);
    number(&recovered, f, 0.);
    number(&recovered, g, 8.);
}

#[test]
fn requesting_a_formula_does_not_activate_a_dormant_cycle_on_a_precedent_branch() {
    let (doc, [a, b, c, d, e]) = row(
        ["=B1", "=IF(D1,A1,3)", "=A1+1", "=FALSE", "=E1+1"],
        CalculationSettings::default(),
    );
    let mut engine = Calculator::default();
    let initial = run(&mut engine, &doc, Command::Range(single(c)));
    assert!(initial.cycles.is_empty());
    assert!(initial.failures.is_empty());
    assert_eq!(engine.pending(), &BTreeSet::from([e]));
    number(&initial, c, 4.);
    doc.edit(initial.snapshot.version(), |tx| {
        set_value(tx, d, CellValue::Boolean(true))
    })
    .unwrap();
    let blocked = run(&mut engine, &doc, Command::Range(single(c)));
    assert_eq!(blocked.cycles.len(), 1);
    assert_eq!(blocked.cycles[0].members, [a, b]);
    assert_eq!(blocked.cycles[0].stop, Stop::Disabled);
    assert_eq!(blocked.failures[&c], Failure::Dependency(a));
    assert!(blocked.snapshot.confirmed_result(c).is_none());
    doc.edit(blocked.snapshot.version(), |tx| {
        set_value(tx, d, CellValue::Boolean(false))
    })
    .unwrap();
    let restored = run(&mut engine, &doc, Command::Range(single(c)));
    assert!(restored.cycles.is_empty());
    assert!(restored.failures.is_empty());
    assert_eq!(engine.pending(), &BTreeSet::from([e]));
    number(&restored, c, 4.);
}

#[test]
fn a_small_thread_stack_handles_a_long_reverse_chain_ending_in_a_large_component() {
    const PREFIX: u32 = 16_384;
    const RING: u32 = 2_048;
    std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| {
            let mut grid = Table::new(PREFIX + RING, 2).unwrap();
            for row in 0..PREFIX {
                grid.set_value(row, 0, CellValue::Formula(format!("=A{}+1", row + 2)))
                    .unwrap();
            }
            for row in PREFIX..PREFIX + RING {
                let next = if row + 1 == PREFIX + RING {
                    PREFIX
                } else {
                    row + 1
                };
                grid.set_value(row, 0, CellValue::Formula(format!("=A{}", next + 1)))
                    .unwrap();
            }
            grid.set_value(0, 1, CellValue::Formula("=1+1".into()))
                .unwrap();
            let mut model = Model::default();
            let id = add(&mut model, "Sheet1", grid);
            model.set_calculation_settings(iteration(1, 0.)).unwrap();
            let doc = Document::new(model).unwrap();
            let head = at(id, 0, 0);
            let mut engine = Calculator::default();
            let result = run(&mut engine, &doc, Command::Range(single(head)));
            assert!(result.failures.is_empty());
            assert_eq!(result.evaluated.len(), (PREFIX + RING) as usize);
            assert_eq!(result.cycles.len(), 1);
            let component = &result.cycles[0];
            assert_eq!(
                (component.stop, component.iterations, component.change),
                (Stop::Converged, 1, Some(0.))
            );
            assert_eq!(component.members.len(), RING as usize);
            assert!(
                component
                    .members
                    .iter()
                    .copied()
                    .eq((PREFIX..PREFIX + RING).map(|row| at(id, row, 0)))
            );
            assert_eq!(engine.pending(), &BTreeSet::from([at(id, 0, 1)]));
            number(&result, head, f64::from(PREFIX));
            number(&result, at(id, PREFIX - 1, 0), 1.);
            number(&result, at(id, PREFIX + RING - 1, 0), 0.);
        })
        .unwrap()
        .join()
        .unwrap();
}

fn fixed(column: u32) -> FormulaRegion {
    FormulaRegion {
        rows: 0..2,
        columns: column..column + 1,
        kind: FormulaKind::Array,
    }
}

fn fixed_model(
    formulas: &[&str],
    regions: Vec<FormulaRegion>,
    settings: CalculationSettings,
) -> (Model, ObjectId) {
    let mut model = Model::default();
    let mut grid = Table::new(2, formulas.len() as u32).unwrap();
    for (column, &code) in formulas.iter().enumerate() {
        if !code.is_empty() {
            grid.set_value(0, column as u32, CellValue::Formula(code.into()))
                .unwrap();
        }
    }
    grid.set_formula_regions(regions).unwrap();
    let id = add(&mut model, "Sheet1", grid);
    model.set_calculation_settings(settings).unwrap();
    (model, id)
}

#[test]
fn a_divergent_fixed_array_keeps_the_last_member_estimates_without_confirming_them() {
    let (model, id) = fixed_model(
        &["=A2+1", "=A1+1", "=6*7"],
        vec![fixed(0)],
        CalculationSettings::default(),
    );
    let [anchor, user, free] = std::array::from_fn(|i| at(id, 0, i as u32));
    let doc = Document::new(model).unwrap();
    let mut engine = Calculator::default();
    let disabled = run(&mut engine, &doc, Command::Full);
    assert_eq!(disabled.cycles.len(), 1);
    assert_eq!(disabled.cycles[0].members, [anchor]);
    assert_eq!(disabled.cycles[0].stop, Stop::Disabled);
    number(&disabled, free, 42.);
    engine.iteration = Some(Iteration {
        max_iterations: 3,
        max_change: 0.,
    });
    let limited = run(&mut engine, &doc, Command::Full);
    assert_eq!(limited.cycles.len(), 1);
    let cycle = &limited.cycles[0];
    assert_eq!(cycle.members, [anchor]);
    assert_eq!(
        (cycle.stop, cycle.iterations, cycle.change),
        (Stop::Limit, 3, Some(1.))
    );
    assert_eq!(
        cycle.estimates,
        BTreeMap::from([
            (anchor, Value::Number(3.)),
            (at(id, 1, 0), Value::Number(3.))
        ])
    );
    assert_eq!(limited.failures[&anchor], Failure::Cycle(Stop::Limit));
    assert_eq!(limited.failures[&user], Failure::Dependency(anchor));
    assert_eq!(limited.evaluated, BTreeSet::from([free]));
    assert!(limited.snapshot.spill(anchor).is_none());
    assert!(limited.snapshot.confirmed_result(anchor).is_none());
    assert!(limited.snapshot.confirmed_result(at(id, 1, 0)).is_none());
    number(&limited, free, 42.);
    let exhausted = with_limit(&mut engine, &doc, Command::Full, 1);
    assert_eq!(exhausted.failures[&anchor], Failure::Limit);
    assert_eq!(exhausted.failures[&user], Failure::Dependency(anchor));
    assert_eq!(exhausted.evaluated, BTreeSet::from([free]));
    assert!(exhausted.cycles.is_empty());
    assert!(exhausted.snapshot.spill(anchor).is_none());
    assert!(exhausted.snapshot.confirmed_result(at(id, 1, 0)).is_none());
    number(&exhausted, free, 42.);
}

#[test]
fn every_fixed_array_cell_uses_its_cache_and_contributes_to_max_change() {
    let (mut model, id) = fixed_model(
        &["=A1:B2/2+{0,1;2,3}", "", "=B2*2", "=SUM(A1:B2)"],
        vec![FormulaRegion {
            columns: 0..2,
            ..fixed(0)
        }],
        iteration(3, 0.25),
    );
    let cells = [at(id, 0, 0), at(id, 0, 1), at(id, 1, 0), at(id, 1, 1)];
    for (cell, seed) in cells.into_iter().zip([0., 2., 4., 4.]) {
        model
            .record_formula_cache(single(cell), Some(Value::Number(seed)))
            .unwrap();
    }
    let doc = Document::new(model).unwrap();
    let result = run(&mut Calculator::default(), &doc, Command::Full);
    assert!(result.failures.is_empty());
    assert_eq!(result.cycles.len(), 1);
    let cycle = &result.cycles[0];
    assert_eq!(cycle.members, [cells[0]]);
    assert_eq!(
        (cycle.stop, cycle.iterations, cycle.change),
        (Stop::Converged, 3, Some(0.25))
    );
    assert_eq!(cycle.estimates.len(), 4);
    for (cell, expected) in cells.into_iter().zip([0., 2., 4., 5.75]) {
        assert_eq!(cycle.estimates[&cell], Value::Number(expected));
        number(&result, cell, expected);
    }
    assert_eq!(
        result.snapshot.spill(cells[0]),
        Some(CellRange {
            row_count: 2,
            column_count: 2,
            ..single(cells[0])
        })
    );
    number(&result, at(id, 0, 2), 11.5);
    number(&result, at(id, 0, 3), 11.75);
}

#[test]
fn a_range_sum_reads_the_whole_provisional_block_exactly_once_before_and_after_publication() {
    let (model, id) = fixed_model(
        &["=SUM(A1:A2)/4+1", "=SUM(A1:A2)"],
        vec![fixed(0)],
        iteration(4, 0.125),
    );
    let doc = Document::new(model).unwrap();
    let (anchor, member, user) = (at(id, 0, 0), at(id, 1, 0), at(id, 0, 1));
    let mut engine = Calculator::default();
    let first = with_limit(&mut engine, &doc, Command::Range(single(member)), 2);
    assert!(first.failures.is_empty());
    assert_eq!(first.evaluated, BTreeSet::from([anchor]));
    assert_eq!(first.cycles.len(), 1);
    assert_eq!(
        (first.cycles[0].iterations, first.cycles[0].change),
        (4, Some(0.125))
    );
    number(&first, anchor, 1.875);
    number(&first, member, 1.875);
    assert!(first.snapshot.confirmed_result(user).is_none());
    let again = with_limit(&mut engine, &doc, Command::Full, 2);
    assert!(again.failures.is_empty());
    assert_eq!(again.cycles.len(), 1);
    assert_eq!(
        (again.cycles[0].iterations, again.cycles[0].change),
        (1, Some(0.0625))
    );
    number(&again, anchor, 1.9375);
    number(&again, member, 1.9375);
    number(&again, user, 3.875);
}

#[test]
fn a_later_fixed_block_does_not_run_its_earlier_scalar_peer_twice_when_first_published() {
    let (model, id) = fixed_model(
        &["=B2", "=A1/2+1", "=B2*2"],
        vec![fixed(1)],
        iteration(4, 0.25),
    );
    let doc = Document::new(model).unwrap();
    let (scalar, anchor, member) = (at(id, 0, 0), at(id, 0, 1), at(id, 1, 1));
    let mut engine = Calculator::default();
    let result = with_limit(&mut engine, &doc, Command::Full, 2);
    assert!(result.failures.is_empty());
    assert!(engine.pending().is_empty());
    assert_eq!(result.cycles.len(), 1);
    let cycle = &result.cycles[0];
    assert_eq!(cycle.members, [scalar, anchor]);
    assert_eq!(
        (cycle.stop, cycle.iterations, cycle.change),
        (Stop::Converged, 4, Some(0.25))
    );
    assert_eq!(
        cycle.estimates,
        BTreeMap::from([
            (scalar, Value::Number(1.75)),
            (anchor, Value::Number(1.875)),
            (member, Value::Number(1.875))
        ])
    );
    number(&result, scalar, 1.75);
    number(&result, anchor, 1.875);
    number(&result, member, 1.875);
    number(&result, at(id, 0, 2), 3.75);
}

#[test]
fn an_upstream_fixed_cycle_converges_before_its_dependent_block_resumes() {
    let (model, id) = fixed_model(
        &["=A2/2+B2/2", "=B2/2+1", "=A2+B2"],
        vec![fixed(0), fixed(1)],
        iteration(3, 0.25),
    );
    let doc = Document::new(model).unwrap();
    let mut engine = Calculator::default();
    let result = with_limit(&mut engine, &doc, Command::Full, 2);
    assert!(result.failures.is_empty());
    assert!(engine.pending().is_empty());
    assert_eq!(result.cycles.len(), 2);
    for (cycle, (column, n, change)) in result
        .cycles
        .iter()
        .zip([(1, 1.75, 0.25), (0, 1.53125, 0.21875)])
    {
        assert_eq!(cycle.members, [at(id, 0, column)]);
        assert_eq!(
            (cycle.stop, cycle.iterations, cycle.change),
            (Stop::Converged, 3, Some(change))
        );
        assert_eq!(cycle.estimates.len(), 2);
        for row in 0..2 {
            let cell = at(id, row, column);
            assert_eq!(cycle.estimates[&cell], Value::Number(n));
            number(&result, cell, n);
        }
    }
    number(&result, at(id, 0, 2), 3.28125);
}

#[test]
fn fixed_blocks_in_the_same_cycle_share_a_seed_budget_and_recover_after_local_exhaustion() {
    let (mut model, id) = fixed_model(
        &["=B2+1", "=A2-1", "=6*7"],
        vec![fixed(0), fixed(1)],
        iteration(2, 0.),
    );
    model
        .record_formula_cache(single(at(id, 1, 0)), Some(Value::Number(9.)))
        .unwrap();
    model
        .record_formula_cache(single(at(id, 1, 1)), Some(Value::Number(1.)))
        .unwrap();
    let doc = Document::new(model).unwrap();
    let a = at(id, 0, 0);
    let b = at(id, 0, 1);
    let mut engine = Calculator::default();
    let short = with_limit(&mut engine, &doc, Command::Full, 3);
    assert_eq!(
        short.failures,
        BTreeMap::from([(a, Failure::Limit), (b, Failure::Limit)])
    );
    assert!(short.cycles.is_empty());
    for address in [a, b] {
        assert!(short.snapshot.spill(address).is_none());
        assert!(short.snapshot.confirmed_result(address).is_none());
    }
    number(&short, at(id, 0, 2), 42.);
    let full = with_limit(&mut engine, &doc, Command::Range(single(at(id, 1, 1))), 4);
    assert!(full.failures.is_empty());
    assert_eq!(full.cycles.len(), 1);
    let cycle = &full.cycles[0];
    assert_eq!(cycle.members, [a, b]);
    assert_eq!(
        (cycle.stop, cycle.iterations, cycle.change),
        (Stop::Converged, 2, Some(0.))
    );
    assert_eq!(cycle.estimates.len(), 4);
    for (cell, n) in [(a, 2.), (b, 1.), (at(id, 1, 0), 2.), (at(id, 1, 1), 1.)] {
        assert_eq!(cycle.estimates[&cell], Value::Number(n));
        number(&full, cell, n);
    }
}

#[test]
fn a_non_numeric_member_must_retain_its_type_and_value_for_a_whole_sweep() {
    let (model, id) = fixed_model(&["=IF(A1=0,{0;TRUE},1)"], vec![fixed(0)], iteration(1, 0.));
    let doc = Document::new(model).unwrap();
    let (anchor, member) = (at(id, 0, 0), at(id, 1, 0));
    let mut engine = Calculator::default();
    let short = run(&mut engine, &doc, Command::Full);
    assert_eq!(short.failures[&anchor], Failure::Cycle(Stop::Limit));
    assert_eq!(short.cycles[0].change, None);
    assert_eq!(short.cycles[0].estimates[&member], Value::Boolean(true));
    assert!(short.snapshot.confirmed_result(member).is_none());
    engine.iteration = Some(Iteration {
        max_iterations: 2,
        max_change: 0.,
    });
    let stable = run(&mut engine, &doc, Command::Full);
    assert!(stable.failures.is_empty());
    assert_eq!(
        (stable.cycles[0].iterations, stable.cycles[0].change),
        (2, Some(0.))
    );
    number(&stable, anchor, 0.);
    assert_eq!(
        stable.snapshot.confirmed_result(member),
        Some(&Value::Boolean(true))
    );
}
