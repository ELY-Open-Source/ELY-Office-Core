//! Stored results after cells moved or changed. Excel 16.0.20625 keeps the last result of a formula with its cell,
//! wherever the cell goes, and marks it when it is out of date. No cell ever shows the result of another one.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use eoc::model::{
    CalculatedValue, CellAddress, CellKind, CellRange, CellValue, FormulaKind, ModelError,
    ObjectId, Snapshot, TableTotal, TotalFunction, Transaction,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::eval::Context;
use eoc::table::grid::shown_text;
use eoc::table::{
    edit::{self, Axis, Resize, resize, set_value},
    remap::{self, SortKey},
    structured, workbook,
};
use eoc::{Conformance, DocumentApp, FileFormat, OdfVersion, SavePlan, SaveTarget, Session};

const CONTEXT: Context = Context {
    now: 46_387.75,
    seed: 57,
    cell_limit: 65_536,
};

fn formats() -> [FileFormat; 4] {
    [
        DocumentApp::Table.ooxml(Conformance::Transitional),
        DocumentApp::Table.ooxml(Conformance::Strict),
        DocumentApp::Table.odf(OdfVersion::V1_2),
        DocumentApp::Table.odf(OdfVersion::V1_4),
    ]
}

fn open(bytes: &[u8]) -> (Session<'static>, Snapshot) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let snapshot = session.document(id).unwrap().snapshot().unwrap();
    (session, snapshot)
}

fn place(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.len() as u32,
        column_count: columns.len() as u32,
    }
}

/// The first sheet has numbers in A, twice as much in B, a text in C, a running sum in D and an array in E.
/// The second one reads the first. With `extra`, a third one has a table and an array that spills.
fn sample(format: FileFormat, rows: u32, extra: bool) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(format).unwrap();
    let doc = session.document(id).unwrap();
    let base = doc.snapshot().unwrap();
    let first = base.model().order()[0];
    let name = base.model().sheet(first).unwrap().name.clone();
    let filled = doc
        .edit(base.version(), |tx| {
            let formula = |text: String| CellValue::Formula(text);
            for row in 0..rows {
                let n = row + 1;
                let value = f64::from((row * 37) % 101 + 1);
                set_value(tx, place(first, row, 0), CellValue::Number(value))?;
                set_value(tx, place(first, row, 1), formula(format!("=A{n}*2")))?;
                set_value(tx, place(first, row, 2), formula(format!("=A{n}&\"x\"")))?;
                set_value(tx, place(first, row, 3), formula(format!("=SUM(A$1:A{n})")))?;
            }
            edit::set_array_formula(tx, area(first, 0..3, 4..5), "=A1:A3+1")?;
            let second = workbook::add_sheet(tx, "Second")?;
            for row in 0..rows.min(20) {
                let n = row + 1;
                let text = format!("={name}!B{n}+1");
                set_value(tx, place(second, row, 0), formula(text))?;
            }
            if extra {
                extras(tx, &name, formats()[..2].contains(&format))?;
            }
            name_formulas(tx)
        })
        .unwrap();
    let report = Calculator::default()
        .calculate(doc, filled.version(), Command::Save, CONTEXT)
        .unwrap();
    assert!(report.failures.is_empty());
    session
        .encode(&report.snapshot, SaveTarget::NewFile)
        .unwrap()
}

/// The number format of a formula tells its cell from all others, because it goes wherever the cell goes.
fn name_formulas(tx: &mut Transaction<'_>) -> Result<(), ModelError> {
    for (sheet, id) in tx.model().order().to_vec().into_iter().enumerate() {
        let table = workbook::table(tx.model(), id)?;
        let cells: Vec<_> = table.indexed_cells(CellKind::Formula).collect();
        for (row, column) in cells.into_iter().filter(|(row, _)| *row < 20) {
            let name = format!("0.00\"s{sheet}r{row}c{column}\"");
            edit::set_number_format(tx, place(id, row, column), Some(name))?;
        }
    }
    Ok(())
}

