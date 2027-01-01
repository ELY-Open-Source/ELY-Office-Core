//! Acceptance flow A30: two open workbooks with different calculation modes in one session.

use std::sync::{Arc, atomic::AtomicBool};

use eoc::model::DocumentId;
use eoc::model::{
    CalculatedValue as Value, CalculationMode as Mode, CalculationState as State,
    CellAddress as Address, CellRange, CellValue, Document, ObjectId, Snapshot,
};
use eoc::table::calculation::{Calculator, Command, DataTable, Report, Stop};
use eoc::table::edit::{set_number_format, set_value};
use eoc::table::eval::Context;
use eoc::table::workbook::table;
use eoc::{Conformance, FileError, FileFormat, SavePlan, SaveTarget, Session};

type Result<T = ()> = std::result::Result<T, FileError>;

const XLSX: FileFormat = FileFormat::Xlsx(Conformance::Transitional);
const MONEY: &str = "\"¥\"#,##0.00";
const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 30,
    cell_limit: 65_536,
};

fn at(table: ObjectId, row: u32, column: u32) -> Address {
    Address { table, row, column }
}

fn formula(source: &str) -> CellValue {
    CellValue::Formula(source.into())
}

fn sheet(snapshot: &Snapshot) -> ObjectId {
    snapshot.model().order()[0]
}

fn trial(id: ObjectId) -> DataTable {
    DataTable {
        results: CellRange {
            table: id,
            first_row: 1,
            first_column: 5,
            row_count: 3,
            column_count: 1,
        },
        row_input: None,
        column_input: Some(at(id, 0, 0)),
    }
}

/// An amount, its formula, a pair of circular cells, a linked cell and a one-variable what-if table.
fn book(session: &mut Session<'_>, mode: Mode, iterate: Option<u32>) -> Result<DocumentId> {
    let id = session.create(XLSX)?;
    let doc = session.document(id)?;
    let blank = doc.snapshot()?;
    let grid = sheet(&blank);
    let mut settings = blank.model().calculation_settings();
    settings.mode = mode;
    settings.calc_on_save = false;
    if let Some(count) = iterate {
        settings.iterate = true;
        settings.iterate_count = count;
        settings.iterate_delta = 0.0001;
    }
    doc.edit(blank.version(), |tx| {
        tx.set_calculation_settings(settings)?;
        set_value(tx, at(grid, 0, 0), CellValue::Number(100.))?;
        set_value(tx, at(grid, 0, 1), formula("=A1*1.5"))?;
        set_value(tx, at(grid, 0, 2), formula("=D1/2+A1"))?;
        set_value(tx, at(grid, 0, 3), formula("=C1/2"))?;
        set_value(tx, at(grid, 0, 5), formula("=B1"))?;
        for (row, input) in [10., 20., 30.].into_iter().enumerate() {
            set_value(tx, at(grid, row as u32 + 1, 4), CellValue::Number(input))?;
        }
        trial(grid).insert(tx)
    })?;
    Ok(id)
}

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    let version = doc.snapshot().unwrap().version();
    calc.calculate(doc, version, command, CONTEXT).unwrap()
}

fn result(snapshot: &Snapshot, row: u32, column: u32) -> Option<&Value> {
    snapshot.confirmed_result(at(sheet(snapshot), row, column))
}

#[test]
fn a30_modes_formats_and_iteration_of_one_workbook_never_reach_the_other() -> Result {
    let mut session = Session::default();
    let auto = book(&mut session, Mode::Automatic, Some(60))?;
    let manual = book(&mut session, Mode::Manual, None)?;
    let (left, right) = (session.document(auto)?, session.document(manual)?);
    let mut calc = Calculator::default();

    // The same calculator serves both. Each workbook keeps its own mode.
    let first = run(&mut calc, left, Command::Edit);
    let idle = run(&mut calc, right, Command::Edit);
    assert_eq!(result(&first.snapshot, 0, 1), Some(&Value::Number(150.)));
    assert!(idle.evaluated.is_empty());
    assert_eq!(result(&idle.snapshot, 0, 1), None);

    // The circular pair converges only where iteration is on, and the state can be read.
    let [cycle] = first.cycles.as_slice() else {
        panic!("{:?}", first.cycles)
    };
    assert_eq!(cycle.stop, Stop::Converged);
    assert!(cycle.iterations > 1 && cycle.iterations <= 60);
    assert!(cycle.change.unwrap() <= 0.0001);
    let Some(Value::Number(c)) = result(&first.snapshot, 0, 2) else {
        panic!()
    };
    assert!((c - 400. / 3.).abs() < 0.001, "{c}");
    let forced = run(&mut calc, right, Command::Full);
    let [stopped] = forced.cycles.as_slice() else {
        panic!("{:?}", forced.cycles)
    };
    assert_eq!((stopped.stop, stopped.iterations), (Stop::Disabled, 0));
    assert_eq!(result(&forced.snapshot, 0, 2), None);

    // Format an amount on one side, break the circle on the other.
    let before = right.snapshot()?;
    let formatted = left.edit(first.snapshot.version(), |tx| {
        set_number_format(tx, at(sheet(&first.snapshot), 0, 1), Some(MONEY.into()))
    })?;
    let id = sheet(&formatted);
    assert_eq!(
        table(formatted.model(), id)?.number_format(0, 1),
        Some(MONEY)
    );
    assert_eq!(result(&formatted, 0, 1), Some(&Value::Number(150.)));
    assert_eq!(right.snapshot()?.version(), before.version());
    assert_eq!(
        table(before.model(), sheet(&before))?.number_format(0, 1),
        None
    );
    let open = right.edit(before.version(), |tx| {
        set_value(tx, at(sheet(&before), 0, 3), CellValue::Number(20.))
    })?;
    assert_eq!(result(&open, 0, 2), None);
    let fixed = run(&mut calc, right, Command::Recalculate);
    assert!(fixed.cycles.is_empty() && fixed.failures.is_empty());
    assert_eq!(result(&fixed.snapshot, 0, 2), Some(&Value::Number(110.)));
    assert_eq!(left.snapshot()?.version(), formatted.version());

    // Both what-if tables follow their own input and never write it.
    for (doc, input) in [(left, 100.), (right, 100.)] {
        let report = run(&mut calc, doc, Command::Full);
        for (row, expected) in [(1, 15.), (2, 30.), (3, 45.)] {
            assert_eq!(
                result(&report.snapshot, row, 5),
                Some(&Value::Number(expected))
            );
        }
        let id = sheet(&report.snapshot);
        assert_eq!(
            table(report.snapshot.model(), id)?.value(0, 0),
            CellValue::Number(input)
        );
    }
    for (doc, mode, iterate) in [(left, Mode::Automatic, true), (right, Mode::Manual, false)] {
        let settings = doc.snapshot()?.model().calculation_settings();
        assert_eq!((settings.mode, settings.iterate), (mode, iterate));
    }
    Ok(())
}

