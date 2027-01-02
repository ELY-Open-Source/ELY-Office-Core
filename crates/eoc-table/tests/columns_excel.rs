//! What a formula does to its table column, answered by Excel 16.0.20625.
use eoc_model::{
    CalculatedValue, CellAddress, CellRange, CellValue, Document, ModelError, Object, ObjectId,
    Snapshot, TableTotal, TotalFunction, Transaction,
};
use eoc_table::calculation::{Calculator, Command};
use eoc_table::edit::{clear_values, configure, fill, set_value, set_values};
use eoc_table::eval::Context;
use eoc_table::organize::{
    Arriving, CopiedCells, Find, Paste, PasteLimits, PasteOptions, SearchIn, paste_cells,
    paste_special, replace_all,
};
use eoc_table::remap::move_range;
use eoc_table::structured::{create, set_total};
use eoc_table::workbook::{new_workbook, protect_sheet, table};

const COLUMNS: &str = include_str!("excel/columns.tsv");

type Result<T = ()> = std::result::Result<T, ModelError>;

fn place(name: &str) -> (u32, u32) {
    let (column, row) = name.split_at(1);
    let column = u32::from(column.as_bytes()[0] - b'A');
    (row.parse::<u32>().unwrap() - 1, column)
}

fn area(table: ObjectId, name: &str) -> CellRange {
    let (first, last) = name.split_once(':').unwrap_or((name, name));
    let (first, last) = (place(first), place(last));
    CellRange {
        table,
        first_row: first.0,
        first_column: first.1,
        row_count: last.0 - first.0 + 1,
        column_count: last.1 - first.1 + 1,
    }
}

fn corner(area: CellRange) -> CellAddress {
    CellAddress {
        table: area.table,
        row: area.first_row,
        column: area.first_column,
    }
}

/// What a cell of a range gets when one text is entered into all of it.
fn entry(text: &str, rows: i64) -> CellValue {
    if text.starts_with('=') {
        CellValue::Formula(eoc_table::formula::shift(text, rows, 0).unwrap())
    } else {
        text.parse().map_or_else(
            |_| match text {
                "" => CellValue::Blank,
                _ => CellValue::Text(text.into()),
            },
            CellValue::Number,
        )
    }
}

fn entries(range: CellRange, text: &str) -> Vec<CellValue> {
    let cells = (0..range.row_count).flat_map(|row| (0..range.column_count).map(move |_| row));
    cells.map(|row| entry(text, i64::from(row))).collect()
}

fn book() -> Result<(Document, ObjectId)> {
    let doc = new_workbook()?;
    let start = doc.snapshot()?;
    let sheet = start.model().order()[0];
    doc.edit(start.version(), |tx| {
        for column in 0..4 {
            let at = |row| CellAddress {
                table: sheet,
                row,
                column,
            };
            let name = char::from(b'A' + column as u8);
            set_value(tx, at(2), CellValue::Text(name.into()))?;
            for row in 3..9 {
                if column < 3 {
                    let number = 10 * (row + 1) + column + 1;
                    set_value(tx, at(row), CellValue::Number(number.into()))?;
                }
            }
        }
        create(tx, area(sheet, "A3:D9"), "List").map(drop)
    })?;
    Ok((doc, sheet))
}

