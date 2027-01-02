use eoc_model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, DefinedName, Document,
    FilterColumn, FilterCondition, FormulaKind, FormulaRegion, ModelError, Object, ObjectId,
    Snapshot,
};
use eoc_table::{
    calculation::{Calculator, Command, Expansion, Report, stale_caches},
    edit::{configure, set_number_format, set_value},
    eval::Context,
    structured,
    workbook::{add_sheet, define_name, move_sheet, new_workbook, table},
};
use std::collections::BTreeSet;

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(cell: CellAddress, row_count: u32, column_count: u32) -> CellRange {
    CellRange {
        table: cell.table,
        first_row: cell.row,
        first_column: cell.column,
        row_count,
        column_count,
    }
}

fn formula(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

fn imported(s: &Snapshot, values: &[(CellAddress, f64)]) -> eoc_model::Model {
    let mut model = eoc_model::Model::default();
    for &id in s.model().order() {
        let new = model
            .insert(Object::Table(table(s.model(), id).unwrap().clone()))
            .unwrap();
        model
            .set_sheet(new, s.model().sheet(id).unwrap().clone())
            .unwrap();
    }
    for item in s.model().defined_names() {
        assert!(item.sheet.is_none());
        model.set_defined_name(item.clone()).unwrap();
    }
    let id = model.order()[0];
    for &(cell, n) in values {
        assert_eq!(cell.table, s.model().order()[0]);
        model
            .record_formula_cache(
                area(at(id, cell.row, cell.column), 1, 1),
                Some(Value::Number(n)),
            )
            .unwrap();
    }
    model
}

fn cached(s: &Snapshot, values: &[(CellAddress, f64)]) -> (Document, ObjectId) {
    let model = imported(s, values);
    let id = model.order()[0];
    (Document::new(model).unwrap(), id)
}

fn run(engine: &mut Calculator, doc: &Document, command: Command) -> Report {
    let context = Context {
        now: 45_623.5,
        seed: 7,
        cell_limit: 16_384,
    };
    let report = engine
        .calculate(doc, doc.snapshot().unwrap().version(), command, context)
        .unwrap();
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(report.cycles.is_empty());
    report
}

fn exact(report: &Report, expected: &[CellAddress]) {
    assert!(!report.rebuilt);
    assert_eq!(report.evaluated, expected.iter().copied().collect());
    assert!(report.expanded.is_empty(), "{:?}", report.expanded);
}

fn number(s: &Snapshot, cell: CellAddress, n: f64) {
    assert_eq!(
        s.confirmed_result(cell),
        Some(&Value::Number(n)),
        "{cell:?}"
    );
}

fn compare_rebuild(doc: &Document, snapshot: &Snapshot, cells: &[CellAddress]) {
    let fresh = run(&mut Calculator::default(), doc, Command::Rebuild);
    for &cell in cells {
        assert_eq!(
            snapshot.confirmed_result(cell),
            fresh.snapshot.confirmed_result(cell),
            "{cell:?}"
        );
        assert_eq!(snapshot.spill(cell), fresh.snapshot.spill(cell));
    }
}

#[test]
fn dissolving_a_shared_group_only_recalculates_the_edited_member_and_its_users()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let initial = doc.snapshot()?;
    let id = initial.model().order()[0];
    let b = |r| at(id, r, 1);
    let c = |r| at(id, r, 2);
    let seeded = doc.edit(initial.version(), |tx| {
        let mut t = table(tx.model(), id)?.clone();
        for r in 0..3 {
            t.set_value(r, 0, CellValue::Number(f64::from(r + 1)))
                .unwrap();
            t.set_value(r, 1, formula(&format!("=A{}*2", r + 1)))
                .unwrap();
            t.set_value(r, 2, formula(&format!("=B{}+1", r + 1)))
                .unwrap();
        }
        t.set_formula_regions(vec![FormulaRegion {
            rows: 0..3,
            columns: 1..2,
            kind: FormulaKind::Shared {
                index: 2,
                master: (0, 1),
                members: BTreeSet::from([(0, 1), (1, 1), (2, 1)]),
            },
        }])
        .unwrap();
        tx.replace(id, Object::Table(t))
    })?;
    let (doc, id) = cached(
        &seeded,
        &[
            (b(0), 2.),
            (b(1), 4.),
            (b(2), 6.),
            (c(0), 3.),
            (c(1), 5.),
            (c(2), 7.),
        ],
    );
    let a = |r| at(id, r, 0);
    let b = |r| at(id, r, 1);
    let c = |r| at(id, r, 2);
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Rebuild);
    let edited = doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, b(1), formula("=A3*4"))
    })?;
    assert!(table(edited.model(), id)?.formula_regions().is_empty());
    assert_eq!(
        stale_caches(first.snapshot.model(), &edited)?,
        BTreeSet::from([c(1)])
    );
    let second = run(&mut engine, &doc, Command::Edit);
    exact(&second, &[b(1), c(1)]);
    number(&second.snapshot, c(1), 13.);
    assert!(engine.dependents(a(1)).is_empty());
    assert_eq!(engine.dependents(a(2)), BTreeSet::from([b(1), b(2)]));
    let formatted = doc.edit(second.snapshot.version(), |tx| {
        set_number_format(tx, b(0), Some("0.00".into()))?;
        configure(tx, id, |g| g.set_bold(0..3, 0..3, true))
    })?;
    assert!(stale_caches(second.snapshot.model(), &formatted)?.is_empty());
    let third = run(&mut engine, &doc, Command::Edit);
    exact(&third, &[]);
    doc.edit(third.snapshot.version(), |tx| {
        set_value(tx, a(2), CellValue::Number(9.))
    })?;
    let fourth = run(&mut engine, &doc, Command::Edit);
    exact(&fourth, &[b(1), b(2), c(1), c(2)]);
    compare_rebuild(
        &doc,
        &fourth.snapshot,
        &[b(0), b(1), b(2), c(0), c(1), c(2)],
    );
    Ok(())
}

