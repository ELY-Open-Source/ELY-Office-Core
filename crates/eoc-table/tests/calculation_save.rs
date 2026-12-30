use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use eoc_model::{
    CalculatedValue as Value, CalculationSettings, CalculationState as State,
    CellAddress as Address, CellRange, CellValue, Document, Model, Object, Snapshot, Table,
    Worksheet,
};
use eoc_table::calculation::{Calculator, Command, DataTable, Error, Failure, Mode, Report, Stop};
use eoc_table::edit::set_value;
use eoc_table::eval::Context;
use eoc_table::workbook::table;

const CONTEXT: Context = Context {
    now: 45_888.25,
    seed: 7,
    cell_limit: 16_384,
};

fn formula(text: &str) -> CellValue {
    CellValue::Formula(text.into())
}

fn config(mode: Mode, calc_on_save: bool) -> CalculationSettings {
    CalculationSettings {
        mode,
        calc_on_save,
        ..Default::default()
    }
}

fn book<const N: usize>(
    settings: CalculationSettings,
    cells: [CellValue; N],
) -> (Model, [Address; N]) {
    let mut grid = Table::new(4, N as u32).unwrap();
    for (column, value) in cells.into_iter().enumerate() {
        grid.set_value(0, column as u32, value).unwrap();
    }
    let mut model = Model::default();
    let table = model.insert(Object::Table(grid)).unwrap();
    model
        .set_sheet(
            table,
            Worksheet {
                name: "Sheet1".into(),
                visibility: Default::default(),
                protection: Default::default(),
            },
        )
        .unwrap();
    model.set_calculation_settings(settings).unwrap();
    (
        model,
        std::array::from_fn(|i| Address {
            table,
            row: 0,
            column: i as u32,
        }),
    )
}

fn one(at: Address) -> CellRange {
    CellRange {
        table: at.table,
        first_row: at.row,
        first_column: at.column,
        row_count: 1,
        column_count: 1,
    }
}

fn run(engine: &mut Calculator, doc: &Document, command: Command, now: f64) -> Report {
    engine
        .calculate(
            doc,
            doc.snapshot().unwrap().version(),
            command,
            Context { now, ..CONTEXT },
        )
        .unwrap()
}

fn edit(doc: &Document, at: Address, data: CellValue) -> Snapshot {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        set_value(tx, at, data)
    })
    .unwrap()
}

fn number(snapshot: &Snapshot, at: Address, n: f64) {
    assert_eq!(snapshot.calculation_state(at), State::Calculated, "{at:?}");
    assert_eq!(
        snapshot.confirmed_result(at),
        Some(&Value::Number(n)),
        "{at:?}"
    );
}

fn pending(snapshot: &Snapshot) -> BTreeSet<Address> {
    snapshot.pending_formulas().collect()
}