fn change(doc: &Document, edit: impl FnOnce(&mut Transaction<'_>) -> Result) -> Result<Snapshot> {
    doc.edit(doc.snapshot()?.version(), edit)
}

/// Writes cells as Excel does while it does not fill columns.
fn put(tx: &mut Transaction<'_>, range: CellRange, text: &str) -> Result {
    let mut grid = table(tx.model(), range.table)?.clone();
    let whole = grid.structured_tables().iter().any(|list| {
        list.data_rows() == (range.first_row..range.first_row + range.row_count)
            && list.column_range().contains(&range.first_column)
    });
    if whole {
        return set_values(tx, range, entries(range, text), &|| false);
    }
    for (row, value) in (range.first_row..).zip(entries(range, text)) {
        grid.set_value(row, range.first_column, value).unwrap();
    }
    tx.replace(range.table, Object::Table(grid))
}

fn step(doc: &Document, sheet: ObjectId, step: &str) -> Result<Snapshot> {
    let mut words = step.splitn(3, ' ');
    let (how, name) = (words.next().unwrap(), words.next().unwrap_or_default());
    let rest = words.next().unwrap_or_default();
    let start = doc.snapshot()?;
    let paste = |paste, skip_blanks| {
        let options = PasteOptions {
            paste,
            transpose: false,
            skip_blanks,
        };
        let (from, to) = (area(sheet, name), corner(area(sheet, rest)));
        paste_special(doc, &start, from, to, options, 100)
    };
    match how {
        "formulas" => return paste(Paste::Formulas, false),
        "skip" => return paste(Paste::FormulasAndNumberFormats, true),
        "copy" => {
            let copied = CopiedCells {
                source: &start,
                range: area(sheet, name),
                address: None,
                above: Arriving::default(),
            };
            let limits = PasteLimits {
                cells: 100,
                excel: false,
            };
            let pasted = paste_cells(doc, start.version(), copied, area(sheet, rest), limits)?;
            return Ok(pasted.snapshot);
        }
        "replace" => {
            // Excel searches the whole sheet when only one cell is selected.
            let name = if name.contains(':') { name } else { "D4:D9" };
            let (old, new) = rest.split_once(' ').unwrap();
            let query = Find {
                text: old.trim_start_matches('~'),
                case_sensitive: false,
                whole_cell: false,
                search_in: SearchIn::Formulas,
            };
            return Ok(replace_all(doc, &start, area(sheet, name), query, new, 100)?.0);
        }
        _ => {}
    }
    change(doc, |tx| match how {
        "put" => put(tx, area(sheet, name), rest),
        "=" if name.contains(',') => {
            // Areas that are entered together do not fill the column either.
            let mut cells = name.split(',');
            cells.try_for_each(|name| put(tx, area(sheet, name), rest))
        }
        "=" if !name.contains(':') => set_value(tx, corner(area(sheet, name)), entry(rest, 0)),
        "=" => {
            let range = area(sheet, name);
            set_values(tx, range, entries(range, rest), &|| false)
        }
        "each" => {
            let values: Vec<_> = rest.split(',').map(|text| entry(text, 0)).collect();
            set_values(tx, area(sheet, name), values, &|| false)
        }
        "clear" => clear_values(tx, area(sheet, name)),
        "hide" => configure(tx, sheet, |grid| {
            let row = name.parse::<u32>().unwrap() - 1;
            grid.rows.set_hidden(row..row + 1, true)
        }),
        "total" => {
            let id = tx.model().structured_table("List").unwrap().1.id;
            set_total(tx, sheet, id, 4, TableTotal::Function(TotalFunction::Sum))
        }
        "short" => {
            clear_values(tx, area(sheet, "D5:D9"))?;
            let mut grid = table(tx.model(), sheet)?.clone();
            let mut lists = grid.structured_tables().to_vec();
            lists[0].rows.end = 4;
            grid.set_filters(Vec::new()).unwrap();
            lists[0].filter = false;
            grid.set_structured_tables(lists).unwrap();
            tx.replace(sheet, Object::Table(grid))
        }
        "list" => ["F", "G", "H"].into_iter().try_for_each(|name| {
            let at = corner(area(sheet, &format!("{name}3")));
            set_value(tx, at, CellValue::Text(name.into()))
        }),
        "made" => create(tx, area(sheet, "F3:H9"), "Made").map(drop),
        "free" => {
            let range = area(sheet, name);
            configure(tx, sheet, |grid| {
                let rows = range.first_row..range.first_row + range.row_count;
                let columns = range.first_column..range.first_column + 1;
                grid.set_locked(rows, columns, false)
            })?;
            protect_sheet(tx, sheet, true)
        }
        "fill" => fill(tx, area(sheet, name), area(sheet, rest), 100),
        "move" => move_range(tx, area(sheet, name), corner(area(sheet, rest))),
        _ => panic!("{step}"),
    })
}

/// Column formulas name the table in the file, and Excel leaves the name out inside the table.
fn plain(text: &str) -> String {
    text.replace("List[[#This Row],[A]]", "[@A]")
        .replace("List[", "[")
}

fn shown(snapshot: &Snapshot, sheet: ObjectId, before: &str) -> (String, String) {
    let (name, column) = if before.starts_with("list") {
        ("Made", 7)
    } else {
        ("List", 3)
    };
    let grid = table(snapshot.model(), sheet).unwrap();
    let cells = (3..11).map(|row| match grid.value(row, column) {
        CellValue::Blank => String::new(),
        CellValue::Formula(text) | CellValue::Text(text) => plain(&text),
        CellValue::Number(number) => number.to_string(),
        other => panic!("{other:?}"),
    });
    let list = snapshot.model().structured_table(name).unwrap().1;
    let own = list.columns.last().unwrap().calculated.as_deref();
    let own = own.map_or("", |text| text.strip_prefix('=').unwrap());
    (cells.collect::<Vec<_>>().join(";"), plain(own))
}

#[test]
fn a_formula_fills_its_table_column_as_in_excel() -> Result {
    let (mut count, mut wrong) = (0, Vec::new());
    for line in COLUMNS.lines().filter(|line| !line.starts_with('#')) {
        let fields: Vec<_> = line.split('\t').collect();
        let [before, action, cells, formula] = fields.try_into().unwrap();
        let (doc, sheet) = book()?;
        for part in before.split(" | ").filter(|part| *part != "-") {
            step(&doc, sheet, part)?;
        }
        let start = doc.snapshot()?;
        count += 1;
        let result = match step(&doc, sheet, action) {
            Ok(next) => {
                let result = shown(&next, sheet, before);
                if table(next.model(), sheet)? != table(start.model(), sheet)? {
                    let undone = doc.undo(next.version())?;
                    let same = table(undone.model(), sheet)? == table(start.model(), sheet)?;
                    assert!(same, "{before}: {action}");
                }
                result
            }
            Err(_) => ("refused".into(), String::new()),
        };
        if result != (plain(cells), plain(formula)) {
            wrong.push(format!(
                "{before}: {action}\n  Excel {cells} {formula}\n  here  {result:?}"
            ));
        }
    }
    assert_eq!(count, 131);
    assert!(wrong.is_empty(), "{}\n{}", wrong.len(), wrong.join("\n"));
    Ok(())
}

/// The numbers of D4:D9 once `change` has put formulas there.
fn numbers(change: impl FnOnce(&Document, ObjectId) -> Result) -> Result<Vec<f64>> {
    let (doc, sheet) = book()?;
    let mut calculator = Calculator::default();
    step(&doc, sheet, "put D4:D9 =[@A]*7")?;
    let mut run = || {
        let context = Context {
            now: 45888.,
            seed: 7,
            cell_limit: 16384,
        };
        let version = doc.snapshot().unwrap().version();
        let report = calculator.calculate(&doc, version, Command::Edit, context);
        report.unwrap().snapshot
    };
    run();
    change(&doc, sheet)?;
    let ready = run();
    let results = (3..9).map(|row| {
        let at = CellAddress {
            table: sheet,
            row,
            column: 3,
        };
        match ready.confirmed_result(at) {
            Some(CalculatedValue::Number(number)) => *number,
            other => panic!("{other:?}"),
        }
    });
    Ok(results.collect())
}

#[test]
fn a_filled_column_reads_whole_columns_and_its_own_row() -> Result {
    for (text, expected) in [
        ("=[@A]*2", [82., 102., 122., 142., 162., 182.]),
        ("=SUM(List[A])", [396.; 6]),
        ("=SUM(List[A]*List[B])", [28282.; 6]),
        (
            "=SUM([@A]*List[B])",
            [16482., 20502., 24522., 28542., 32562., 36582.],
        ),
        (
            "=SUMIFS(List[B],List[A],\">\"&[@A])",
            [360., 308., 246., 174., 92., 0.],
        ),
        ("=[@A]-MAX(List[A])", [-50., -40., -30., -20., -10., 0.]),
    ] {
        let found = numbers(|doc, sheet| step(doc, sheet, &format!("= D5 {text}")).map(drop))?;
        assert_eq!(found, expected, "{text}");
    }
    Ok(())
}

/// A file without the mark of an array holds what Excel calculates in the old way: where a formula
/// needs one value, a column gives the one of the own row. The reader marks these places with a sign.
#[test]
fn a_plain_formula_of_a_file_takes_single_values_where_it_needs_one() -> Result {
    for (text, expected) in [
        ("=List[A]*2", [82., 102., 122., 142., 162., 182.]),
        (
            "=List[A]*List[B]",
            [1722., 2652., 3782., 5112., 6642., 8372.],
        ),
        ("=IF(List[A]>60,1,0)", [0., 0., 1., 1., 1., 1.]),
        ("=ROUND(List[A],-1)", [40., 50., 60., 70., 80., 90.]),
        (
            "=SUM(List[A]*List[B])",
            [1722., 2652., 3782., 5112., 6642., 8372.],
        ),
        ("=SUM(List[A])", [396.; 6]),
        (
            "=List[A]-SUM(List[A])",
            [-355., -345., -335., -325., -315., -305.],
        ),
        ("=COUNTIF(List[A],List[A])", [1.; 6]),
        ("=SUMPRODUCT(List[A]*List[B])", [28282.; 6]),
    ] {
        let found = numbers(|doc, sheet| {
            change(doc, |tx| {
                let mut grid = table(tx.model(), sheet)?.clone();
                let first = CellAddress {
                    table: sheet,
                    row: 3,
                    column: 3,
                };
                let formula = eoc_table::formula::parse(text).unwrap();
                let signed = formula.signed(tx.model(), first);
                let text = signed.unwrap_or_else(|| text.to_owned());
                for row in 3..9 {
                    let formula = CellValue::Formula(text.clone());
                    grid.set_value(row, 3, formula).unwrap();
                }
                let mut lists = grid.structured_tables().to_vec();
                lists[0].columns[3].calculated = Some(text);
                lists[0].columns[3].array = false;
                grid.set_structured_tables(lists).unwrap();
                tx.replace(sheet, Object::Table(grid))
            })
            .map(drop)
        })?;
        assert_eq!(found, expected, "{text}");
    }
    Ok(())
}