#[test]
fn transitive_name_rebinding_and_shadowing_replace_only_the_affected_edges()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let [a, b, c, d, e, f] = std::array::from_fn(|i| at(id, 0, i as u32));
    let initial = doc.edit(empty.version(), |tx| {
        set_value(tx, a, CellValue::Number(2.))?;
        set_value(tx, b, CellValue::Number(5.))?;
        define_name(tx, None, "Price", "=$A$1")?;
        define_name(tx, None, "Rate", "=Price*2")?;
        define_name(tx, None, "Qty", "=$B$1")?;
        set_value(tx, c, formula("=Rate"))?;
        set_value(tx, d, formula("=C1+1"))?;
        set_value(tx, e, formula("=Qty+1"))?;
        set_value(tx, f, formula("=2+2"))
    })?;
    let (doc, id) = cached(&initial, &[(c, 4.), (d, 5.), (e, 6.), (f, 4.)]);
    let [a, b, c, d, e, f] = std::array::from_fn(|i| at(id, 0, i as u32));
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Rebuild);
    let shadow = doc.edit(first.snapshot.version(), |tx| {
        define_name(tx, Some(id), "Price", "=$B$1")
    })?;
    assert_eq!(
        stale_caches(first.snapshot.model(), &shadow)?,
        BTreeSet::from([c, d])
    );
    let second = run(&mut engine, &doc, Command::Edit);
    exact(&second, &[c, d]);
    number(&second.snapshot, d, 11.);
    assert!(engine.dependents(a).is_empty());
    assert_eq!(engine.dependents(b), BTreeSet::from([c, e]));
    let old = doc.edit(second.snapshot.version(), |tx| {
        tx.set_defined_name(DefinedName {
            sheet: None,
            name: "Price".into(),
            formula: "=$A$1*3".into(),
        })?;
        set_value(tx, a, CellValue::Number(4.))
    })?;
    assert!(stale_caches(second.snapshot.model(), &old)?.is_empty());
    let unchanged = run(&mut engine, &doc, Command::Edit);
    exact(&unchanged, &[]);
    doc.edit(unchanged.snapshot.version(), |tx| {
        tx.remove_defined_name(Some(id), "Price")?;
        Ok(())
    })?;
    let restored = run(&mut engine, &doc, Command::Edit);
    exact(&restored, &[c, d]);
    number(&restored.snapshot, d, 25.);
    assert_eq!(engine.dependents(a), BTreeSet::from([c]));
    assert_eq!(engine.dependents(b), BTreeSet::from([e]));
    compare_rebuild(&doc, &restored.snapshot, &[c, d, e, f]);
    Ok(())
}