#[test]
fn alternating_saves_use_each_workbooks_mode_even_with_the_opposite_edit_override() {
    let row = || [CellValue::Number(2.), formula("=A1*3"), formula("=B1+1")];
    let (a, [_, ab, ac]) = book(config(Mode::Automatic, false), row());
    let (m, [input, mb, mc]) = book(config(Mode::Manual, false), row());
    let auto = Document::new(a).unwrap();
    let manual = Document::new(m).unwrap();
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::Manual);
    let saved = run(&mut calc, &auto, Command::Save, 1.);
    assert!(saved.failures.is_empty());
    assert_eq!(saved.evaluated, BTreeSet::from([ab, ac]));
    number(&saved.snapshot, ac, 7.);
    assert_eq!(calc.mode_override, Some(Mode::Manual));

    calc.mode_override = Some(Mode::Automatic);
    let delayed = run(&mut calc, &manual, Command::Save, 2.);
    assert!(delayed.evaluated.is_empty());
    assert!(delayed.failures.is_empty());
    assert_eq!(pending(&delayed.snapshot), BTreeSet::from([mb, mc]));
    assert_eq!(delayed.snapshot.recalculate_on_load(), Some(true));
    for at in [mb, mc] {
        assert_eq!(delayed.snapshot.calculation_state(at), State::Uncomputed);
        assert!(delayed.snapshot.confirmed_result(at).is_none());
    }
    assert_eq!(calc.mode_override, Some(Mode::Automatic));
    let idle = run(&mut calc, &manual, Command::Save, 3.);
    assert_eq!(idle.snapshot.version(), delayed.snapshot.version());

    let calculated = run(&mut calc, &manual, Command::Recalculate, 4.);
    number(&calculated.snapshot, mc, 7.);
    assert!(pending(&calculated.snapshot).is_empty());
    assert_eq!(calculated.snapshot.recalculate_on_load(), None);
    let again = run(&mut calc, &auto, Command::Save, 5.);
    number(&again.snapshot, ac, 7.);
    let unchanged = run(&mut calc, &manual, Command::Save, 6.);
    assert!(unchanged.evaluated.is_empty());
    assert_eq!(unchanged.snapshot.version(), calculated.snapshot.version());
    number(&unchanged.snapshot, mc, 7.);
    edit(&manual, input, CellValue::Number(4.));
    let stale = run(&mut calc, &manual, Command::Save, 7.);
    assert!(stale.evaluated.is_empty());
    assert_eq!(pending(&stale.snapshot), BTreeSet::from([mb, mc]));
    assert_eq!(stale.snapshot.calculation_state(mc), State::Stale);
    assert!(stale.snapshot.confirmed_result(mc).is_none());
    assert_eq!(stale.snapshot.recalculate_on_load(), Some(true));
    number(&unchanged.snapshot, mc, 7.);

    manual
        .edit(stale.snapshot.version(), |tx| {
            tx.set_calculation_settings(config(Mode::Manual, true))
        })
        .unwrap();
    calc.mode_override = Some(Mode::Manual);
    let refreshed = run(&mut calc, &manual, Command::Save, 8.);
    assert_eq!(refreshed.evaluated, BTreeSet::from([mb, mc]));
    assert_eq!(refreshed.snapshot.recalculate_on_load(), None);
    assert_eq!(
        refreshed.snapshot.model().calculation_settings(),
        config(Mode::Manual, true)
    );
    assert_eq!(
        again.snapshot.model().calculation_settings(),
        config(Mode::Automatic, false)
    );
    number(&refreshed.snapshot, mc, 13.);
}

#[test]
fn automatic_save_refreshes_volatile_paths_and_force_full_without_repeating_unrelated_work() {
    let (model, [input, fixed, clock, user, untouched]) = book(
        config(Mode::Automatic, false),
        [
            CellValue::Number(2.),
            formula("=A1*3"),
            formula("=NOW()"),
            formula("=B1+C1"),
            formula("=6*7"),
        ],
    );
    let doc = Document::new(model).unwrap();
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::Manual);
    let first = run(&mut calc, &doc, Command::Save, 40_000.);
    number(&first.snapshot, user, 40_006.);
    let second = run(&mut calc, &doc, Command::Save, 40_001.);
    assert_eq!(second.evaluated, BTreeSet::from([clock, user]));
    number(&second.snapshot, user, 40_007.);
    edit(&doc, input, CellValue::Number(7.));
    let third = run(&mut calc, &doc, Command::Save, 40_002.);
    assert_eq!(third.evaluated, BTreeSet::from([fixed, clock, user]));
    number(&third.snapshot, user, 40_023.);
    number(&third.snapshot, untouched, 42.);
    assert!(pending(&third.snapshot).is_empty());
    let force = CalculationSettings {
        force_full_calc: true,
        ..config(Mode::Automatic, false)
    };
    doc.edit(third.snapshot.version(), |tx| {
        tx.set_calculation_settings(force)
    })
    .unwrap();
    let fourth = run(&mut calc, &doc, Command::Save, 40_003.);
    assert_eq!(
        fourth.evaluated,
        BTreeSet::from([fixed, clock, user, untouched])
    );
    number(&fourth.snapshot, user, 40_024.);
}