/// The stored result of every named formula.
fn named_results(snapshot: &Snapshot) -> BTreeMap<String, CalculatedValue> {
    let model = snapshot.model();
    let mut found = BTreeMap::new();
    for &id in model.order() {
        let table = workbook::table(model, id).unwrap();
        for (row, column) in table.indexed_cells(CellKind::Formula) {
            if let (Some(name), Some(value)) = (
                table.number_format(row, column),
                model.formula_cache(place(id, row, column)),
            ) {
                found.insert(name.to_owned(), value.clone());
            }
        }
    }
    found
}

/// A file that was saved without a calculation, against the results that its cells had before the edits.
fn misplaced(bytes: &[u8], before: &BTreeMap<String, CalculatedValue>, xlsx: bool) -> Vec<String> {
    let (session, saved) = open(bytes);
    let doc = session.document(saved.version().document).unwrap();
    let report = Calculator::default()
        .calculate(doc, saved.version(), Command::Full, CONTEXT)
        .unwrap();
    let model = saved.model();
    let whole = model.calculation_settings().full_calc_on_load;
    let held = named_results(&saved);
    let mut found = Vec::new();
    for &id in model.order() {
        let table = workbook::table(model, id).unwrap();
        for (row, column) in table.indexed_cells(CellKind::Formula) {
            let at = place(id, row, column);
            let stored = model.formula_cache(at);
            let text = format!("{at:?} {}: {stored:?}", table.formula(row, column).unwrap());
            if stored.is_some()
                && stored != report.snapshot.confirmed_result(at)
                && xlsx
                && !(whole && model.stale_formula_cache(at))
            {
                found.push(format!("{text}, not marked"));
            }
            let Some(name) = table.number_format(row, column) else {
                continue;
            };
            let Some(last) = before.get(name) else {
                continue;
            };
            let spills = table
                .formula_region(row, column)
                .is_some_and(|group| group.kind == FormulaKind::Dynamic);
            // A table fills an inserted row with a formula that has the format of its neighbour and no result yet.
            let lost = stored.is_none() && !spills && !held.contains_key(name);
            if stored.is_some_and(|stored| stored != last) || xlsx && lost {
                found.push(format!("{text}, last {last:?}"));
            }
        }
    }
    found
}

fn extras(tx: &mut Transaction<'_>, first: &str, table: bool) -> Result<(), ModelError> {
    let third = workbook::add_sheet(tx, "Third")?;
    for (column, title) in ["Item", "Amount", "Twice"].into_iter().enumerate() {
        let title = CellValue::Text(title.into());
        set_value(tx, place(third, 0, column as u32), title)?;
    }
    for row in 1..6 {
        let n = row + 1;
        for (column, value) in [
            CellValue::Text(format!("Item {row}")),
            CellValue::Formula(format!("={first}!A{n}")),
            CellValue::Formula(format!("=B{n}*2")),
        ]
        .into_iter()
        .enumerate()
        {
            set_value(tx, place(third, row, column as u32), value)?;
        }
    }
    for (column, text) in [
        (4, format!("=SEQUENCE(3)+{first}!A2")),
        (5, "=SUM(E1#)".to_owned()),
        (6, "=E2+1".to_owned()),
    ] {
        set_value(tx, place(third, 0, column), CellValue::Formula(text))?;
    }
    if table {
        let id = structured::create(tx, area(third, 0..6, 0..3), "Goods")?;
        let twice = "=Goods[[#This Row],[Amount]]*2".to_owned();
        structured::set_calculated(tx, third, id, 3, Some(twice))?;
        for column in [2, 3] {
            let sum = TableTotal::Function(TotalFunction::Sum);
            structured::set_total(tx, third, id, column, sum)?;
        }
        let sum = CellValue::Formula("=SUM(Goods[Twice])".into());
        set_value(tx, place(third, 0, 7), sum)?;
    }
    Ok(())
}

