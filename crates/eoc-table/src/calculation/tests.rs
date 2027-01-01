use super::*;
use crate::edit::set_value;
use crate::workbook::new_workbook;
use eoc_model::CellValue;

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    calc.calculate(
        doc,
        doc.snapshot().unwrap().version(),
        command,
        Context {
            now: 45623.,
            seed: 51,
            cell_limit: 65536,
        },
    )
    .unwrap()
}

#[test]
fn filled_formulas_share_code_across_digit_boundaries_and_rebind_after_an_edit() {
    let doc = new_workbook().unwrap();
    let snapshot = doc.snapshot().unwrap();
    let table = snapshot.model().order()[0];
    let at = |row, column| Address { table, row, column };
    doc.edit(snapshot.version(), |tx| {
        set_value(tx, at(0, 4), CellValue::Number(9.))?;
        for n in 1..=120u32 {
            set_value(tx, at(n - 1, 0), CellValue::Number(n.into()))?;
            set_value(
                tx,
                at(n - 1, 1),
                CellValue::Formula(format!("=A{n}*1.25+$E$1")),
            )?;
        }
        Ok(())
    })
    .unwrap();
    let mut calc = Calculator::default();
    let report = run(&mut calc, &doc, Command::Edit);
    assert_eq!((calc.parsed, calc.reused), (1, 119));
    let first = calc.formulas.get(at(0, 1)).unwrap().unwrap();
    for row in 0..120 {
        let cell = at(row, 1);
        let current = calc.formulas.get(cell).unwrap().unwrap();
        assert!(std::ptr::eq(first.nodes(), current.nodes()));
        assert_eq!(
            report.snapshot.confirmed_result(cell),
            Some(&Value::Number(f64::from(row + 1) * 1.25 + 9.))
        );
        assert!(calc.dependents(at(row, 0)).contains(&cell));
    }
    doc.edit(report.snapshot.version(), |tx| {
        set_value(tx, at(40, 1), CellValue::Formula("=A85*10".into()))
    })
    .unwrap();
    let changed = run(&mut calc, &doc, Command::Edit);
    assert_eq!(changed.evaluated, BTreeSet::from([at(40, 1)]));
    assert!(calc.dependents(at(40, 0)).is_empty());
    assert_eq!(
        calc.dependents(at(84, 0)),
        BTreeSet::from([at(40, 1), at(84, 1)])
    );
    doc.edit(changed.snapshot.version(), |tx| {
        set_value(tx, at(84, 0), CellValue::Number(-1.))
    })
    .unwrap();
    let final_state = run(&mut calc, &doc, Command::Edit);
    assert_eq!(
        final_state.evaluated,
        BTreeSet::from([at(40, 1), at(84, 1)])
    );
    assert_eq!(
        final_state.snapshot.confirmed_result(at(40, 1)),
        Some(&Value::Number(-10.))
    );
    assert_eq!(
        final_state.snapshot.confirmed_result(at(84, 1)),
        Some(&Value::Number(7.75))
    );
    assert_eq!((calc.parsed, calc.reused), (0, 0));
}

#[test]
fn horizontal_fill_rebinds_mixed_and_bounded_ranges_but_not_error_literals() {
    let doc = new_workbook().unwrap();
    let base = doc.snapshot().unwrap();
    let table = base.model().order()[0];
    let at = |row, column| Address { table, row, column };
    doc.edit(base.version(), |tx| {
        for c in 24..28 {
            set_value(tx, at(1, c), CellValue::Number(f64::from(c)))?;
        }
        for (i, source) in [
            "=SUM(Y$2:Z2)+$Y2",
            "=SUM(Z$2:AA2)+$Y2",
            "=SUM(AA$2:AB2)+$Y2",
        ]
        .into_iter()
        .enumerate()
        {
            set_value(tx, at(0, i as u32), CellValue::Formula(source.into()))?;
        }
        set_value(tx, at(5, 0), CellValue::Formula("=XFD1".into()))?;
        set_value(tx, at(5, 1), CellValue::Formula("=#REF!".into()))
    })
    .unwrap();
    let mut calc = Calculator::default();
    let report = run(&mut calc, &doc, Command::Rebuild);
    assert_eq!((calc.parsed, calc.reused), (3, 2));
    for column in 0..3 {
        assert_eq!(
            report.snapshot.confirmed_result(at(0, column)),
            Some(&Value::Number(f64::from(73 + column * 2)))
        );
    }
    assert_eq!(
        report.snapshot.confirmed_result(at(5, 1)),
        Some(&Value::Error("#REF!".into()))
    );
    assert_eq!(
        calc.dependents(at(1, 26)),
        BTreeSet::from([at(0, 1), at(0, 2)])
    );
}

#[test]
fn reading_formulas_takes_free_slots_only_and_lets_input_run_first() {
    use eoc_model::tasks::{Queue, Scheduler, Task, TaskSpec, TaskState};

    let doc = new_workbook().unwrap();
    let blank = doc.snapshot().unwrap();
    let id = blank.model().order()[0];
    let rows = 3 * 32 * BLOCK_ROWS;
    let mut grid =
        eoc_model::Table::new(eoc_model::WORKSHEET_ROWS, eoc_model::WORKSHEET_COLUMNS).unwrap();
    for row in 0..rows {
        let source = CellValue::Formula(format!("=A{}*2", row + 1));
        grid.set_value(row, 1, source).unwrap();
    }
    doc.edit(blank.version(), |tx| {
        tx.replace(id, eoc_model::Object::Table(grid))
    })
    .unwrap();
    let snapshot = doc.snapshot().unwrap();
    let idle = AtomicBool::new(false);
    for limit in [1, 3] {
        let slots = std::num::NonZeroUsize::new(limit).unwrap();
        let scheduler = Scheduler::new(slots);
        let work = TaskSpec::new(Queue::Standard);
        let mut calc = Calculator::default();
        scheduler
            .enter(work, || calc.load(&snapshot, None, &idle))
            .unwrap()
            .unwrap();
        assert_eq!(calc.formulas.len(), rows as usize);
        assert_eq!(
            (scheduler.stats().peak, scheduler.stats().running),
            (limit, 0)
        );
    }
    let one = Scheduler::new(std::num::NonZeroUsize::MIN);
    one.enter(TaskSpec::new(Queue::Standard), || {
        let input: Task<(), ModelError> = one
            .submit(TaskSpec::new(Queue::Interactive), &[], |_| Ok(()))
            .unwrap();
        assert_eq!(input.status().state, TaskState::Queued);
        Calculator::default().load(&snapshot, None, &idle).unwrap();
        assert_eq!(input.status().state, TaskState::Completed);
    })
    .unwrap();
}