#[test]
fn excluded_data_tables_and_only_their_live_users_wait_for_recalculation_on_save() {
    let (model, [input, left, h1, h2, total, bypass, dormant, clock, user]) = book(
        config(Mode::AutomaticExceptTables, false),
        [
            CellValue::Number(2.),
            CellValue::Blank,
            CellValue::Number(3.),
            CellValue::Number(4.),
            formula("=SUM(C2:D2)"),
            formula("=IF(FALSE,D2,17)"),
            formula("=IF(FALSE,TABLE($A$1,),19)"),
            formula("=NOW()"),
            formula("=D2+1"),
        ],
    );
    let doc = Document::new(model).unwrap();
    let template = Address { row: 1, ..left };
    let anchor = Address { row: 1, ..h1 };
    let member = Address { row: 1, ..h2 };
    let data = DataTable {
        results: CellRange {
            column_count: 2,
            ..one(anchor)
        },
        row_input: Some(input),
        column_input: None,
    };
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        set_value(tx, template, formula("=A1*10"))?;
        data.insert(tx)
    })
    .unwrap();
    let mut engine = Calculator::default();
    engine.mode_override = Some(Mode::Automatic);
    let skipped = run(&mut engine, &doc, Command::Save, 1.);
    assert!(skipped.failures.is_empty());
    assert_eq!(
        pending(&skipped.snapshot),
        BTreeSet::from([anchor, total, user])
    );
    assert_eq!(skipped.snapshot.recalculate_on_load(), Some(true));
    assert_eq!(
        skipped.evaluated,
        BTreeSet::from([template, bypass, dormant, clock])
    );
    for at in [anchor, member, total, user] {
        assert!(skipped.snapshot.confirmed_result(at).is_none());
    }
    number(&skipped.snapshot, template, 20.);
    number(&skipped.snapshot, bypass, 17.);
    number(&skipped.snapshot, dormant, 19.);
    number(&skipped.snapshot, clock, 1.);
    doc.edit(skipped.snapshot.version(), |tx| {
        tx.set_calculation_settings(config(Mode::AutomaticExceptTables, true))
    })
    .unwrap();
    engine.mode_override = Some(Mode::Manual);
    let refreshed = run(&mut engine, &doc, Command::Save, 2.);
    assert!(refreshed.failures.is_empty());
    assert!(pending(&refreshed.snapshot).is_empty());
    assert_eq!(refreshed.snapshot.recalculate_on_load(), None);
    assert_eq!(refreshed.snapshot.spill(anchor), Some(data.results));
    for (cell, n) in [
        (anchor, 30.),
        (member, 40.),
        (total, 70.),
        (user, 41.),
        (clock, 2.),
    ] {
        number(&refreshed.snapshot, cell, n);
    }
    number(&skipped.snapshot, clock, 1.);
    assert!(skipped.snapshot.spill(anchor).is_none());
}

#[test]
fn original_cache_stays_distinct_from_manual_deferral_and_from_calculated_values() {
    for full_calc_on_load in [false, true] {
        let settings = CalculationSettings {
            full_calc_on_load,
            ..config(Mode::Manual, false)
        };
        let (mut model, [input, result]) =
            book(settings, [CellValue::Number(5.), formula("=A1*2")]);
        model
            .record_formula_cache(one(result), Some(Value::Number(8.)))
            .unwrap();
        let doc = Document::new(model).unwrap();
        let original = doc.snapshot().unwrap();
        assert_eq!(original.calculation_state(result), State::FileCache);
        assert!(original.confirmed_result(result).is_none());
        let mut calc = Calculator::default();
        edit(&doc, input, CellValue::Number(7.));
        let delayed = run(&mut calc, &doc, Command::Save, 1.);
        assert!(delayed.evaluated.is_empty());
        assert!(delayed.failures.is_empty());
        assert_eq!(delayed.snapshot.calculation_state(result), State::Stale);
        assert_eq!(
            delayed.snapshot.model().formula_cache(result),
            Some(&Value::Number(8.))
        );
        assert!(delayed.snapshot.confirmed_result(result).is_none());
        assert_eq!(
            delayed.snapshot.recalculate_on_load(),
            (!full_calc_on_load).then_some(true)
        );
        assert_eq!(pending(&delayed.snapshot), BTreeSet::from([result]));
        let calculated = run(&mut calc, &doc, Command::Recalculate, 2.);
        number(&calculated.snapshot, result, 14.);
        assert_eq!(calculated.snapshot.recalculate_on_load(), None);
        assert_eq!(calculated.snapshot.model().calculation_settings(), settings);
        assert_eq!(original.calculation_state(result), State::FileCache);
    }
}

