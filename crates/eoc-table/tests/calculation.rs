use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as V, CellAddress as A, CellRange, CellValue as Data, Document, ModelError,
    ObjectId, Snapshot,
};
use eoc_table::calculation::{Calculator, Command, Error, Failure, Iteration, Mode, Report, Stop};
use eoc_table::edit::{merge, set_value, split};
use eoc_table::eval::Context;
use eoc_table::workbook::{add_sheet, define_name, new_workbook, table};

const CONTEXT: Context = Context {
    now: 45888.75,
    seed: 7,
    cell_limit: 16384,
};

fn addr(table: ObjectId, row: u32, column: u32) -> A {
    A { table, row, column }
}
fn area(at: A, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        row_count: rows,
        column_count: columns,
    }
}
fn book<const N: usize>() -> (Document, [A; N]) {
    let doc = new_workbook().unwrap();
    let id = doc.snapshot().unwrap().model().order()[0];
    (doc, std::array::from_fn(|i| addr(id, 0, i as u32)))
}
fn formula(s: &str) -> Data {
    Data::Formula(s.into())
}
fn edit(doc: &Document, data: impl IntoIterator<Item = (A, Data)>) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        for (cell, value) in data {
            set_value(tx, cell, value)?;
        }
        Ok(())
    })
    .unwrap()
}
fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    calc.calculate(doc, doc.snapshot().unwrap().version(), command, CONTEXT)
        .unwrap()
}
fn number(s: &Snapshot, at: A, n: f64) {
    assert_eq!(s.confirmed_result(at), Some(&V::Number(n)), "{at:?}");
}

#[test]
fn whole_columns_include_new_remote_cells_but_exclude_other_inputs() {
    let (doc, [a, b, c, d, e]) = book();
    edit(
        &doc,
        [
            (a, Data::Number(2.0)),
            (c, formula("=SUM(A:A)")),
            (d, formula("=C1*2")),
            (e, formula("=B1+7")),
        ],
    );
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Edit);
    assert!(first.rebuilt);
    assert_eq!(first.evaluated, BTreeSet::from([c, d, e]));
    assert_eq!(calc.dependencies(c), &[area(a, 1048576, 1)]);
    number(&first.snapshot, d, 4.0);
    let last = addr(a.table, 1048575, 0);
    assert_eq!(calc.dependents(last), BTreeSet::from([c]));
    assert_eq!(calc.dependents(b), BTreeSet::from([e]));
    edit(&doc, [(last, Data::Number(3.0))]);
    let changed = run(&mut calc, &doc, Command::Edit);
    assert!(!changed.rebuilt);
    assert_eq!(changed.evaluated, BTreeSet::from([c, d]));
    number(&changed.snapshot, d, 10.0);
    number(&changed.snapshot, e, 7.0);
    assert!(calc.pending().is_empty());
    assert!(
        run(&mut calc, &doc, Command::Recalculate)
            .evaluated
            .is_empty()
    );
    let full = run(&mut calc, &doc, Command::Full);
    assert!(!full.rebuilt);
    assert_eq!(full.evaluated.len(), 3);
    let rebuilt = run(&mut calc, &doc, Command::Rebuild);
    assert!(rebuilt.rebuilt);
    assert_eq!(rebuilt.evaluated, full.evaluated);
    number(&rebuilt.snapshot, c, 5.0);
}

