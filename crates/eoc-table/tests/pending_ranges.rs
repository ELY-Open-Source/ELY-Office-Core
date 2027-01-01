//! Formulas that read a long range before the formulas in it have results.
use eoc_model::{
    CalculatedValue as Value, CellAddress, CellValue as Input, Document, Object, ObjectId, Table,
    WORKSHEET_COLUMNS, WORKSHEET_ROWS,
};
use eoc_table::calculation::{Calculator, Command, Report};
use eoc_table::edit::set_value;
use eoc_table::eval::Context;
use eoc_table::workbook::{add_sheet, new_workbook};

const CLOCK: Context = Context {
    now: 46_000.,
    seed: 3,
    cell_limit: 1 << 24,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn sheet(cells: impl IntoIterator<Item = (u32, u32, Input)>) -> Object {
    let mut grid = Table::new(WORKSHEET_ROWS, WORKSHEET_COLUMNS).unwrap();
    for (row, column, value) in cells {
        grid.set_value(row, column, value).unwrap();
    }
    Object::Table(grid)
}

fn run(calc: &mut Calculator, doc: &Document, command: Command) -> Report {
    let version = doc.snapshot().unwrap().version();
    calc.calculate(doc, version, command, CLOCK).unwrap()
}

fn set(doc: &Document, cell: CellAddress, value: Input) {
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        set_value(tx, cell, value)
    })
    .unwrap();
}

/// The first sheet asks for keys of the second. Its total stands above the lookups it adds up.
fn lookups(queries: u32, exact: bool) -> (Document, ObjectId, ObjectId) {
    let doc = new_workbook().unwrap();
    let query = doc.snapshot().unwrap().model().order()[0];
    let count = queries * 2;
    let name = |n: u32| Input::Text(format!("K{n:06}-{:03}", n * 7919 % 1000));
    let mut keys = None;
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        let id = add_sheet(tx, "Keys")?;
        keys = Some(id);
        let entries = (0..count).flat_map(|row| {
            let value = Input::Number(f64::from(row));
            [(row, 0, name(row)), (row, 1, value)]
        });
        tx.replace(id, sheet(entries))?;
        let total = Input::Formula(format!("=SUM(B2:B{})", queries + 1));
        let asked = (0..queries).flat_map(|n| {
            let (row, line) = (n + 1, n + 2);
            let code = if exact {
                format!("=XLOOKUP(A{line},Keys!$A$1:$A${count},Keys!$B$1:$B${count})")
            } else {
                format!("=INDEX(Keys!$B$1:$B${count},MATCH(A{line},Keys!$A$1:$A${count},0))")
            };
            // The step shares no factor with the number of keys.
            let wanted = (u64::from(n) * 7_777 % u64::from(count)) as u32;
            [(row, 0, name(wanted)), (row, 1, Input::Formula(code))]
        });
        tx.replace(query, sheet([(0, 3, total)].into_iter().chain(asked)))
    })
    .unwrap();
    (doc, query, keys.unwrap())
}

#[test]
fn work_for_lookups_below_their_total_grows_with_their_number() {
    for exact in [true, false] {
        for queries in [10_000, 20_000, 40_000] {
            let (doc, query, keys) = lookups(queries, exact);
            let total: u64 = (0..u64::from(queries))
                .map(|n| n * 7_777 % u64::from(queries * 2))
                .sum();
            let mut calc = Calculator::default();
            let first = run(&mut calc, &doc, Command::Rebuild);
            assert!(first.failures.is_empty() && first.cycles.is_empty());
            assert_eq!(first.evaluated.len(), queries as usize + 1);
            assert_eq!(
                first.snapshot.confirmed_result(at(query, 0, 3)),
                Some(&Value::Number(total as f64))
            );
            // Every lookup once, and the total once for each doubling of what it waited for.
            let again = first.attempts - first.evaluated.len();
            assert!(again <= 32, "{queries}: {again}");
            assert_eq!(first.scans.lookup_builds, 1);
            assert_eq!(first.scans.lookup_hits, queries as usize - 1);
            assert_eq!(first.scans.cells_read, queries as usize * 2);

            // Key 7,777 is asked for once, by the second query.
            set(&doc, at(keys, 7_777, 1), Input::Number(0.));
            let edited = run(&mut calc, &doc, Command::Edit);
            assert!(edited.evaluated.contains(&at(query, 2, 1)));
            assert_eq!(edited.evaluated.len(), 2);
            assert_eq!(edited.attempts, 3);
            assert_eq!(
                edited.snapshot.confirmed_result(at(query, 0, 3)),
                Some(&Value::Number((total - 7_777) as f64))
            );
        }
    }
}

/// D1 adds up column B, whose formulas copy column F by position. The given rows hold something else.
fn copies(special: &[(u32, &str)]) -> (Document, ObjectId) {
    let doc = new_workbook().unwrap();
    let id = doc.snapshot().unwrap().model().order()[0];
    let copied = (0..200).flat_map(|row| {
        let code = special.iter().find(|(at, _)| *at == row).map_or_else(
            || format!("=INDEX($F$1:$F$200,{})", row + 1),
            |(_, code)| (*code).into(),
        );
        [
            (row, 5, Input::Number(f64::from(row))),
            (row + 1, 1, Input::Formula(code)),
        ]
    });
    let total = (0, 3, Input::Formula("=SUM(B2:B201)".into()));
    let content = sheet(copied.chain([total]));
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        tx.replace(id, content)
    })
    .unwrap();
    (doc, id)
}

#[test]
fn a_cell_that_the_reader_never_reaches_does_not_close_a_cycle() {
    // The error in row 21 ends the total before it reads row 31, which reads the total.
    let (doc, id) = copies(&[(20, "=INDEX($F$1:$F$200,500)"), (30, "=D1")]);
    let report = run(&mut Calculator::default(), &doc, Command::Rebuild);
    assert!(report.cycles.is_empty() && report.failures.is_empty());
    assert_eq!(report.evaluated.len(), 201);
    for cell in [at(id, 0, 3), at(id, 31, 1)] {
        assert_eq!(
            report.snapshot.confirmed_result(cell),
            Some(&Value::Error("#REF!".into()))
        );
    }
}

#[test]
fn a_real_cycle_through_a_long_range_names_only_its_members() {
    let (doc, id) = copies(&[(130, "=D1+1")]);
    let report = run(&mut Calculator::default(), &doc, Command::Rebuild);
    let members: Vec<_> = report.cycles.iter().map(|c| c.members.clone()).collect();
    assert_eq!(members, [vec![at(id, 0, 3), at(id, 131, 1)]]);
    assert_eq!(report.failures.len(), 2);
    assert_eq!(report.evaluated.len(), 199);
    assert_eq!(
        report.snapshot.confirmed_result(at(id, 200, 1)),
        Some(&Value::Number(199.))
    );
}