#[test]
fn changing_the_middle_of_a_3d_reference_rebinds_the_span_but_not_direct_inputs()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let first = empty.model().order()[0];
    let [sum, user, direct] = std::array::from_fn(|i| at(first, 0, i as u32 + 1));
    let initial = doc.edit(empty.version(), |tx| {
        let second = add_sheet(tx, "Sheet2")?;
        let third = add_sheet(tx, "Sheet3")?;
        for (id, value) in [(first, 1.), (second, 2.), (third, 4.)] {
            set_value(tx, at(id, 0, 0), CellValue::Number(value))?;
        }
        set_value(tx, sum, formula("=SUM(Sheet1:Sheet3!A1)"))?;
        set_value(tx, user, formula("=B1+1"))?;
        set_value(tx, direct, formula("=Sheet2!A1*3"))
    })?;
    let (doc, first) = cached(&initial, &[(sum, 7.), (user, 8.), (direct, 6.)]);
    let [sum, user, direct] = std::array::from_fn(|i| at(first, 0, i as u32 + 1));
    let second = doc.snapshot()?.model().order()[1];
    let input = at(second, 0, 0);
    let mut engine = Calculator::default();
    let all = run(&mut engine, &doc, Command::Edit);
    number(&all.snapshot, user, 8.);
    assert_eq!(engine.dependents(input), BTreeSet::from([sum, direct]));
    let reordered = doc.edit(all.snapshot.version(), |tx| move_sheet(tx, second, 2))?;
    assert_eq!(
        stale_caches(all.snapshot.model(), &reordered)?,
        BTreeSet::from([sum, user])
    );
    let changed = run(&mut engine, &doc, Command::Edit);
    exact(&changed, &[sum, user]);
    number(&changed.snapshot, user, 6.);
    assert_eq!(engine.dependents(input), BTreeSet::from([direct]));
    doc.edit(changed.snapshot.version(), |tx| {
        set_value(tx, input, CellValue::Number(8.))
    })?;
    let updated = run(&mut engine, &doc, Command::Edit);
    exact(&updated, &[direct]);
    number(&updated.snapshot, direct, 24.);
    compare_rebuild(&doc, &updated.snapshot, &[sum, user, direct]);
    Ok(())
}

#[test]
fn structured_growth_and_undo_rebind_data_rows_and_named_areas_without_rebuilding()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let a = |r| at(id, r, 0);
    let [sum, named, fixed] = std::array::from_fn(|i| at(id, 0, 3 + i as u32));
    let initial = doc.edit(empty.version(), |tx| {
        set_value(tx, a(0), CellValue::Text("Qty".into()))?;
        set_value(tx, a(1), CellValue::Number(2.))?;
        set_value(tx, a(2), CellValue::Number(3.))?;
        structured::create(tx, area(a(0), 3, 1), "Sales")?;
        define_name(tx, None, "Price", "=Sales[Qty]")?;
        set_value(tx, sum, formula("=SUM(Sales[Qty])"))?;
        set_value(tx, named, formula("=SUM(Price)"))?;
        set_value(tx, fixed, formula("=SUM(A2:A3)"))
    })?;
    let (doc, id) = cached(&initial, &[(sum, 5.), (named, 5.), (fixed, 5.)]);
    let a = |r| at(id, r, 0);
    let [sum, named, fixed] = std::array::from_fn(|i| at(id, 0, 3 + i as u32));
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    assert!(engine.dependents(a(3)).is_empty());
    let expanded = doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, a(3), CellValue::Number(4.))
    })?;
    assert_eq!(
        stale_caches(first.snapshot.model(), &expanded)?,
        BTreeSet::from([sum, named])
    );
    let grown = run(&mut engine, &doc, Command::Edit);
    exact(&grown, &[sum, named]);
    number(&grown.snapshot, named, 9.);
    assert_eq!(engine.dependents(a(3)), BTreeSet::from([sum, named]));
    doc.undo(grown.snapshot.version())?;
    let shrink = run(&mut engine, &doc, Command::Edit);
    exact(&shrink, &[sum, named]);
    number(&shrink.snapshot, sum, 5.);
    assert!(engine.dependents(a(3)).is_empty());
    compare_rebuild(&doc, &shrink.snapshot, &[sum, named, fixed]);
    Ok(())
}