#[test]
fn range_computes_prerequisites_only_and_withdraws_affected_dependents() {
    let (doc, [a, b, c, d, e]) = book();
    let first = edit(
        &doc,
        [
            (a, Data::Number(2.0)),
            (b, formula("=A1+1")),
            (c, formula("=B1^2")),
            (d, formula("=C1+2")),
            (e, formula("=1+1")),
        ],
    );
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::Manual);
    let idle = run(&mut calc, &doc, Command::Edit);
    assert!(idle.evaluated.is_empty());
    assert_eq!(idle.snapshot.version().revision, first.version().revision);
    assert_eq!(idle.snapshot.pending_formulas().count(), 4);
    assert_eq!(calc.pending().len(), 4);
    let partial = run(&mut calc, &doc, Command::Range(area(c, 1, 1)));
    assert_eq!(partial.evaluated, BTreeSet::from([b, c]));
    number(&partial.snapshot, c, 9.0);
    assert!(partial.snapshot.confirmed_result(d).is_none());
    let rest = run(&mut calc, &doc, Command::Recalculate);
    number(&rest.snapshot, d, 11.0);
    assert_eq!(rest.evaluated, BTreeSet::from([d, e]));
    edit(&doc, [(a, Data::Number(3.0))]);
    let pending = run(&mut calc, &doc, Command::Edit);
    assert!(pending.evaluated.is_empty());
    number(&pending.snapshot, e, 2.0);
    assert_eq!(pending.snapshot.result(d), Some(&V::Number(11.0)));
    assert_eq!(pending.snapshot.confirmed_result(d), None);
    let rerun = run(&mut calc, &doc, Command::Range(area(c, 1, 1)));
    number(&rerun.snapshot, c, 16.0);
    assert_eq!(calc.pending(), &BTreeSet::from([d]));
    number(
        &run(&mut calc, &doc, Command::Recalculate).snapshot,
        d,
        18.0,
    );
}

#[test]
fn branches_replace_edges_and_indirect_targets_are_volatile() {
    let (doc, [a, b, c, d, e, f, g, h]) = book();
    edit(
        &doc,
        [
            (a, Data::Number(2.0)),
            (b, Data::Number(5.0)),
            (c, Data::Boolean(true)),
            (d, formula("=IF(C1,A1,B1)")),
            (e, Data::Text("A1".into())),
            (f, formula("=INDIRECT(E1)")),
            (g, formula("=F1+1")),
            (h, formula("=D1*4")),
        ],
    );
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Edit);
    number(&first.snapshot, g, 3.0);
    number(&first.snapshot, h, 8.0);
    assert_eq!(calc.dependents(a), BTreeSet::from([d, f]));
    assert!(calc.dependents(b).is_empty());
    edit(
        &doc,
        [(c, Data::Boolean(false)), (e, Data::Text("B1".into()))],
    );
    let second = run(&mut calc, &doc, Command::Edit);
    number(&second.snapshot, g, 6.0);
    number(&second.snapshot, h, 20.0);
    assert!(calc.dependents(a).is_empty());
    assert_eq!(calc.dependents(b), BTreeSet::from([d, f]));
    edit(&doc, [(a, Data::Number(77.0))]);
    let again = run(&mut calc, &doc, Command::Edit);
    assert_eq!(again.evaluated, BTreeSet::from([f, g]));
    number(&again.snapshot, d, 5.0);
}

#[test]
fn named_cross_sheet_inputs_survive_rebuild_and_context_repeats() {
    let (doc, [a, b, c, d]) = book();
    let entered = doc
        .edit(doc.snapshot().unwrap().version(), |tx| {
            let input = add_sheet(tx, "Source")?;
            set_value(tx, addr(input, 4, 3), Data::Number(21.0))?;
            define_name(tx, None, "Price", "=Source!$D$5")?;
            set_value(tx, a, formula("=Price*2"))?;
            set_value(tx, b, formula("=NOW()"))?;
            set_value(tx, c, formula("=RAND()"))?;
            set_value(tx, d, formula("=TODAY()"))
        })
        .unwrap();
    let source = addr(entered.model().sheet_by_name("Source").unwrap(), 4, 3);
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Rebuild);
    number(&first.snapshot, a, 42.0);
    number(&first.snapshot, b, 45888.75);
    number(&first.snapshot, d, 45888.0);
    assert!(calc.dependents(source).contains(&a));
    let next = run(&mut calc, &doc, Command::Recalculate);
    assert_eq!(next.evaluated, BTreeSet::from([b, c, d]));
    assert_eq!(
        first.snapshot.confirmed_result(c),
        next.snapshot.confirmed_result(c)
    );
    let changed = edit(&doc, [(source, Data::Number(17.0))]);
    let late = calc
        .calculate(
            &doc,
            changed.version(),
            Command::Edit,
            Context {
                now: 46000.0,
                seed: 8,
                ..CONTEXT
            },
        )
        .unwrap();
    number(&late.snapshot, a, 34.0);
    number(&late.snapshot, d, 46000.0);
    assert_ne!(
        first.snapshot.confirmed_result(c),
        late.snapshot.confirmed_result(c)
    );
}

