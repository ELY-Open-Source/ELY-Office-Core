//! Formula results against answers frozen from Microsoft Excel by bench/office/excel_answers.py.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eoc::model::{CalculatedValue as Value, CellAddress, CellValue, Document, ObjectId, Snapshot};
use eoc::table::calculation::{Calculator, Command, Failure, Report};
use eoc::table::edit::set_value;
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::formula::{Notation, from_excel_formula};
use eoc::table::workbook::{add_sheet, new_workbook, rename_sheet, table};
use eoc::{SaveTarget, Session};
use eoc_io::DocumentApp;

const BLOCK: u32 = 8;
/// Excel answered on the last day of 2026, and some texts name a day of the current year.
const NOW: f64 = 46_387.75;
const EPOCH_1904: f64 = 1462.0;

/// Where EOC keeps its own answer. These cases stay in the counts as mismatches.
const DIFFERENT: [&str; 6] = [
    // Excel misses the 15th digit of a power. EOC shows the digits of exact arithmetic.
    "=-17.7943^2^-12&-2.5",
    "=-5.4&5.888565915*10^-11.9",
    "=2.5^12.3&1+-2.5",
    "=4.7&-1*10^-11.640386961",
    // Excel gives up, although a rate of -75.4 % brings the present value to zero.
    "=IRR({-673.6705,-301.8,115})",
    "=IRR({-673.6705,-301.8,115},0.1)",
];

/// Open differences, each with Excel's answer, ours and the reason. They count as mismatches.
const OPEN: &str = include_str!("../../../tests/functions/excel-differences.tsv");

/// A listed case is expected only while both sides still give the answers in the list.
fn listed(case: &Case<'_>, actual: &str) -> bool {
    let close = |expected: &str, found: &str| {
        let pairs = || expected.split(' ').zip(found.split(['\t', ' ']));
        expected.split(' ').count() == found.split(['\t', ' ']).count()
            && pairs().all(
                |(a, b)| match (a.strip_prefix("n:"), b.strip_prefix("n:")) {
                    (Some(a), Some(b)) => {
                        let (a, b): (f64, f64) = (a.parse().unwrap(), b.parse().unwrap());
                        (a == 0.0) == (b == 0.0) && (a - b).abs() <= a.abs() * 1e-9
                    }
                    _ => a == b,
                },
            )
    };
    OPEN.lines().skip(1).any(|line| {
        let [_, formula, excel, ours, _] = *line.split('\t').collect::<Vec<_>>() else {
            panic!("{line}");
        };
        formula == case.formula && excel == case.answer.join(" ") && close(ours, actual)
    })
}

struct Case<'a> {
    sheet: &'a str,
    row: u32,
    column: u32,
    function: &'a str,
    formula: &'a str,
    answer: Vec<&'a str>,
}

struct Book<'a> {
    name: &'a str,
    date1904: bool,
    inputs: Vec<(u32, u32, &'a str)>,
    cases: Vec<Case<'a>>,
}

#[derive(Default)]
struct Tally {
    total: usize,
    wrong: usize,
    unexpected: usize,
    /// The largest relative distance from Excel among the single results that agree.
    distance: f64,
}

fn position(reference: &str) -> (u32, u32) {
    let digits = reference.find(|c: char| c.is_ascii_digit()).unwrap();
    let column = reference[..digits]
        .bytes()
        .fold(0, |n, b| n * 26 + u32::from(b - b'A') + 1);
    (reference[digits..].parse::<u32>().unwrap() - 1, column - 1)
}

fn unescape(text: &str) -> String {
    let mut output = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        output.push(match c {
            '\\' => match chars.next().unwrap() {
                't' => '\t',
                'r' => '\r',
                'n' => '\n',
                other => other,
            },
            other => other,
        });
    }
    output
}

/// The cell of a case follows from its order: 20 single results or 16 blocks in a row.
fn place(sheet: &str, index: u32) -> (u32, u32) {
    if sheet == "S" {
        (index / 20, index % 20)
    } else {
        (index / 16 * BLOCK, index % 16 * BLOCK)
    }
}