#[test]
fn manual_and_filtered_visibility_only_expire_sensitive_rows_and_aggregates()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let [all, filtered, hidden, agg, other, user] =
        std::array::from_fn(|i| at(id, 0, 2 + i as u32));
    let seeded = doc.edit(empty.version(), |tx| {
        set_value(tx, at(id, 0, 0), CellValue::Text("Qty".into()))?;
        set_value(tx, at(id, 0, 1), CellValue::Text("X".into()))?;
        for (r, n, key) in [(1, 1., "A"), (2, 2., "B"), (3, 4., "A")] {
            set_value(tx, at(id, r, 0), CellValue::Number(n))?;
            set_value(tx, at(id, r, 1), CellValue::Text(key.into()))?;
        }
        for (cell, source) in [
            (all, "=SUM(A2:A4)"),
            (filtered, "=SUBTOTAL(9,A2:A4)"),
            (hidden, "=SUBTOTAL(109,A2:A4)"),
            (agg, "=_xlfn.AGGREGATE(9,1,A2:A4)"),
            (other, "=SUBTOTAL(109,A4:A5)"),
            (user, "=E1*2"),
        ] {
            set_value(tx, cell, formula(source))?;
        }
        Ok(())
    })?;
    let (doc, id) = cached(
        &seeded,
        &[
            (all, 7.),
            (filtered, 7.),
            (hidden, 7.),
            (agg, 7.),
            (other, 4.),
            (user, 14.),
        ],
    );
    let [all, filtered, hidden, agg, other, user] =
        std::array::from_fn(|i| at(id, 0, 2 + i as u32));
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    let manual = doc.edit(first.snapshot.version(), |tx| {
        configure(tx, id, |g| g.rows.set_hidden(1..2, true))
    })?;
    assert_eq!(
        stale_caches(first.snapshot.model(), &manual)?,
        BTreeSet::from([hidden, agg, user])
    );
    let second = run(&mut engine, &doc, Command::Edit);
    exact(&second, &[hidden, agg, user]);
    number(&second.snapshot, filtered, 7.);
    number(&second.snapshot, user, 12.);
    let excluded = eoc_table::organize::apply_filter(
        &doc,
        &second.snapshot,
        area(at(id, 0, 0), 4, 2),
        vec![FilterColumn {
            column: 1,
            condition: FilterCondition::Values {
                items: vec!["A".into()],
                blank: false,
            },
        }],
    )?;
    assert_eq!(
        stale_caches(second.snapshot.model(), &excluded)?,
        BTreeSet::from([filtered, hidden, agg, user])
    );
    let third = run(&mut engine, &doc, Command::Edit);
    exact(&third, &[filtered, hidden, agg, user]);
    number(&third.snapshot, filtered, 5.);
    number(&third.snapshot, hidden, 4.);
    number(&third.snapshot, user, 8.);
    doc.edit(third.snapshot.version(), |tx| {
        configure(tx, id, |g| g.rows.set_group(2..3, Some(true)))
    })?;
    let masked = run(&mut engine, &doc, Command::Edit);
    exact(&masked, &[]);
    eoc_table::organize::clear_filter(&doc, &masked.snapshot, id, None)?;
    let fourth = run(&mut engine, &doc, Command::Edit);
    exact(&fourth, &[filtered]);
    number(&fourth.snapshot, filtered, 7.);
    compare_rebuild(
        &doc,
        &fourth.snapshot,
        &[all, filtered, hidden, agg, other, user],
    );
    Ok(())
}