#[test]
fn missing_links_unknown_functions_and_excel_error_values_keep_their_own_states() {
    let (
        mut model,
        [
            unknown,
            next,
            skipped,
            off,
            link,
            linked_user,
            div,
            na,
            spill,
            _,
            unused,
        ],
    ) = book(
        config(Mode::Automatic, true),
        [
            formula("=X_UNKNOWN(1)"),
            formula("=A1+1"),
            formula("=IF(FALSE,A1,7)"),
            formula("=IF(FALSE,'[1]Sheet1'!A1,9)"),
            formula("='[1]Sheet1'!A1"),
            formula("=IFERROR(E1,1)"),
            formula("=1/0"),
            formula("=#N/A"),
            formula("=SEQUENCE(1,2)"),
            CellValue::Number(8.),
            formula("=IF(TRUE,11,X_UNKNOWN(1))"),
        ],
    );
    model.set_workbook_link("1", "Book.xlsx").unwrap();
    for cell in [unknown, next, link, linked_user] {
        model
            .record_formula_cache(one(cell), Some(Value::Number(99.)))
            .unwrap();
    }
    let doc = Document::new(model).unwrap();
    let mut calc = Calculator::default();
    let result = run(&mut calc, &doc, Command::Save, 1.);
    assert_eq!(result.failures.len(), 4);
    assert_eq!(
        result.failures[&unknown],
        Failure::Unsupported("X_UNKNOWN".into())
    );
    assert_eq!(result.failures[&next], Failure::Dependency(unknown));
    assert_eq!(result.failures[&link], Failure::Unsupported("[]".into()));
    assert_eq!(result.failures[&linked_user], Failure::Dependency(link));
    assert_eq!(
        pending(&result.snapshot),
        BTreeSet::from([unknown, next, link, linked_user])
    );
    assert_eq!(result.snapshot.recalculate_on_load(), Some(true));
    let sheet = table(result.snapshot.model(), unknown.table).unwrap();
    assert_eq!(sheet.formula(0, 0), Some("=X_UNKNOWN(1)"));
    for (at, state) in [
        (unknown, State::Uncomputed),
        (next, State::Uncomputed),
        (link, State::Failed),
        (linked_user, State::Failed),
    ] {
        assert_eq!(result.snapshot.calculation_state(at), state);
        assert!(result.snapshot.confirmed_result(at).is_none());
        assert_eq!(
            result.snapshot.model().formula_cache(at),
            Some(&Value::Number(99.))
        );
    }
    number(&result.snapshot, skipped, 7.);
    number(&result.snapshot, off, 9.);
    number(&result.snapshot, unused, 11.);
    for (at, error) in [(div, "#DIV/0!"), (na, "#N/A"), (spill, "#SPILL!")] {
        assert_eq!(result.snapshot.calculation_state(at), State::Calculated);
        assert_eq!(
            result.snapshot.confirmed_result(at),
            Some(&Value::Error(error.into()))
        );
    }
    doc.edit(result.snapshot.version(), |tx| {
        set_value(tx, unknown, formula("=6*7"))?;
        set_value(tx, link, formula("=IF(FALSE,'[1]Sheet1'!A1,4)"))
    })
    .unwrap();
    let fixed = run(&mut calc, &doc, Command::Save, 2.);
    assert!(fixed.failures.is_empty());
    assert!(pending(&fixed.snapshot).is_empty());
    assert_eq!(fixed.snapshot.recalculate_on_load(), None);
    number(&fixed.snapshot, next, 43.);
    number(&fixed.snapshot, linked_user, 4.);
    assert_eq!(
        result.snapshot.calculation_state(unknown),
        State::Uncomputed
    );
    assert_eq!(result.snapshot.calculation_state(link), State::Failed);
}