#[test]
fn cycles_are_isolated_and_iteration_limit_does_not_claim_convergence() {
    let (doc, [a, b, c, d, e]) = book();
    edit(
        &doc,
        [
            (a, formula("=(B1+2)/2")),
            (b, formula("=A1")),
            (c, formula("=A1+1")),
            (d, formula("=6*7")),
            (e, formula("=E1+1")),
        ],
    );
    let mut calc = Calculator::default();
    let disabled = run(&mut calc, &doc, Command::Edit);
    assert_eq!(disabled.cycles.len(), 2);
    assert_eq!(disabled.cycles[0].members, vec![a, b]);
    assert_eq!(disabled.cycles[0].stop, Stop::Disabled);
    assert_eq!(disabled.failures[&c], Failure::Dependency(a));
    number(&disabled.snapshot, d, 42.0);
    calc.iteration = Some(Iteration {
        max_iterations: 40,
        max_change: 1e-8,
    });
    let enabled = run(&mut calc, &doc, Command::Recalculate);
    assert_eq!(enabled.cycles[0].stop, Stop::Converged);
    assert!(enabled.cycles[0].iterations < 40);
    let Some(V::Number(v)) = enabled.snapshot.confirmed_result(c) else {
        panic!()
    };
    assert!((*v - 3.0).abs() <= 1e-8);
    assert_eq!(enabled.cycles[1].stop, Stop::Limit);
    assert_eq!(enabled.cycles[1].iterations, 40);
    assert_eq!(enabled.cycles[1].estimates[&e], V::Number(40.0));
    assert_eq!(enabled.snapshot.confirmed_result(e), None);
    assert_eq!(calc.pending(), &BTreeSet::from([e]));
    edit(&doc, [(e, formula("=1/0"))]);
    let fixed = run(&mut calc, &doc, Command::Edit);
    assert!(fixed.failures.is_empty());
    assert_eq!(
        fixed.snapshot.confirmed_result(e),
        Some(&V::Error("#DIV/0!".into()))
    );
}

#[test]
fn spilled_results_resize_refresh_and_never_replace_real_content() {
    let (doc, [a, b, c, d]) = book();
    let member = addr(a.table, 2, 1);
    edit(
        &doc,
        [
            (a, formula("=B3+2")),
            (b, formula("=SEQUENCE(C1)")),
            (c, Data::Number(3.0)),
            (d, formula("=SUM(B1#)")),
        ],
    );
    let mut calc = Calculator::default();
    let initial = run(&mut calc, &doc, Command::Edit);
    number(&initial.snapshot, member, 3.0);
    number(&initial.snapshot, a, 5.0);
    number(&initial.snapshot, d, 6.0);
    assert_eq!(initial.snapshot.spill(b), Some(area(b, 3, 1)));
    let smaller = edit(&doc, [(c, Data::Number(2.0))]);
    assert!(smaller.spill(b).is_some());
    let shrunk = run(&mut calc, &doc, Command::Edit);
    assert_eq!(shrunk.snapshot.result(member), None);
    number(&shrunk.snapshot, a, 2.0);
    number(&shrunk.snapshot, d, 3.0);
    edit(
        &doc,
        [(c, Data::Number(4.0)), (member, Data::Text(String::new()))],
    );
    let blocked = run(&mut calc, &doc, Command::Edit);
    assert_eq!(
        blocked.snapshot.confirmed_result(b),
        Some(&V::Error("#SPILL!".into()))
    );
    assert_eq!(blocked.snapshot.spill(b), None);
    assert_eq!(
        table(blocked.snapshot.model(), b.table)
            .unwrap()
            .value(2, 1),
        Data::Text(String::new())
    );
    edit(&doc, [(member, Data::Blank)]);
    let freed = run(&mut calc, &doc, Command::Edit);
    number(&freed.snapshot, d, 10.0);
    let changed = edit(&doc, [(member, Data::Number(100.0))]);
    assert_eq!(changed.spill(b), None);
    assert_eq!(changed.result(member), None);
    let denied = run(&mut calc, &doc, Command::Edit);
    number(&denied.snapshot, a, 102.0);
    assert_eq!(
        denied.snapshot.confirmed_result(b),
        Some(&V::Error("#SPILL!".into()))
    );
    let replaced = edit(&doc, [(b, Data::Number(7.0))]);
    assert_eq!(replaced.spill(b), None);
    let replaced = run(&mut calc, &doc, Command::Edit);
    assert_eq!(
        replaced.snapshot.confirmed_result(d),
        Some(&V::Error("#REF!".into()))
    );
    number(&initial.snapshot, member, 3.0);
}