#[test]
fn skipping_edits_and_replacing_a_spill_anchor_with_a_literal_withdraws_the_old_members()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let [input, anchor, user, tail, independent] = std::array::from_fn(|i| at(id, 0, i as u32));
    let member = at(id, 2, 1);
    doc.edit(empty.version(), |tx| {
        set_value(tx, input, CellValue::Number(4.))?;
        set_value(tx, anchor, formula("=SEQUENCE(A1)"))?;
        set_value(tx, user, formula("=B3+10"))?;
        set_value(tx, tail, formula("=C1*2"))?;
        set_value(tx, independent, formula("=2+3"))
    })?;
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    number(&first.snapshot, tail, 26.);
    let mid = doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, input, CellValue::Number(2.))
    })?;
    doc.edit(mid.version(), |tx| {
        set_value(tx, at(id, 100, 9), CellValue::Number(9.))
    })?;
    let shrunk = run(&mut engine, &doc, Command::Edit);
    exact(&shrunk, &[anchor, user, tail]);
    number(&shrunk.snapshot, tail, 20.);
    assert!(shrunk.snapshot.result(member).is_none());
    doc.edit(shrunk.snapshot.version(), |tx| {
        set_value(tx, input, CellValue::Number(3.))
    })?;
    let grown = run(&mut engine, &doc, Command::Edit);
    exact(&grown, &[anchor, user, tail]);
    number(&grown.snapshot, tail, 26.);
    doc.edit(grown.snapshot.version(), |tx| {
        set_value(tx, anchor, CellValue::Number(42.))
    })?;
    let replaced = run(&mut engine, &doc, Command::Edit);
    exact(&replaced, &[user, tail]);
    number(&replaced.snapshot, tail, 20.);
    assert!(replaced.snapshot.spill(anchor).is_none());
    assert!(replaced.snapshot.result(member).is_none());
    assert!(engine.dependents(input).is_empty());
    compare_rebuild(&doc, &replaced.snapshot, &[user, tail, independent]);
    Ok(())
}

#[test]
fn a_named_offset_and_indirect_retarget_then_stop_being_volatile() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let a = |r| at(id, r, 0);
    let [row, text, offset, indirect, total, constant] =
        std::array::from_fn(|i| at(id, 0, i as u32 + 1));
    doc.edit(empty.version(), |tx| {
        for (r, value) in [(0, 1.), (1, 3.), (2, 5.)] {
            set_value(tx, a(r), CellValue::Number(value))?;
        }
        set_value(tx, row, CellValue::Number(1.))?;
        set_value(tx, text, CellValue::Text("A2".into()))?;
        define_name(tx, None, "Rate", "=OFFSET(A1,B1,0)")?;
        define_name(tx, None, "Price", "=INDIRECT(C1)")?;
        set_value(tx, offset, formula("=Rate"))?;
        set_value(tx, indirect, formula("=Price"))?;
        set_value(tx, total, formula("=D1+E1"))?;
        set_value(tx, constant, formula("=2*2"))
    })?;
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    number(&first.snapshot, total, 6.);
    assert_eq!(engine.dependents(a(1)), BTreeSet::from([offset, indirect]));
    doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, row, CellValue::Number(2.))?;
        set_value(tx, text, CellValue::Text("A3".into()))
    })?;
    let second = run(&mut engine, &doc, Command::Edit);
    exact(&second, &[offset, indirect, total]);
    number(&second.snapshot, total, 10.);
    assert!(engine.dependents(a(1)).is_empty());
    assert_eq!(engine.dependents(a(2)), BTreeSet::from([offset, indirect]));
    doc.edit(second.snapshot.version(), |tx| {
        for name in ["Rate", "Price"] {
            tx.set_defined_name(DefinedName {
                sheet: None,
                name: name.into(),
                formula: "=A1".into(),
            })?;
        }
        Ok(())
    })?;
    let third = run(&mut engine, &doc, Command::Edit);
    exact(&third, &[offset, indirect, total]);
    number(&third.snapshot, total, 2.);
    assert!(engine.dependents(a(2)).is_empty());
    doc.edit(third.snapshot.version(), |tx| {
        set_value(tx, a(2), CellValue::Number(9.))
    })?;
    let stable = run(&mut engine, &doc, Command::Edit);
    exact(&stable, &[]);
    compare_rebuild(&doc, &stable.snapshot, &[offset, indirect, total, constant]);
    Ok(())
}