fn read(source: &str) -> Book<'_> {
    let mut lines = source.lines().map(|line| line.split('\t'));
    let title: Vec<_> = lines.next().unwrap().collect();
    assert_eq!(title[0], "book");
    let mut book = Book {
        name: title[1],
        date1904: title[2] == "1904",
        inputs: Vec::new(),
        cases: Vec::new(),
    };
    let mut function = "";
    let mut used = BTreeMap::new();
    for mut fields in lines {
        match fields.next().unwrap() {
            "input" => {
                let (row, column) = position(fields.next().unwrap());
                book.inputs.push((row, column, fields.next().unwrap()));
            }
            "function" => function = fields.next().unwrap(),
            sheet => {
                let count = used.entry(sheet).or_default();
                let (row, column) = place(sheet, *count);
                *count += 1;
                book.cases.push(Case {
                    sheet,
                    row,
                    column,
                    function,
                    formula: fields.next().unwrap(),
                    answer: fields.collect(),
                });
            }
        }
    }
    book
}

fn input(field: &str) -> CellValue {
    let (kind, value) = field.split_at(2);
    match kind {
        "n:" => CellValue::Number(value.parse().unwrap()),
        "b:" => CellValue::Boolean(value == "TRUE"),
        "e:" => CellValue::Error(value.into()),
        "t:" => CellValue::Text(unescape(value)),
        "f:" => CellValue::Formula(value.into()),
        _ => panic!("{field}"),
    }
}

fn enter(book: &Book<'_>) -> Document {
    let doc = new_workbook().unwrap();
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        let data = tx.model().order()[0];
        rename_sheet(tx, data, "D")?;
        let sheets = [("S", add_sheet(tx, "S")?), ("A", add_sheet(tx, "A")?)];
        let mut settings = tx.model().calculation_settings();
        if book.date1904 {
            settings.date_system = eoc::model::DateSystem::Excel1904;
        }
        tx.set_calculation_settings(settings)?;
        let at = |table, row, column| CellAddress { table, row, column };
        for &(row, column, value) in &book.inputs {
            set_value(tx, at(data, row, column), input(value))?;
        }
        for case in &book.cases {
            let sheet = sheets.iter().find(|s| s.0 == case.sheet).unwrap().1;
            let value = CellValue::Formula(case.formula.into());
            set_value(tx, at(sheet, case.row, case.column), value)
                .unwrap_or_else(|e| panic!("{}: {e:?}", case.formula));
        }
        Ok(())
    })
    .unwrap();
    doc
}

fn show(value: &Value) -> String {
    match value {
        Value::Number(n) => format!("n:{n:?}"),
        Value::Boolean(b) => format!("b:{}", if *b { "TRUE" } else { "FALSE" }),
        Value::Error(e) => format!("e:{e}"),
        Value::Text(t) => format!("t:{}", t.escape_debug()),
        Value::Blank => "-".into(),
    }
}

/// PRD 7.2: zero, sign and overflow must agree before the tolerance applies.
fn agrees(expected: &str, actual: Option<&Value>) -> bool {
    let (kind, text) = expected.split_at(expected.len().min(2));
    match (kind, actual) {
        ("-", None) => true,
        ("n:", Some(&Value::Number(n))) => {
            let reference: f64 = text.parse().unwrap();
            (reference == 0.0) == (n == 0.0)
                && (reference == 0.0 || reference.is_sign_negative() == n.is_sign_negative())
                && (reference - n).abs() <= (reference.abs() * 1e-12).max(1e-12)
        }
        ("b:", Some(Value::Boolean(b))) => (text == "TRUE") == *b,
        ("e:", Some(Value::Error(e))) => &**e == text,
        // The answers were recorded as UTF-8, where half a character is U+FFFD.
        ("t:", Some(Value::Text(t))) => *unescape(text) == *eoc::model::halves::visible(t),
        _ => false,
    }
}