#[test]
fn execution_and_dependency_failures_stay_local_and_a_later_success_replaces_their_state() {
    let (model, [cycle, user, array, _, free]) = book(
        config(Mode::Automatic, true),
        [
            formula("=A1+1"),
            formula("=A1+2"),
            formula("=SEQUENCE(1,2)"),
            CellValue::Blank,
            formula("=6*7"),
        ],
    );
    let doc = Document::new(model).unwrap();
    let mut calc = Calculator::default();
    let report = calc
        .calculate(
            &doc,
            doc.snapshot().unwrap().version(),
            Command::Save,
            Context {
                cell_limit: 1,
                ..CONTEXT
            },
        )
        .unwrap();
    assert_eq!(report.failures.len(), 3);
    assert_eq!(report.failures[&cycle], Failure::Cycle(Stop::Disabled));
    assert_eq!(report.failures[&user], Failure::Dependency(cycle));
    assert_eq!(report.failures[&array], Failure::Limit);
    assert_eq!(
        pending(&report.snapshot),
        BTreeSet::from([cycle, user, array])
    );
    for at in [cycle, user, array] {
        assert_eq!(report.snapshot.calculation_state(at), State::Failed);
        assert_eq!(
            doc.calculation_state(report.snapshot.version(), at)
                .unwrap(),
            State::Failed
        );
        assert!(report.snapshot.confirmed_result(at).is_none());
    }
    assert!(report.snapshot.spill(array).is_none());
    number(&report.snapshot, free, 42.);
    let retry = run(&mut calc, &doc, Command::Save, 2.);
    assert_eq!(retry.failures.len(), 2);
    assert_eq!(pending(&retry.snapshot), BTreeSet::from([cycle, user]));
    assert_eq!(retry.snapshot.recalculate_on_load(), Some(true));
    number(&retry.snapshot, array, 1.);
    number(&retry.snapshot, Address { column: 3, ..array }, 2.);
    edit(&doc, cycle, formula("=10"));
    let success = run(&mut calc, &doc, Command::Save, 3.);
    assert!(success.failures.is_empty());
    assert!(pending(&success.snapshot).is_empty());
    assert_eq!(success.snapshot.recalculate_on_load(), None);
    number(&success.snapshot, user, 12.);
    number(&success.snapshot, free, 42.);
}

#[test]
fn stale_or_cancelled_save_never_publishes_a_round_or_leaves_a_computing_marker() {
    let (model, [input, formula_cell]) = book(
        config(Mode::Automatic, false),
        [CellValue::Number(2.), formula("=A1+1")],
    );
    let doc = Document::new(model).unwrap();
    let mut calc = Calculator::default();
    let base = run(&mut calc, &doc, Command::Save, 1.).snapshot;
    let changed = edit(&doc, input, CellValue::Number(8.));
    assert!(matches!(
        calc.calculate(&doc, base.version(), Command::Save, CONTEXT),
        Err(Error::Model(eoc_model::ModelError::StaleRevision { .. }))
    ));
    assert!(matches!(
        calc.calculate_until(
            &doc,
            changed.version(),
            Command::Save,
            CONTEXT,
            &AtomicBool::new(true)
        ),
        Err(Error::Cancelled)
    ));
    assert_eq!(doc.snapshot().unwrap().version(), changed.version());
    assert_eq!(
        doc.calculation_state(changed.version(), formula_cell)
            .unwrap(),
        State::Stale
    );
    assert!(changed.confirmed_result(formula_cell).is_none());
    let saved = run(&mut calc, &doc, Command::Save, 2.);
    number(&saved.snapshot, formula_cell, 9.);
    assert_eq!(
        doc.calculation_state(saved.snapshot.version(), formula_cell)
            .unwrap(),
        State::Calculated
    );
    number(&base, formula_cell, 3.);
}