#[test]
fn a_range_command_after_name_changes_follows_new_precedents_and_keeps_other_users_pending()
-> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let [a, b, c, d, e, f] = std::array::from_fn(|i| at(id, 0, i as u32));
    doc.edit(empty.version(), |tx| {
        set_value(tx, a, CellValue::Number(7.))?;
        set_value(tx, b, formula("=A1*2"))?;
        define_name(tx, None, "Price", "=A1")?;
        set_value(tx, c, formula(r#"=INDIRECT("Price")"#))?;
        set_value(tx, d, formula("=C1+2"))?;
        set_value(tx, e, formula("=Price+1"))?;
        set_value(tx, f, formula("=3*3"))
    })?;
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    number(&first.snapshot, d, 9.);
    doc.edit(first.snapshot.version(), |tx| {
        tx.set_defined_name(DefinedName {
            sheet: None,
            name: "Price".into(),
            formula: "=B1".into(),
        })
    })?;
    let part = run(&mut engine, &doc, Command::Range(area(d, 1, 1)));
    assert!(!part.rebuilt);
    assert_eq!(part.evaluated, BTreeSet::from([c, d]));
    number(&part.snapshot, d, 16.);
    number(&part.snapshot, f, 9.);
    assert_eq!(engine.pending(), &BTreeSet::from([e]));
    assert!(part.snapshot.confirmed_result(e).is_none());
    assert_eq!(engine.dependents(a), BTreeSet::from([b]));
    assert_eq!(engine.dependents(b), BTreeSet::from([c, e]));
    let done = run(&mut engine, &doc, Command::Range(area(e, 1, 1)));
    exact(&done, &[e]);
    number(&done.snapshot, e, 15.);
    compare_rebuild(&doc, &done.snapshot, &[b, c, d, e, f]);
    Ok(())
}

#[test]
fn display_precision_changes_expire_only_results_covered_by_an_inherited_region()
-> Result<(), ModelError> {
    let source = new_workbook()?;
    let empty = source.snapshot()?;
    let id = empty.model().order()[0];
    let [a, b, c, d] = std::array::from_fn(|i| at(id, 0, i as u32));
    let initial = source.edit(empty.version(), |tx| {
        set_value(tx, a, formula("=1/8"))?;
        set_value(tx, b, formula("=A1*1000"))?;
        set_value(tx, c, formula("=1/4"))?;
        set_value(tx, d, formula("=C1*1000"))
    })?;
    let mut model = imported(&initial, &[(a, 0.125), (b, 125.), (c, 0.25), (d, 250.)]);
    model.set_calculation_settings(eoc_model::CalculationSettings {
        full_precision: false,
        ..Default::default()
    })?;
    let id = model.order()[0];
    let [a, b, c, d] = std::array::from_fn(|i| at(id, 0, i as u32));
    let doc = Document::new(model)?;
    let mut engine = Calculator::default();
    let before = run(&mut engine, &doc, Command::Edit);
    let edited = doc.edit(before.snapshot.version(), |tx| {
        configure(tx, id, |g| {
            g.set_number_format(0..eoc_model::WORKSHEET_ROWS, 0..1, Some("0.00"))
        })
    })?;
    assert!(edited.confirmed_result(a).is_none());
    assert_eq!(
        stale_caches(before.snapshot.model(), &edited)?,
        BTreeSet::from([a, b])
    );
    let after = run(&mut engine, &doc, Command::Edit);
    exact(&after, &[a, b]);
    number(&after.snapshot, a, 0.13);
    number(&after.snapshot, b, 130.);
    number(&after.snapshot, d, 250.);
    let mut settings = after.snapshot.model().calculation_settings();
    settings.full_precision = true;
    doc.edit(after.snapshot.version(), |tx| {
        tx.set_calculation_settings(settings)
    })?;
    let full = run(&mut engine, &doc, Command::Edit);
    assert!(full.rebuilt);
    assert_eq!(full.expanded.get(&Expansion::CalculationSettings), Some(&4));
    number(&full.snapshot, b, 125.);
    compare_rebuild(&doc, &full.snapshot, &[a, b, c, d]);
    Ok(())
}

#[test]
fn a_conditional_sum_tracks_the_projected_target_and_a_new_value_in_a_sparse_named_column()
-> Result<(), ModelError> {
    let source = new_workbook()?;
    let empty = source.snapshot()?;
    let id = empty.model().order()[0];
    let [conditional, sum, other] = std::array::from_fn(|i| at(id, 0, 3 + i as u32));
    let input = at(id, 2, 1);
    let seed = source.edit(empty.version(), |tx| {
        set_value(tx, at(id, 2, 0), CellValue::Number(2.))?;
        set_value(tx, input, CellValue::Number(10.))?;
        define_name(tx, None, "Qty", "=$C:$C")?;
        set_value(tx, conditional, formula("=SUMIF(A1:A3,2,B1)"))?;
        set_value(tx, sum, formula("=SUM(Qty)"))?;
        set_value(tx, other, formula("=A3+1"))
    })?;
    let (doc, id) = cached(&seed, &[(conditional, 10.), (sum, 0.), (other, 3.)]);
    let [conditional, sum, other] = std::array::from_fn(|i| at(id, 0, 3 + i as u32));
    let input = at(id, 2, 1);
    let far = at(id, eoc_model::WORKSHEET_ROWS - 1, 2);
    let mut engine = Calculator::default();
    let initial = run(&mut engine, &doc, Command::Edit);
    assert_eq!(
        engine.dependencies(sum),
        &[area(at(id, 0, 2), eoc_model::WORKSHEET_ROWS, 1)]
    );
    let one = doc.edit(initial.snapshot.version(), |tx| {
        set_value(tx, input, CellValue::Number(20.))
    })?;
    let two = doc.edit(one.version(), |tx| {
        set_value(tx, far, CellValue::Number(7.))
    })?;
    assert_eq!(
        stale_caches(initial.snapshot.model(), &two)?,
        BTreeSet::from([conditional, sum])
    );
    let edited = run(&mut engine, &doc, Command::Edit);
    exact(&edited, &[conditional, sum]);
    number(&edited.snapshot, conditional, 20.);
    number(&edited.snapshot, sum, 7.);
    compare_rebuild(&doc, &edited.snapshot, &[conditional, sum, other]);
    Ok(())
}

#[test]
fn merging_a_scalar_formula_preserves_its_cache_but_input_changes_propagate()
-> Result<(), ModelError> {
    let source = new_workbook()?;
    let empty = source.snapshot()?;
    let id = empty.model().order()[0];
    let [anchor, input, user] = [0, 2, 3].map(|c| at(id, 0, c));
    let initial = source.edit(empty.version(), |tx| {
        set_value(tx, input, CellValue::Number(5.))?;
        set_value(tx, anchor, formula("=SUM(C1,2)"))?;
        set_value(tx, user, formula("=A1+1"))
    })?;
    let (doc, id) = cached(&initial, &[(anchor, 7.), (user, 8.)]);
    let [anchor, input, user] = [0, 2, 3].map(|c| at(id, 0, c));
    let before = doc.snapshot()?;
    let merged = doc.edit(before.version(), |tx| {
        eoc_table::edit::merge(tx, area(anchor, 2, 2))
    })?;
    assert_eq!(
        stale_caches(before.model(), &merged)?,
        BTreeSet::from([user])
    );
    let split = doc.edit(merged.version(), |tx| eoc_table::edit::split(tx, anchor))?;
    assert_eq!(
        stale_caches(merged.model(), &split)?,
        BTreeSet::from([user])
    );
    let edited = doc.edit(split.version(), |tx| {
        set_value(tx, input, CellValue::Number(6.))
    })?;
    assert_eq!(
        stale_caches(before.model(), &edited)?,
        BTreeSet::from([anchor, user])
    );
    let confirmed = run(&mut Calculator::default(), &doc, Command::Edit);
    number(&confirmed.snapshot, anchor, 8.);
    number(&confirmed.snapshot, user, 9.);
    Ok(())
}

#[test]
fn a_reverted_formula_without_a_retained_result_is_repaired_locally() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let [a, b, c] = std::array::from_fn(|i| at(id, 0, i as u32));
    doc.edit(empty.version(), |tx| {
        set_value(tx, a, formula("=1+2"))?;
        set_value(tx, b, formula("=A1+3"))?;
        set_value(tx, c, formula("=3*3"))
    })?;
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    let interim = doc.edit(first.snapshot.version(), |tx| {
        set_value(tx, a, formula("=4+5"))
    })?;
    let restored = doc.undo(interim.version())?;
    assert!(restored.result(a).is_none());
    let repaired = run(&mut engine, &doc, Command::Edit);
    assert!(!repaired.rebuilt);
    assert_eq!(repaired.expanded.get(&Expansion::MissingResult), Some(&1));
    assert_eq!(repaired.evaluated, BTreeSet::from([a, b]));
    number(&repaired.snapshot, b, 6.);
    number(&repaired.snapshot, c, 9.);
    compare_rebuild(&doc, &repaired.snapshot, &[a, b, c]);
    Ok(())
}