fn compare(snapshot: &Snapshot, sheet: ObjectId, case: &Case<'_>) -> Result<(), String> {
    let result = |row, column| {
        snapshot.confirmed_result(CellAddress {
            table: sheet,
            row: case.row + row,
            column: case.column + column,
        })
    };
    if case.sheet == "S" {
        let actual = result(0, 0);
        return match agrees(case.answer[0], actual) {
            true => Ok(()),
            false => Err(actual.map_or("-".into(), show)),
        };
    }
    let (rows, columns) = case.answer[0].split_once('x').unwrap();
    let (rows, columns): (u32, u32) = (rows.parse().unwrap(), columns.parse().unwrap());
    let same = (0..BLOCK).all(|r| {
        (0..BLOCK).all(|c| {
            let expected = if r < rows && c < columns {
                case.answer[(1 + r * columns + c) as usize]
            } else {
                "-"
            };
            agrees(expected, result(r, c))
        })
    });
    if same {
        return Ok(());
    }
    let filled = |r: &u32| (0..BLOCK).any(|c| result(*r, c).is_some());
    let used = |c: &u32| (0..BLOCK).any(|r| result(r, *c).is_some());
    let rows = (0..BLOCK).rev().find(filled).map_or(0, |r| r + 1);
    let columns = (0..BLOCK).rev().find(used).map_or(0, |c| c + 1);
    let mut text = format!("{rows}x{columns}");
    for r in 0..rows {
        for c in 0..columns {
            text.push('\t');
            text.push_str(&result(r, c).map_or("-".into(), show));
        }
    }
    Err(text)
}

fn calculate(doc: &Document, date1904: bool, region: Option<Locale>) -> Report {
    let context = Context {
        now: NOW - if date1904 { EPOCH_1904 } else { 0.0 },
        seed: 57,
        cell_limit: 4 * 1024 * 1024,
    };
    let version = doc.snapshot().unwrap().version();
    let mut calculator = Calculator::default();
    calculator.locale_override = region;
    calculator
        .calculate(doc, version, Command::Rebuild, context)
        .unwrap()
}

fn unread(book: &Book<'_>) -> usize {
    let mut count = 0;
    for case in &book.cases {
        if let Err(e) = eoc::table::formula::parse(case.formula) {
            println!("unread\t{}\t{}\t{:?}", book.name, case.formula, e);
            count += 1;
        }
    }
    count
}

fn check(
    book: &Book<'_>,
    doc: &Document,
    region: Option<Locale>,
    tally: &mut BTreeMap<String, Tally>,
) {
    let report = calculate(doc, book.date1904, region);
    let model = report.snapshot.model();
    let sheets: BTreeMap<_, _> = model
        .order()
        .iter()
        .map(|&id| (model.sheet(id).unwrap().name.as_str(), id))
        .collect();
    for case in &book.cases {
        let sheet = sheets[case.sheet];
        let count = tally.entry(case.function.to_owned()).or_default();
        count.total += 1;
        let at = CellAddress {
            table: sheet,
            row: case.row,
            column: case.column,
        };
        if let Err(actual) = compare(&report.snapshot, sheet, case) {
            let failed: Option<&Failure> = report.failures.get(&at);
            let actual = failed.map_or(actual, |f| format!("x:{f:?}"));
            count.wrong += 1;
            let known = DIFFERENT.contains(&case.formula) || listed(case, &actual);
            count.unexpected += usize::from(!known);
            println!(
                "miss\t{}\t{}\t{}\t{}\t=>\t{actual}",
                book.name,
                case.function,
                case.formula,
                case.answer.join("\t")
            );
        } else if let Some(&Value::Number(ours)) = report.snapshot.confirmed_result(at)
            && let Some(excel) = case.answer[0].strip_prefix("n:")
            && let Ok(excel) = excel.parse::<f64>()
            && excel != 0.0
        {
            count.distance = count.distance.max(((ours - excel) / excel).abs());
        }
    }
}

fn summary(tally: &BTreeMap<String, Tally>) -> usize {
    let total: usize = tally.values().map(|t| t.total).sum();
    let wrong: usize = tally.values().map(|t| t.wrong).sum();
    for (name, count) in tally {
        println!(
            "count\t{name}\t{}\t{}\t{:.1e}",
            count.total, count.wrong, count.distance
        );
    }
    println!("total\t{total}\t{wrong}");
    tally.values().map(|t| t.unexpected).sum()
}

fn answers(directory: &Path) -> Vec<PathBuf> {
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "tsv"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "{directory:?}");
    files
}

#[test]
fn formulas_typed_into_a_new_workbook_give_the_answers_of_excel() {
    let mut tally = BTreeMap::new();
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/excel");
    for path in answers(&directory) {
        let source = std::fs::read_to_string(path).unwrap();
        let book = read(&source);
        check(&book, &enter(&book), None, &mut tally);
    }
    assert!(tally.values().map(|t| t.total).sum::<usize>() >= 100_000);
    assert_eq!(summary(&tally), 0);
}