fn results(snapshot: &Snapshot) -> BTreeMap<(usize, u32, u32), CalculatedValue> {
    let model = snapshot.model();
    let mut found = BTreeMap::new();
    for (sheet, &id) in model.order().iter().enumerate() {
        let table = workbook::table(model, id).unwrap();
        for (row, column) in table.indexed_cells(CellKind::Formula) {
            if let Some(value) = model.formula_cache(place(id, row, column)) {
                found.insert((sheet, row, column), value.clone());
            }
        }
    }
    found
}

/// Every result that a file stores after a calculation, against a calculation of the whole file.
fn faults(bytes: &[u8]) -> Vec<String> {
    let (session, saved) = open(bytes);
    let stored = results(&saved);
    let doc = session.document(saved.version().document).unwrap();
    let report = Calculator::default()
        .calculate(doc, saved.version(), Command::Full, CONTEXT)
        .unwrap();
    let model = saved.model();
    let mut found = Vec::new();
    for (sheet, &id) in model.order().iter().enumerate() {
        let table = workbook::table(model, id).unwrap();
        for (row, column) in table.indexed_cells(CellKind::Formula) {
            let at = place(id, row, column);
            let right = report.snapshot.confirmed_result(at);
            let old = stored.get(&(sheet, row, column));
            if old.is_none() || old != right {
                let formula = table.formula(row, column).unwrap();
                found.push(format!(
                    "sheet {sheet} row {} column {column} {formula}: {old:?}, right {right:?}",
                    row + 1
                ));
            }
        }
        // The cells an array spills into have no formula, but their values stand in the file too.
        for (row, column) in (0..40).flat_map(|row| (0..12).map(move |column| (row, column))) {
            let at = place(id, row, column);
            if table.formula(row, column).is_none() {
                let old = shown_text(&saved, at).unwrap();
                let right = shown_text(&report.snapshot, at).unwrap();
                if old != right {
                    found.push(format!(
                        "sheet {sheet} row {} column {column}: {old:?}, right {right:?}",
                        row + 1
                    ));
                }
            }
        }
    }
    found
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.0 >> 33) % u64::from(limit)) as u32
    }
}

fn change(
    tx: &mut Transaction<'_>,
    random: &mut Random,
    rows: u32,
    step: usize,
) -> Result<String, ModelError> {
    let order = tx.model().order().to_vec();
    let sheet = order[random.below(order.len() as u32) as usize];
    let first = order[0];
    let row = random.below(rows);
    let count = random.below(3) + 1;
    Ok(match random.below(9) {
        0 | 1 => {
            resize(tx, sheet, Axis::Rows, row, count, Resize::Insert)?;
            format!("{count} rows at {row}")
        }
        2 | 3 => {
            resize(tx, sheet, Axis::Rows, row, count, Resize::Delete)?;
            format!("{count} rows gone at {row}")
        }
        4 => {
            let column = random.below(4);
            resize(tx, first, Axis::Columns, column, 1, Resize::Insert)?;
            format!("column at {column}")
        }
        5 => {
            let to = random.below(rows);
            let from = area(first, row..row + count, 0..2);
            remap::move_range(tx, from, place(first, to, 0))?;
            format!("{count} rows moved from {row} to {to}")
        }
        6 => {
            let key = SortKey {
                column: 0,
                descending: random.below(2) == 0,
            };
            remap::sort_rows(tx, area(first, 4..rows, 0..3), &[key])?;
            "sorted".to_owned()
        }
        7 => {
            workbook::copy_sheet(tx, sheet, &format!("Copy {step}"))?;
            "copied".to_owned()
        }
        _ => {
            let value = CellValue::Number(f64::from(random.below(1000)));
            set_value(tx, place(first, row, 0), value)?;
            format!("typed at {row}")
        }
    })
}