#[test]
fn merged_and_out_of_bounds_dynamic_arrays_fail_as_typed_values() {
    let (doc, [a, b]) = book();
    let last = addr(b.table, 1048575, 1);
    let start = edit(
        &doc,
        [
            (a, formula("=SEQUENCE(2,2)")),
            (last, formula("=SEQUENCE(2)")),
        ],
    );
    let block = addr(b.table, 1, 1);
    doc.edit(start.version(), |tx| merge(tx, area(block, 1, 2)))
        .unwrap();
    let mut calc = Calculator::default();
    let denied = run(&mut calc, &doc, Command::Edit);
    for cell in [a, last] {
        assert_eq!(
            denied.snapshot.confirmed_result(cell),
            Some(&V::Error("#SPILL!".into()))
        );
    }
    doc.edit(denied.snapshot.version(), |tx| split(tx, block))
        .unwrap();
    let ok = run(&mut calc, &doc, Command::Edit);
    number(&ok.snapshot, block, 4.0);
}

#[test]
fn mode_auto_except_tables_retains_pending_table_and_dependents() {
    let (doc, [a, b, c]) = book();
    edit(
        &doc,
        [
            (a, formula("=TABLE(D1,E1)")),
            (b, formula("=A1+1")),
            (c, formula("=3*7")),
        ],
    );
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::AutomaticExceptTables);
    let excluded = run(&mut calc, &doc, Command::Edit);
    number(&excluded.snapshot, c, 21.0);
    assert!(excluded.failures.is_empty());
    assert_eq!(calc.pending(), &BTreeSet::from([a, b]));
    let request = run(&mut calc, &doc, Command::Full);
    assert!(matches!(
        request.failures.get(&a),
        Some(Failure::Unsupported(_))
    ));
    assert_eq!(request.failures[&b], Failure::Dependency(a));
}

#[test]
fn stale_cancelled_and_invalid_operations_cannot_publish() {
    let (doc, [a]) = book();
    let start = edit(&doc, [(a, formula("=42"))]);
    let version = start.version();
    let mut calc = Calculator::default();
    assert!(matches!(
        calc.calculate_until(
            &doc,
            version,
            Command::Edit,
            CONTEXT,
            &AtomicBool::new(true)
        ),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        calc.calculate(&doc, version, Command::Range(area(a, u32::MAX, 1)), CONTEXT),
        Err(Error::Model(ModelError::InvalidLocation))
    ));
    assert_eq!(doc.snapshot().unwrap().version(), version);
    edit(&doc, [(a, formula("=43"))]);
    assert!(matches!(
        calc.calculate(&doc, version, Command::Edit, CONTEXT),
        Err(Error::Model(_))
    ));
    let current = run(&mut calc, &doc, Command::Edit);
    number(&current.snapshot, a, 43.0);
}