#[test]
fn live_save_marks_only_running_work_and_cancellation_releases_the_ticket() {
    let settings = CalculationSettings {
        iterate: true,
        iterate_count: u32::MAX,
        iterate_delta: 0.,
        ..config(Mode::AutomaticExceptTables, false)
    };
    let (model, [active, excluded]) = book(settings, [formula("=A1+1"), formula("=TABLE($A$1,)")]);
    let doc = Document::new(model).unwrap();
    let snapshot = doc.snapshot().unwrap();
    let version = snapshot.version();
    let cancel = AtomicBool::new(false);
    let mut engine = Calculator::default();
    let observed = std::thread::scope(|scope| {
        let worker =
            scope.spawn(|| engine.calculate_until(&doc, version, Command::Save, CONTEXT, &cancel));
        let start = std::time::Instant::now();
        let states = loop {
            if doc.calculation_state(version, active) == Ok(State::Computing) {
                break Some(doc.calculation_state(version, excluded));
            }
            if worker.is_finished() || start.elapsed() >= std::time::Duration::from_secs(30) {
                break None;
            }
            std::thread::yield_now();
        };
        cancel.store(true, std::sync::atomic::Ordering::Release);
        assert!(matches!(worker.join().unwrap(), Err(Error::Cancelled)));
        states
    });
    assert_eq!(observed, Some(Ok(State::Uncomputed)));
    assert_eq!(doc.snapshot().unwrap().version(), version);
    for at in [active, excluded] {
        assert_eq!(snapshot.calculation_state(at), State::Uncomputed);
        assert_eq!(
            doc.calculation_state(version, at).unwrap(),
            State::Uncomputed
        );
    }
    edit(&doc, active, formula("=6*7"));
    let retry = run(&mut engine, &doc, Command::Save, 1.);
    number(&retry.snapshot, active, 42.);
    assert_eq!(pending(&retry.snapshot), BTreeSet::from([excluded]));
}

#[test]
fn untouched_manual_file_cache_does_not_force_a_write_or_satisfy_a_future_recalculation() {
    let (mut model, [_, at]) = book(
        config(Mode::Manual, false),
        [CellValue::Number(5.), formula("=A1*2")],
    );
    model
        .record_formula_cache(one(at), Some(Value::Number(8.)))
        .unwrap();
    let doc = Document::new(model).unwrap();
    let version = doc.snapshot().unwrap().version();
    let mut calc = Calculator::default();
    calc.mode_override = Some(Mode::Automatic);
    for now in [1., 2.] {
        let frozen = run(&mut calc, &doc, Command::Save, now);
        assert_eq!(frozen.snapshot.version(), version);
        assert_eq!(frozen.snapshot.calculation_state(at), State::FileCache);
        assert_eq!(
            frozen.snapshot.model().formula_cache(at),
            Some(&Value::Number(8.))
        );
        assert!(frozen.snapshot.confirmed_result(at).is_none());
        assert!(frozen.failures.is_empty());
        assert!(frozen.evaluated.is_empty());
        assert!(calc.pending().is_empty());
        assert!(pending(&frozen.snapshot).is_empty());
        assert_eq!(frozen.snapshot.recalculate_on_load(), None);
        assert!(!doc.needs_write(&frozen.snapshot).unwrap());
    }
    let actual = run(&mut calc, &doc, Command::Recalculate, 3.);
    assert_eq!(actual.evaluated, BTreeSet::from([at]));
    number(&actual.snapshot, at, 10.);
    assert!(doc.needs_write(&actual.snapshot).unwrap());
}