/// One to three edits, then both ways to save. Gives the faults and what was not saved.
fn run(source: &[u8], xlsx: bool, seed: u64, rows: u32) -> (String, Vec<String>, Vec<String>) {
    let (session, before) = open(source);
    let doc = session.document(before.version().document).unwrap();
    let last = named_results(&before);
    let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut state = before;
    let mut steps = Vec::new();
    for step in 0..=random.below(3) as usize {
        let mut name = String::new();
        let edited = doc.edit(state.version(), |tx| {
            name = change(tx, &mut random, rows, step)?;
            Ok(())
        });
        match edited {
            Ok(edited) => {
                state = edited;
                steps.push(name);
            }
            Err(error) => steps.push(format!("({error:?})")),
        }
    }
    let (mut wrong, mut unsaved) = (Vec::new(), Vec::new());
    match session.encode(&state, SaveTarget::NewFile) {
        Ok(bytes) => wrong.extend(
            misplaced(&bytes, &last, xlsx)
                .into_iter()
                .map(|f| format!("plain {f}")),
        ),
        Err(error) => unsaved.push(format!("plain {error:?}")),
    }
    let saved = session.prepare_workbook_save(
        state.version(),
        SaveTarget::NewFile,
        &mut Calculator::default(),
        CONTEXT,
        Arc::new(AtomicBool::new(false)),
    );
    match saved {
        Ok((_, SavePlan::Write(bytes))) => wrong.extend(
            faults(&bytes)
                .into_iter()
                .map(|f| format!("calculated {f}")),
        ),
        Ok((_, SavePlan::Unchanged)) => unsaved.push("calculated: unchanged".to_owned()),
        Err(error) => unsaved.push(format!("calculated {error:?}")),
    }
    (steps.join(", "), wrong, unsaved)
}

fn check(seeds: std::ops::Range<u64>, rows: u32, extra: bool) {
    let (mut wrong, mut unsaved, mut saved) = (Vec::new(), Vec::new(), 0);
    for format in formats() {
        let source = sample(format, rows, extra);
        assert_eq!(faults(&source), Vec::<String>::new(), "{format:?}");
        for seed in seeds.clone() {
            let (steps, faults, refused) =
                run(&source, formats()[..2].contains(&format), seed, rows);
            saved += 2 - refused.len();
            let label = |text: &String| format!("{format:?} seed {seed} [{steps}] {text}");
            unsaved.extend(refused.iter().map(label));
            wrong.extend(faults.iter().take(3).map(label));
        }
    }
    println!("saved {saved}, not saved {}", unsaved.len());
    for line in &unsaved {
        println!("{line}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(saved > unsaved.len(), "{}", unsaved.join("\n"));
}

#[test]
fn random_edits_leave_no_wrong_result_in_a_file() {
    check(0..60, 12, false);
}

#[test]
fn random_edits_around_tables_and_spilled_arrays_leave_no_wrong_result_in_a_file() {
    check(200..260, 12, true);
}

#[test]
fn random_edits_of_many_rows_leave_no_wrong_result_in_a_file() {
    check(100..108, 700, false);
}

/// The case that was found first: the moved formula has the text of the one that stood there.
#[test]
fn a_moved_formula_does_not_take_the_result_of_the_one_before_it() {
    for format in formats() {
        let source = sample(format, 5, false);
        let (session, before) = open(&source);
        let doc = session.document(before.version().document).unwrap();
        let first = before.model().order()[0];
        // The array at the top would stand in the way of rows inside it.
        let edited = doc
            .edit(before.version(), |tx| {
                resize(tx, first, Axis::Rows, 0, 2, Resize::Insert)
            })
            .unwrap();
        let bytes = session.encode(&edited, SaveTarget::NewFile).unwrap();
        let xlsx = formats()[..2].contains(&format);
        let wrong = misplaced(&bytes, &named_results(&before), xlsx);
        assert_eq!(wrong, Vec::<String>::new(), "{format:?}");
    }
}
