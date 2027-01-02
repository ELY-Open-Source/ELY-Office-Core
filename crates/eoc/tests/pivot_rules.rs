//! Conditional formats of pivot tables are shown from their stored cells, as Excel 16.0.20625 shows
//! the workbooks of `bench/office/excel_pivot_rules.ps1`.
use std::collections::BTreeMap;
use std::path::Path;

use eoc::model::{CellAddress, CellValue, Snapshot};
use eoc::table::eval::Context;
use eoc::table::rules::Evaluator;
use eoc::table::{edit, pivot, workbook};
use eoc::{SaveTarget, Session};
use eoc_io::Result;

const LOOKS: &str = include_str!("../../eoc-table/tests/excel/pivot_rules.tsv");
/// The header, the grand total and the subtotals of columns in the style of the report.
const STYLE: [&str; 2] = ["C0E6F5", "D9D9D9"];
const CONTEXT: Context = Context {
    now: 46_389.5,
    seed: 1,
    cell_limit: 10_000,
};

fn open(name: &str) -> Vec<u8> {
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/rules/pivots");
    std::fs::read(fixtures.join(format!("{name}.xlsx"))).unwrap()
}

/// Cells whose fill by the rules is another one than in Excel, and how many cells have one.
fn compare(name: &str, state: &Snapshot, rows: &[[&str; 2]]) -> (Vec<String>, usize) {
    let sheet = state.model().order()[0];
    let mut rules = Evaluator::new(state, &CONTEXT);
    let (mut wrong, mut filled) = (Vec::new(), 0);
    for [row, cells] in rows {
        let row = row.parse::<u32>().unwrap() - 1;
        for (column, cell) in (0..).zip(cells.split('|')) {
            let at = CellAddress {
                table: sheet,
                row,
                column,
            };
            let found = rules.style(at).unwrap().fill_rgb();
            let found = found.map(|[r, g, b]| format!("{r:02X}{g:02X}{b:02X}"));
            let excel = cell.split_once('#').map(|(_, rgb)| rgb);
            filled += usize::from(found.is_some());
            if found.as_deref() != excel.filter(|rgb| !STYLE.contains(rgb)) {
                wrong.push(format!("{name} {row} {column}: {found:?}, Excel {excel:?}"));
            }
        }
    }
    let skipped: Vec<_> = rules.skipped().collect();
    assert!(skipped.is_empty(), "{name}: {skipped:?}");
    (wrong, filled)
}

fn recorded() -> BTreeMap<&'static str, Vec<[&'static str; 2]>> {
    let mut books = BTreeMap::<_, Vec<_>>::new();
    for line in LOOKS.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [book, _, row, cells] = fields[..] else {
            panic!("{line}");
        };
        books.entry(book).or_default().push([row, cells]);
    }
    books
}

#[test]
fn rules_of_pivot_tables_look_as_in_excel_and_survive_other_edits() -> Result<()> {
    let (mut wrong, mut filled) = (Vec::new(), 0);
    let books = recorded();
    assert_eq!(books.len(), 36);
    for (name, rows) in books {
        let mut session = Session::default();
        let file = session.open_bytes(&open(name))?;
        let doc = session.document(file)?;
        let start = doc.snapshot()?;
        let (differing, count) = compare(name, &start, &rows);
        wrong.extend(differing);
        filled += count;
        // Another sheet changes, and the rules are saved with what ties them to the report.
        let other = CellAddress {
            table: start.model().order()[1],
            row: 40,
            column: 8,
        };
        let edited = doc.edit(start.version(), |tx| {
            edit::set_value(tx, other, CellValue::Number(7.))
        })?;
        let saved = session.encode(&edited, SaveTarget::NewFile)?;
        let (_, reopened) = eoc_io::Package::open(&saved)?;
        let read = reopened.snapshot()?;
        wrong.extend(compare(name, &read, &rows).0);
        let [before, after] = [&start, &read].map(|state| {
            let sheet = workbook::table(state.model(), state.model().order()[0]).unwrap();
            (sheet.annotations().clone(), sheet.pivot_counts().to_vec())
        });
        assert_eq!(before.0.rules.len(), after.0.rules.len(), "{name}");
        assert_eq!(before.1, after.1, "{name}");
    }
    assert!(wrong.is_empty(), "{}: {wrong:#?}", wrong.len());
    assert!(filled > 400, "{filled}");
    Ok(())
}

#[test]
fn data_bars_of_a_pivot_table_are_drawn() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&open("field_bar"))?;
    let state = session.document(file)?.snapshot()?;
    let mut rules = Evaluator::new(&state, &CONTEXT);
    let mut marked = Vec::new();
    for row in 0..20 {
        for column in 0..7 {
            let at = CellAddress {
                table: state.model().order()[0],
                row,
                column,
            };
            if rules.cell(at).unwrap().1 != Default::default() {
                marked.push((row, column));
            }
        }
    }
    let values: Vec<_> = (4..17)
        .flat_map(|row| (1..5).map(move |column| (row, column)))
        // The bar of the smallest value has no length.
        .filter(|at| *at != (9, 1))
        .collect();
    assert_eq!(marked, values);
    Ok(())
}

/// Until a refresh computes the cells of such rules anew, it is refused, and nothing changes.
#[test]
fn a_report_with_rules_is_not_refreshed_without_them() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(&open("corner_top_rows"))?;
    let doc = session.document(file)?;
    let start = doc.snapshot()?;
    let [report, data] = [0, 1].map(|at| start.model().order()[at]);
    let changed = doc.edit(start.version(), |tx| {
        let at = CellAddress {
            table: data,
            row: 1,
            column: 3,
        };
        edit::set_value(tx, at, CellValue::Number(500.))
    })?;
    let anchor = CellAddress {
        table: report,
        row: 2,
        column: 0,
    };
    let refused = pivot::refresh(doc, &changed, anchor).err();
    assert_eq!(refused, Some(pivot::Error::Missing(anchor)));
    assert_eq!(doc.snapshot()?.version(), changed.version());
    // The report is named as one that no longer shows its source.
    let old = pivot::outdated(&changed).unwrap();
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].output.table, report);
    Ok(())
}