#[test]
fn one_cell_sequence_keeps_its_spill_identity_after_shrink() {
    let (doc, [a, b, c]) = book();
    edit(
        &doc,
        [
            (a, Data::Number(4.0)),
            (b, formula("=SEQUENCE(A1)")),
            (c, formula("=SUM(B1#)")),
        ],
    );
    let mut calc = Calculator::default();
    number(&run(&mut calc, &doc, Command::Edit).snapshot, c, 10.0);
    edit(&doc, [(a, Data::Number(1.0))]);
    let result = run(&mut calc, &doc, Command::Edit);
    assert_eq!(result.snapshot.spill(b), Some(area(b, 1, 1)));
    number(&result.snapshot, c, 1.0);
    assert_eq!(result.snapshot.result(addr(b.table, 1, 1)), None);
    edit(&doc, [(a, Data::Number(0.0))]);
    let empty = run(&mut calc, &doc, Command::Edit);
    assert_eq!(
        empty.snapshot.confirmed_result(b),
        Some(&V::Error("#CALC!".into()))
    );
}

#[test]
fn releasing_merge_anchored_outside_desired_rectangle_wakes_blocked_array() {
    let (doc, [a, b, c]) = book();
    let outside = addr(a.table, 1, 0);
    let entered = edit(&doc, [(b, formula("=SEQUENCE(2)")), (c, formula("=B2+3"))]);
    doc.edit(entered.version(), |tx| merge(tx, area(outside, 1, 2)))
        .unwrap();
    let mut calc = Calculator::default();
    let blocked = run(&mut calc, &doc, Command::Edit);
    assert_eq!(
        blocked.snapshot.confirmed_result(b),
        Some(&V::Error("#SPILL!".into()))
    );
    assert!(calc.dependents(outside).contains(&b));
    doc.edit(blocked.snapshot.version(), |tx| split(tx, outside))
        .unwrap();
    let after = run(&mut calc, &doc, Command::Edit);
    number(&after.snapshot, c, 5.0);
    number(&after.snapshot, addr(a.table, 1, 1), 2.0);
    assert!(!calc.dependents(outside).contains(&b));
}

#[test]
fn reverse_chain_uses_heap_schedule_and_refreshes_after_undo() {
    let (doc, [a]) = book();
    const N: u32 = 4096;
    let last = addr(a.table, N, 0);
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        let mut sheet = table(tx.model(), a.table)?.clone();
        for row in 0..N {
            sheet
                .set_value(row, 0, formula(&format!("=A{}+1", row + 2)))
                .unwrap();
        }
        sheet.set_value(N, 0, Data::Number(4.0)).unwrap();
        tx.replace(a.table, eoc_model::Object::Table(sheet))
    })
    .unwrap();
    let mut calc = Calculator::default();
    let first = run(&mut calc, &doc, Command::Edit);
    number(&first.snapshot, a, 4100.0);
    assert_eq!(first.evaluated.len(), N as usize);
    edit(&doc, [(last, Data::Number(7.0))]);
    let next = run(&mut calc, &doc, Command::Edit);
    assert!(!next.rebuilt);
    number(&next.snapshot, a, 4103.0);
    doc.undo(next.snapshot.version()).unwrap();
    number(&run(&mut calc, &doc, Command::Edit).snapshot, a, 4100.0);
}

#[test]
fn results_of_overlapping_spills_are_ordered_and_released_without_deleting_inputs() {
    let (doc, [a, b, c]) = book();
    let second = addr(a.table, 1, 0);
    let overlap = addr(a.table, 1, 1);
    edit(
        &doc,
        [
            (b, formula("=SEQUENCE(3)")),
            (second, formula("=SEQUENCE(1,3,7)")),
            (c, formula("=B2+1")),
        ],
    );
    let mut calc = Calculator::default();
    let start = run(&mut calc, &doc, Command::Edit);
    number(&start.snapshot, c, 3.0);
    assert_eq!(
        start.snapshot.confirmed_result(second),
        Some(&V::Error("#SPILL!".into()))
    );
    edit(&doc, [(b, Data::Blank)]);
    let after = run(&mut calc, &doc, Command::Edit);
    number(&after.snapshot, overlap, 8.0);
    number(&after.snapshot, c, 9.0);
    assert!(after.snapshot.spill(b).is_none());
    assert_eq!(after.snapshot.spill(second), Some(area(second, 1, 3)));
}