#[test]
fn neither_undo_nor_external_invalidation_promotes_an_unchecked_cache_to_a_clean_file_value() {
    for external in [false, true] {
        let (mut model, [input, at]) = book(
            config(Mode::Manual, false),
            [CellValue::Number(5.), formula("=A1*2")],
        );
        model
            .record_formula_cache(one(at), Some(Value::Number(10.)))
            .unwrap();
        let doc = Document::new(model).unwrap();
        let initial = doc.snapshot().unwrap();
        let changed = if external {
            doc.invalidate_external(initial.version()).unwrap()
        } else {
            let edited = edit(&doc, input, CellValue::Number(8.));
            doc.undo(edited.version()).unwrap()
        };
        assert_eq!(changed.calculation_state(at), State::Stale);
        assert_eq!(initial.calculation_state(at), State::FileCache);
        let mut engine = Calculator::default();
        let deferred = run(&mut engine, &doc, Command::Save, 1.);
        assert!(deferred.evaluated.is_empty());
        assert_eq!(pending(&deferred.snapshot), BTreeSet::from([at]));
        assert_eq!(deferred.snapshot.recalculate_on_load(), Some(true));
        assert_eq!(deferred.snapshot.calculation_state(at), State::Stale);
        assert!(doc.needs_write(&deferred.snapshot).unwrap());
        let deleted = edit(&doc, at, CellValue::Blank);
        assert!(pending(&deleted).is_empty());
        assert_eq!(deleted.recalculate_on_load(), None);
        let saved = run(&mut engine, &doc, Command::Save, 2.);
        assert!(saved.failures.is_empty());
        assert_eq!(saved.snapshot.recalculate_on_load(), None);
    }
}

#[test]
fn saving_an_explicitly_calculated_excluded_table_does_not_expire_it_until_a_real_input_changes() {
    let (model, [input, left, header, other, user]) = book(
        config(Mode::AutomaticExceptTables, false),
        [
            CellValue::Number(2.),
            CellValue::Blank,
            CellValue::Number(3.),
            CellValue::Number(5.),
            formula("=C2+D2"),
        ],
    );
    let doc = Document::new(model).unwrap();
    let (template, anchor, member) = (
        Address { row: 1, ..left },
        Address { row: 1, ..header },
        Address { row: 1, ..other },
    );
    let data = DataTable {
        results: CellRange {
            column_count: 2,
            ..one(anchor)
        },
        row_input: Some(input),
        column_input: None,
    };
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        set_value(tx, template, formula("=A1*2"))?;
        data.insert(tx)
    })
    .unwrap();
    let mut engine = Calculator::default();
    let initial = run(&mut engine, &doc, Command::Recalculate, 1.);
    number(&initial.snapshot, user, 16.);
    for calculator in [&mut engine, &mut Calculator::default()] {
        let saved = run(calculator, &doc, Command::Save, 2.);
        assert!(saved.evaluated.is_empty());
        assert!(saved.failures.is_empty());
        assert!(pending(&saved.snapshot).is_empty());
        assert_eq!(saved.snapshot.recalculate_on_load(), None);
        assert_eq!(saved.snapshot.version(), initial.snapshot.version());
        assert_eq!(saved.snapshot.spill(anchor), Some(data.results));
        number(&saved.snapshot, anchor, 6.);
        number(&saved.snapshot, member, 10.);
        number(&saved.snapshot, user, 16.);
    }
    edit(&doc, header, CellValue::Number(7.));
    let changed = run(&mut engine, &doc, Command::Save, 3.);
    assert!(changed.failures.is_empty());
    assert_eq!(pending(&changed.snapshot), BTreeSet::from([anchor, user]));
    assert_eq!(changed.snapshot.recalculate_on_load(), Some(true));
    assert!(changed.snapshot.confirmed_result(member).is_none());
    assert!(changed.snapshot.confirmed_result(user).is_none());
    let manual = run(&mut engine, &doc, Command::Recalculate, 4.);
    number(&manual.snapshot, user, 24.);
    let ready = run(&mut engine, &doc, Command::Save, 5.);
    assert!(pending(&ready.snapshot).is_empty());
    assert_eq!(ready.snapshot.recalculate_on_load(), None);
    number(&ready.snapshot, user, 24.);

    edit(&doc, template, formula("=A1+NOW()"));
    let clock = run(&mut engine, &doc, Command::Full, 6.);
    number(&clock.snapshot, user, 24.);
    let volatile = run(&mut engine, &doc, Command::Save, 7.);
    assert!(volatile.failures.is_empty());
    assert_eq!(pending(&volatile.snapshot), BTreeSet::from([anchor, user]));
    assert_eq!(volatile.evaluated, BTreeSet::from([template]));
    assert!(volatile.snapshot.confirmed_result(anchor).is_none());
    number(&volatile.snapshot, template, 9.);
}