#[test]
fn mixed_visibility_options_apply_to_each_call_and_respect_masked_changes() -> Result<(), ModelError>
{
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let id = empty.model().order()[0];
    let [mixed, filtered, option, dynamic] = std::array::from_fn(|i| at(id, 0, 2 + i as u32));
    doc.edit(empty.version(), |tx| {
        set_value(tx, at(id, 0, 0), CellValue::Number(3.))?;
        set_value(tx, at(id, 1, 0), CellValue::Number(4.))?;
        set_value(tx, mixed, formula("=SUBTOTAL(9,A1)+SUBTOTAL(109,A2)"))?;
        set_value(tx, filtered, formula("=SUBTOTAL(9,A1:A2)"))?;
        set_value(tx, option, CellValue::Number(109.))?;
        set_value(tx, dynamic, formula("=SUBTOTAL(E1,A1:A2)"))
    })?;
    let mut engine = Calculator::default();
    let first = run(&mut engine, &doc, Command::Edit);
    doc.edit(first.snapshot.version(), |tx| {
        configure(tx, id, |g| g.rows.set_hidden(0..1, true))
    })?;
    let manual = run(&mut engine, &doc, Command::Edit);
    assert!(!manual.rebuilt);
    assert_eq!(manual.evaluated, BTreeSet::from([dynamic]));
    assert_eq!(manual.expanded.get(&Expansion::VisibilityOption), Some(&1));
    number(&manual.snapshot, dynamic, 4.);
    number(&manual.snapshot, mixed, 7.);
    doc.edit(manual.snapshot.version(), |tx| {
        configure(tx, id, |g| {
            g.rows.set_filtered(std::iter::once(0..1).collect())
        })
    })?;
    let hidden = run(&mut engine, &doc, Command::Edit);
    assert_eq!(hidden.evaluated, BTreeSet::from([mixed, filtered, dynamic]));
    number(&hidden.snapshot, mixed, 4.);
    number(&hidden.snapshot, filtered, 4.);
    number(&hidden.snapshot, dynamic, 4.);
    compare_rebuild(&doc, &hidden.snapshot, &[mixed, filtered, dynamic]);
    Ok(())
}