#[test]
fn a30_a_manual_workbook_reopens_with_its_formulas_waiting_and_its_link_unread() -> Result {
    let mut session = Session::default();
    let id = book(&mut session, Mode::Manual, None)?;
    let doc = session.document(id)?;
    let start = doc.snapshot()?;
    let grid = sheet(&start);
    doc.edit(start.version(), |tx| {
        set_value(tx, at(grid, 0, 3), CellValue::Number(20.))
    })?;
    let mut calc = Calculator::default();
    let ready = run(&mut calc, doc, Command::Recalculate).snapshot;
    let edited = doc.edit(ready.version(), |tx| {
        set_value(tx, at(grid, 0, 0), CellValue::Number(200.))
    })?;
    let (report, plan) = session
        .prepare_workbook_save(
            edited.version(),
            SaveTarget::NewFile,
            &mut calc,
            CONTEXT,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(report.evaluated.is_empty());
    let SavePlan::Write(bytes) = plan else {
        panic!("expected a written file")
    };

    let copy = session.open_bytes(&bytes)?;
    let reopened = session.document(copy)?;
    let snapshot = reopened.snapshot()?;
    let grid = sheet(&snapshot);
    let settings = snapshot.model().calculation_settings();
    assert_eq!(settings.mode, Mode::Manual);
    assert!(!settings.calc_on_save && !settings.iterate);
    assert_eq!(
        table(snapshot.model(), grid)?.formula(0, 1),
        Some("=A1*1.5")
    );
    assert_eq!(snapshot.calculation_state(at(grid, 0, 1)), State::Stale);
    assert_eq!(snapshot.confirmed_result(at(grid, 0, 1)), None);
    let mut calc = Calculator::default();
    let idle = run(&mut calc, reopened, Command::Edit);
    assert!(idle.evaluated.is_empty());
    let done = run(&mut calc, reopened, Command::Recalculate);
    assert_eq!(result(&done.snapshot, 0, 1), Some(&Value::Number(300.)));
    assert_eq!(result(&done.snapshot, 0, 2), Some(&Value::Number(210.)));
    Ok(())
}

#[test]
fn a30_a_missing_link_is_not_refreshed_by_any_calculation() -> Result {
    let book = include_bytes!("../../../tests/fixtures/analysis.xlsx");
    let mut session = Session::default();
    let id = session.open_bytes(book)?;
    let doc = session.document(id)?;
    let opened = doc.snapshot()?;
    let links = session.external_links(&opened)?;
    assert!(!links.is_empty());
    let seen: Vec<_> = links
        .iter()
        .map(|link| (link.source.to_owned(), link.cache.map(<[u8]>::to_vec)))
        .collect();
    assert!(seen.iter().all(|(source, _)| source.contains("rates.xlsx")));
    let mut calc = Calculator::default();
    for command in [
        Command::Edit,
        Command::Recalculate,
        Command::Full,
        Command::Rebuild,
    ] {
        let report = run(&mut calc, doc, command);
        assert_eq!(
            report.snapshot.version().external,
            opened.version().external
        );
        let after: Vec<_> = session
            .external_links(&report.snapshot)?
            .iter()
            .map(|link| (link.source.to_owned(), link.cache.map(<[u8]>::to_vec)))
            .collect();
        assert_eq!(after, seen);
        for user in report.failures.keys() {
            assert_eq!(report.snapshot.confirmed_result(*user), None);
        }
    }
    Ok(())
}