#[test]
fn changing_a_workbook_slot_expires_only_its_positional_references_names_and_dependents() {
    use eoc_model::DefinedName;
    use eoc_table::calculation::stale_caches;
    let (mut model, cells) = book(
        config(Mode::Manual, false),
        [
            formula("='[1]S 2'!$A$1"),
            formula("=[2]S!A1"),
            formula("=A1+1"),
            formula("=B1+1"),
            formula("=Price"),
            formula("=Qty"),
            formula("=E1+F1"),
            formula("=6*7"),
        ],
    );
    let [a, b, c, d, e, f, g, _] = cells;
    for (key, path) in [("1", "../1.xlsx"), ("2", "../2.xlsx")] {
        model.set_workbook_link(key, path).unwrap();
    }
    for (name, source) in [("Price", "='[1]S 2'!$A$1"), ("Qty", "=[2]S!A1")] {
        model
            .set_defined_name(DefinedName {
                sheet: None,
                name: name.into(),
                formula: source.into(),
            })
            .unwrap();
    }
    for (at, n) in cells.into_iter().zip([7., 42., 8., 43., 7., 42., 49., 42.]) {
        model
            .record_formula_cache(one(at), Some(Value::Number(n)))
            .unwrap();
    }
    let doc = Document::new(model).unwrap();
    let base = doc.snapshot().unwrap();
    let one_changed = doc
        .edit(base.version(), |tx| tx.set_workbook_link("1", "../3.xlsx"))
        .unwrap();
    assert_eq!(
        stale_caches(base.model(), &one_changed).unwrap(),
        BTreeSet::from([a, c, e, g])
    );
    let restored = doc.undo(one_changed.version()).unwrap();
    let two_removed = doc
        .edit(restored.version(), |tx| {
            tx.remove_workbook_link("2").map(drop)
        })
        .unwrap();
    assert_eq!(
        stale_caches(base.model(), &two_removed).unwrap(),
        BTreeSet::from([b, d, f, g])
    );
    assert_eq!(
        two_removed.model().formula_cache(a),
        Some(&Value::Number(7.))
    );
    assert_eq!(
        two_removed.model().formula_cache(b),
        Some(&Value::Number(42.))
    );
}

#[test]
fn a_fresh_manual_calculator_never_reconfirms_a_retained_indirect_value_after_its_target_changes() {
    let (model, [input, _, dynamic, user]) = book(
        config(Mode::Manual, false),
        [
            CellValue::Number(2.),
            CellValue::Text("A1".into()),
            formula("=INDIRECT(B1)"),
            formula("=C1+1"),
        ],
    );
    let doc = Document::new(model).unwrap();
    let prior = run(&mut Calculator::default(), &doc, Command::Full, 1.);
    number(&prior.snapshot, dynamic, 2.);
    number(&prior.snapshot, user, 3.);
    let mut fresh = Calculator::default();
    let preserved = run(&mut fresh, &doc, Command::Save, 2.);
    assert_eq!(preserved.snapshot.version(), prior.snapshot.version());
    assert!(preserved.evaluated.is_empty());
    edit(&doc, input, CellValue::Number(9.));
    let deferred = run(&mut fresh, &doc, Command::Save, 3.);
    assert_eq!(pending(&deferred.snapshot), BTreeSet::from([dynamic, user]));
    assert_eq!(deferred.snapshot.recalculate_on_load(), Some(true));
    for at in [dynamic, user] {
        assert_eq!(deferred.snapshot.calculation_state(at), State::Stale);
        assert!(deferred.snapshot.confirmed_result(at).is_none());
    }
    let refreshed = run(&mut fresh, &doc, Command::Recalculate, 4.);
    number(&refreshed.snapshot, dynamic, 9.);
    number(&refreshed.snapshot, user, 10.);
}