#[test]
fn indirect_distinguishes_an_unbound_index_from_a_link_awaiting_refresh() {
    let (doc, [a, b]) = book();
    let source = r#"=INDIRECT("[1]Sheet1!A1")"#;
    let snapshot = edit(&doc, [(a, formula(source)), (b, formula("=IFERROR(A1,2)"))]);
    let mut calc = Calculator::default();
    let absent = run(&mut calc, &doc, Command::Full);
    assert!(absent.failures.is_empty());
    assert_eq!(
        absent.snapshot.confirmed_result(a),
        Some(&V::Error("#REF!".into()))
    );
    number(&absent.snapshot, b, 2.);
    assert_eq!(
        snapshot.version().revision,
        absent.snapshot.version().revision
    );
    let bound = doc
        .edit(absent.snapshot.version(), |tx| {
            tx.set_workbook_link("1", "Book.xlsx")
        })
        .unwrap();
    assert_eq!(bound.confirmed_result(a), None);
    let pending = run(&mut calc, &doc, Command::Full);
    assert_eq!(
        pending.failures.get(&a),
        Some(&Failure::Unsupported("[]".into()))
    );
    for at in [a, b] {
        assert_eq!(pending.snapshot.confirmed_result(at), None);
    }
    doc.edit(pending.snapshot.version(), |tx| {
        tx.remove_workbook_link("1").map(drop)
    })
    .unwrap();
    let removed = run(&mut calc, &doc, Command::Full);
    assert_eq!(
        removed.snapshot.confirmed_result(a),
        Some(&V::Error("#REF!".into()))
    );
    number(&removed.snapshot, b, 2.);
}

#[test]
fn force_full_on_an_ordinary_edit_respects_manual_mode_and_a_range_command() {
    let (doc, [a, b, c]) = book();
    let initial = edit(
        &doc,
        [
            (a, Data::Number(2.)),
            (b, formula("=A1*3")),
            (c, formula("=7")),
        ],
    );
    let mut options = initial.model().calculation_settings();
    options.force_full_calc = true;
    doc.edit(initial.version(), |tx| tx.set_calculation_settings(options))
        .unwrap();
    let mut calculator = Calculator::default();
    let all = BTreeSet::from([b, c]);
    assert_eq!(run(&mut calculator, &doc, Command::Edit).evaluated, all);
    edit(&doc, [(a, Data::Number(4.))]);
    let forced = run(&mut calculator, &doc, Command::Edit);
    assert!(!forced.rebuilt);
    assert_eq!(forced.evaluated, all);
    number(&forced.snapshot, b, 12.);
    assert_eq!(
        run(&mut calculator, &doc, Command::Recalculate).evaluated,
        all
    );
    options.mode = Mode::Manual;
    let before = doc.snapshot().unwrap();
    doc.edit(before.version(), |tx| tx.set_calculation_settings(options))
        .unwrap();
    edit(&doc, [(a, Data::Number(8.))]);
    let manual = run(&mut calculator, &doc, Command::Edit);
    assert!(manual.evaluated.is_empty());
    assert_eq!(calculator.pending(), &all);
    let range = run(&mut calculator, &doc, Command::Range(area(b, 1, 1)));
    assert_eq!(range.evaluated, BTreeSet::from([b]));
    number(&range.snapshot, b, 24.);
    assert_eq!(calculator.pending(), &BTreeSet::from([c]));
    assert_eq!(
        run(&mut calculator, &doc, Command::Recalculate).evaluated,
        all
    );
    options.force_full_calc = false;
    options.mode = Mode::Automatic;
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        tx.set_calculation_settings(options)
    })
    .unwrap();
    run(&mut calculator, &doc, Command::Edit);
    edit(&doc, [(a, Data::Number(16.))]);
    assert_eq!(
        run(&mut calculator, &doc, Command::Edit).evaluated,
        BTreeSet::from([b])
    );
}