/// The groups that take numbers, and how each region writes the texts in them.
const NUMERIC: [&str; 7] = [
    "combinatorics",
    "distributions",
    "pairs",
    "regression",
    "rounding",
    "samples",
    "trigonometry",
];
const WRITTEN: [(&str, &str, &str); 9] = [
    ("2.50", "2,50", "2.50"),
    ("$5", "5 €", "¥5"),
    ("1,234", "1.234", "1,234"),
    ("1/2/2021", "2.1.2021", "2021年1月2日"),
    ("Jan 5, 2021", "5. Januar 2021", "2021年1月5日"),
    ("6:00 PM", "18:00", "下午 6:00"),
    ("2/29/1900", "29.2.1900", "1900年2月29日"),
    ("31/12/2020", "31.31.2020", "2020年31月31日"),
    ("1-Mar-21", "1.3.21", "2021/3/1"),
];

/// Answers from Excel with the texts of their cells and formulas written as in another region.
fn rewritten(source: &str, region: Locale) -> String {
    let german = region == Locale::DeDe;
    let mut output = String::new();
    for line in source.lines() {
        let mut line = line.to_owned();
        for &(english, de, zh) in &WRITTEN {
            let local = if german { de } else { zh };
            if line.starts_with("input\t") && line.ends_with(&format!("\tt:{english}")) {
                line.truncate(line.len() - english.len());
                line.push_str(local);
                break;
            }
            line = line.replace(&format!("\"{english}\""), &format!("\"{local}\""));
        }
        output.push_str(&line);
        output.push('\n');
    }
    output
}

/// Excel answered in English. The same numbers written in another region must give the same results.
#[test]
fn numeric_functions_read_texts_and_formulas_of_other_regions() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/excel");
    for region in [Locale::DeDe, Locale::ZhCn] {
        let notation = Notation::of(region);
        let mut tally = BTreeMap::new();
        for name in NUMERIC {
            let source =
                std::fs::read_to_string(directory.join(format!("{name}-1900.tsv"))).unwrap();
            let source = rewritten(&source, region);
            let book = read(&source);
            for case in &book.cases {
                let shown = notation.show(case.formula).unwrap();
                assert_eq!(notation.read(&shown).as_deref(), Ok(case.formula));
            }
            check(&book, &enter(&book), Some(region), &mut tally);
        }
        assert!(tally.values().map(|t| t.total).sum::<usize>() >= 30_000);
        assert_eq!(summary(&tally), 0, "{region:?}");
    }
}
#[test]
#[ignore = "needs every answer from bench/office/excel_answers.py in EOC_EXCEL_ANSWERS"]
fn workbooks_calculated_by_excel_give_the_same_answers() {
    let mut tally = BTreeMap::new();
    let directory = PathBuf::from(std::env::var_os("EOC_EXCEL_ANSWERS").unwrap());
    for path in answers(&directory) {
        let source = std::fs::read_to_string(&path).unwrap();
        let book = read(&source);
        assert_eq!(unread(&book), 0);
        let mut session = Session::default();
        let bytes = std::fs::read(path.with_extension("xlsx")).unwrap();
        let id = session.open_bytes(&bytes).unwrap();
        check(&book, session.document(id).unwrap(), None, &mut tally);
    }
    assert_eq!(summary(&tally), 0);
}

/// Lines of sheet, row, column and content, as excel_read.ps1 writes them.
fn lines(path: &Path) -> Vec<(String, u32, u32, String)> {
    let source = std::fs::read_to_string(path).unwrap();
    source
        .lines()
        .map(|line| {
            let fields: Vec<_> = line.splitn(4, '\t').collect();
            let place = |text: &str| text.parse::<u32>().unwrap() - 1;
            let (row, column) = (place(fields[1]), place(fields[2]));
            (fields[0].to_owned(), row, column, fields[3].to_owned())
        })
        .collect()
}

fn typed(
    values: &[(String, u32, u32, String)],
    formulas: &[(String, u32, u32, String)],
) -> Vec<u8> {
    let mut session = Session::default();
    let id = session.create(DocumentApp::Table.default_format()).unwrap();
    let doc = session.document(id).unwrap();
    doc.edit(doc.snapshot().unwrap().version(), |tx| {
        let first = tx.model().order()[0];
        rename_sheet(tx, first, "Sheet1")?;
        let data = add_sheet(tx, "D")?;
        let at = |sheet: &str, row, column| CellAddress {
            table: if sheet == "D" { data } else { first },
            row,
            column,
        };
        let entered = |line: &&(String, u32, u32, String)| line.0 == "D" || line.2 == 0;
        for (sheet, row, column, value) in values.iter().filter(entered) {
            set_value(tx, at(sheet, *row, *column), input(value))?;
        }
        for (sheet, row, column, formula) in formulas {
            let value = CellValue::Formula(unescape(formula));
            set_value(tx, at(sheet, *row, *column), value)?;
        }
        Ok(())
    })
    .unwrap();
    let report = calculate(doc, false, None);
    session
        .encode(&report.snapshot, SaveTarget::NewFile)
        .unwrap()
}