#[test]
fn sheet_numbers_and_counts_follow_sheets_that_come_and_move() -> Result<(), ModelError> {
    let doc = new_workbook()?;
    let empty = doc.snapshot()?;
    let first = empty.model().order()[0];
    let [own, other, count, user] = std::array::from_fn(|i| at(first, 0, i as u32 + 1));
    doc.edit(empty.version(), |tx| {
        add_sheet(tx, "Second")?;
        set_value(tx, own, formula("=SHEET()"))?;
        set_value(tx, other, formula("=SHEET(Second!A1)"))?;
        set_value(tx, count, formula("=SHEETS()"))?;
        set_value(tx, user, formula("=D1*10"))
    })?;
    let mut engine = Calculator::default();
    let all = run(&mut engine, &doc, Command::Edit);
    let check = |state: &Snapshot, wanted: [f64; 4]| {
        for (cell, value) in [own, other, count, user].into_iter().zip(wanted) {
            number(state, cell, value);
        }
    };
    check(&all.snapshot, [1., 2., 2., 20.]);
    doc.edit(all.snapshot.version(), |tx| {
        let new = add_sheet(tx, "New")?;
        move_sheet(tx, new, 0)
    })?;
    let more = run(&mut engine, &doc, Command::Edit);
    check(&more.snapshot, [2., 3., 3., 30.]);
    Ok(())
}