/// Functions EOC still leaves uncalculated.
const PENDING: [&str; 4] = [
    "FORECAST.ETS",
    "FORECAST.ETS.CONFINT",
    "FORECAST.ETS.SEASONALITY",
    "FORECAST.ETS.STAT",
];

/// Opens a workbook, compares formulas and results, and returns what EOC saves together with the number of differences.
fn examine(
    name: &str,
    bytes: &[u8],
    values: &[(String, u32, u32, String)],
    formulas: &[(String, u32, u32, String)],
) -> (Vec<u8>, usize) {
    let mut session = Session::default();
    let id = session.open_bytes(bytes).unwrap();
    let report = calculate(session.document(id).unwrap(), false, None);
    let model = report.snapshot.model();
    let find = |sheet: &str| {
        let named = |id: &&ObjectId| model.sheet(**id).unwrap().name == sheet;
        *model.order().iter().find(named).unwrap()
    };
    let mut wrong = 0;
    for (sheet, row, column, formula) in formulas {
        let found = table(model, find(sheet)).unwrap().formula(*row, *column);
        let shown = found.map(|source| from_excel_formula(source).unwrap());
        if shown.as_deref() != Some(&*unescape(formula)) {
            println!("formula\t{name}\t{row}\t{formula}\t=>\t{found:?}");
            wrong += 1;
        }
    }
    for (sheet, row, column, value) in values.iter().filter(|line| line.0 == "Sheet1") {
        let at = CellAddress {
            table: find(sheet),
            row: *row,
            column: *column,
        };
        let found = report.snapshot.confirmed_result(at);
        let entered = table(model, at.table).unwrap().value(*row, *column);
        let label = found.is_none()
            && matches!(value.get(..2), Some("t:" | "b:"))
            && entered == input(value);
        match report.failures.get(&at) {
            Some(Failure::Unsupported(function)) if PENDING.contains(&&**function) => {
                println!("pending\t{name}\t{function}");
            }
            None if label || agrees(value, found) => {}
            // Excel stores this error as another one with a mark.
            None if value == "e:#VALUE!" && found == Some(&Value::Error("#SPILL!".into())) => {}
            failed => {
                println!("value\t{name}\t{row}\t{column}\t{value}\t=>\t{found:?}\t{failed:?}");
                wrong += 1;
            }
        }
    }
    (
        session
            .encode(&report.snapshot, SaveTarget::NewFile)
            .unwrap(),
        wrong,
    )
}

#[test]
#[ignore = "needs workbooks written by Excel and read by bench/office/excel_read.ps1 in EOC_EXCEL_BOOKS"]
fn workbooks_written_by_excel_keep_their_functions_and_results() {
    let directory = PathBuf::from(std::env::var_os("EOC_EXCEL_BOOKS").unwrap());
    let mut wrong = 0;
    for path in answers(&directory) {
        let name = path.file_name().unwrap().to_str().unwrap();
        let Some(name) = name.strip_suffix(".after.tsv") else {
            continue;
        };
        let (values, formulas) = (
            lines(&path),
            lines(&directory.join(format!("{name}.formulas.tsv"))),
        );
        let source = std::fs::read(directory.join(format!("{name}.xlsx"))).unwrap();
        for (way, bytes) in [("opened", source), ("typed", typed(&values, &formulas))] {
            let (saved, first) = examine(&format!("{name} {way}"), &bytes, &values, &formulas);
            let (_, second) = examine(&format!("{name} {way} saved"), &saved, &values, &formulas);
            std::fs::write(directory.join(format!("{name}.{way}.xlsx")), saved).unwrap();
            println!("book\t{name}\t{way}\t{}\t{first}\t{second}", formulas.len());
            wrong += first + second;
        }
    }
    assert_eq!(wrong, 0);
}
