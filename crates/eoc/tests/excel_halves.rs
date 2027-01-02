//! Halves of an emoji in a workbook that counts UTF-16 units, saved by Excel 16.0.20625. bench/office/excel_halves.ps1 wrote it.
use std::io::{Cursor, Read};
use std::path::Path;

use eoc::export::sheet::{FormulaOutput, TextOptions, export_text};
use eoc::model::{
    CalculatedValue as Value, CellAddress, CellRange, CellValue, Clip, ClipContent, ObjectId,
    Snapshot, halves,
};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::{edit, eval::Context, grid::shown_text, workbook};
use eoc::{ConversionEffect, ConversionSubject, DocumentApp, OdfVersion, SaveTarget, Session};

const ANSWERS: &str = include_str!("../../../tests/functions/excel-halves.tsv");
const CONTEXT: Context = Context {
    now: 46_000.0,
    seed: 1,
    cell_limit: 65_536,
};
/// EOC counts the characters that a wildcard stands for, does not calculate ENCODEURL, and gives the question mark for
/// what the code page lacks. Excel's own answer to that CODE changes between runs.
const KNOWN: [&str; 4] = [
    r#"=COUNTIF(A1:A3,"a??b")"#,
    r#"=COUNTIF(A1:A3,"a?b")"#,
    "=ENCODEURL(MID(A1,2,1))",
    "=CODE(MID(A1,2,1))",
];

fn shown(value: &Value) -> String {
    match value {
        Value::Number(n) => format!("n:{n}"),
        Value::Boolean(b) => format!("b:{b}").to_uppercase().replace("B:", "b:"),
        Value::Error(code) if code == "#VALUE!" => "e:2015".into(),
        Value::Text(text) => {
            let units: Vec<_> = halves::units(text)
                .map(|unit| format!("{unit:04X}"))
                .collect();
            format!("t:{}", units.join(" "))
        }
        other => format!("{other:?}"),
    }
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn formulas() -> impl Iterator<Item = (u32, &'static str, &'static str)> {
    let rows = ANSWERS.lines().filter(|line| line.starts_with('='));
    rows.enumerate().map(|(row, line)| {
        let (formula, answer) = line.split_once('\t').unwrap();
        (row as u32, formula, answer)
    })
}

/// The typed halves, which are no formulas.
fn check_typed(snapshot: &Snapshot, sheet: ObjectId) {
    let table = workbook::table(snapshot.model(), sheet).unwrap();
    for (row, expected) in [(0, "t:D83D"), (1, "t:DE00")] {
        let CellValue::Text(text) = table.value(row, 3) else {
            panic!("{:?}", table.value(row, 3));
        };
        assert_eq!(shown(&Value::Text(text)), expected);
    }
}

fn open(session: &mut Session<'_>, file: &str) -> Snapshot {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/halves");
    let id = session
        .open_bytes(&std::fs::read(folder.join(file)).unwrap())
        .unwrap();
    session.document(id).unwrap().snapshot().unwrap()
}

fn is_clean(text: &str) -> bool {
    let reserved = |c: char| {
        let code = u32::from(c);
        (0xfdd0..=0xfdef).contains(&code) || code & 0xfffe == 0xfffe
    };
    !text.contains(reserved)
}

/// All XML of a package in one text.
fn parts(bytes: &[u8]) -> String {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut all = String::new();
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).unwrap();
        let mut data = Vec::new();
        file.read_to_end(&mut data).unwrap();
        if let Ok(text) = String::from_utf8(data) {
            all.push_str(&text);
        }
    }
    all
}

/// bench/office/excel_halves_out.ps1 shows what Excel writes: U+FFFD in CSV and PDF, nothing in ODS, and its own escape in
/// XLSX. The character U+10F000 stands for those that one could take for a half.
#[test]
fn a_half_leaves_the_workbook_only_as_excel_writes_it_and_real_characters_stay() {
    let mut session = Session::default();
    let opened = open(&mut session, "halves.xlsx");
    let sheet = opened.model().order()[0];
    let id = opened.version().document;
    let document = session.document(id).unwrap();
    let edited = document
        .edit(opened.version(), |tx| {
            for (row, text) in [(9, "r\u{10f000}s"), (10, "\u{10f7ff}"), (11, "\u{fdfd}，")] {
                edit::set_value(tx, at(sheet, row, 0), CellValue::Text(text.into()))?;
            }
            // A text file needs every result, and this function has none yet.
            let uncalculated = formulas().find(|(_, formula, _)| formula.starts_with("=ENCODEURL"));
            edit::set_value(tx, at(sheet, uncalculated.unwrap().0, 1), CellValue::Blank)?;
            let formulas = [
                "=LEN(A10)",
                "=MID(A10,2,1)",
                "=CONCAT(MID(A10,SEQUENCE(4),1))=A10",
                "=UNICHAR(1110016)&MID(A10,3,1)",
                "=UNICODE(A11)",
            ];
            for (row, formula) in (9..).zip(formulas) {
                edit::set_value(tx, at(sheet, row, 5), CellValue::Formula(formula.into()))?;
            }
            Ok(())
        })
        .unwrap();
    let state = Calculator::default()
        .calculate(document, edited.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let results: Vec<_> = (9..14)
        .map(|row| shown(state.confirmed_result(at(sheet, row, 5)).unwrap()))
        .collect();
    assert_eq!(
        results,
        ["n:4", "t:DBFC", "b:TRUE", "t:DBFC DC00 DC00", "n:1112063"]
    );

    let screen = |row, column| shown_text(&state, at(sheet, row, column)).unwrap();
    assert_eq!(screen(3, 0), "\u{fffd}");
    assert_eq!(screen(5, 1), "\u{fffd}\u{fffd}");
    assert_eq!(screen(12, 5), "\u{10f000}\u{fffd}");
    assert_eq!(screen(9, 0), "r\u{10f000}s");

    for mode in [FormulaOutput::Values, FormulaOutput::Formatted] {
        let options = TextOptions::new(eoc::delimited::Dialect::CSV, mode);
        let csv = export_text(&state, sheet, &options, 1 << 20, &mut || false).unwrap();
        let csv = String::from_utf8(csv.bytes).unwrap();
        assert!(is_clean(&csv) && csv.contains("\n\u{fffd},"), "{csv}");
        for real in ["r\u{10f000}s", "\u{10f7ff}", "\u{fdfd}，"] {
            assert!(csv.contains(real), "{real}");
        }
    }

    let range = CellRange {
        table: sheet,
        first_row: 3,
        first_column: 0,
        row_count: 9,
        column_count: 1,
    };
    let clip = Clip::new(state.clone(), ClipContent::Cells(range)).unwrap();
    let plain = session.clip_text(&clip).unwrap();
    let html = eoc::clipboard::write_html(&clip).unwrap().text;
    for text in [&plain, &html] {
        assert!(is_clean(text) && text.contains("\u{fffd}"), "{text}");
        assert!(text.contains("r\u{10f000}s"), "{text}");
    }
    let rtf = String::from_utf8(eoc::clipboard::write_rtf(&clip).unwrap().bytes).unwrap();
    assert!(rtf.contains("\\u-3") && !rtf.contains("\\u-560"), "{rtf}");

    let saved = session.encode(&state, SaveTarget::NewFile).unwrap();
    let text = parts(&saved);
    assert!(is_clean(&text) && !text.contains('\u{fffd}'));
    assert!(text.contains("_xD83D_") && text.contains("r\u{10f000}s"));

    // Some of Excel's formulas have no form in ODS, so only the first ones stay.
    let few = document
        .edit(state.version(), |tx| {
            for (row, _, _) in formulas().filter(|(row, _, _)| *row > 5) {
                edit::set_value(tx, at(sheet, row, 1), CellValue::Blank)?;
            }
            // The one with an array.
            edit::set_value(tx, at(sheet, 11, 5), CellValue::Blank)
        })
        .unwrap();
    let state = Calculator::default()
        .calculate(document, few.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let target = DocumentApp::Table.odf(OdfVersion::V1_4);
    let plan = session.plan_conversion(&state, target).unwrap();
    let lost = |at: CellAddress| {
        plan.differences().iter().any(|change| {
            change.subject == ConversionSubject::HalfCharacter(at)
                && change.effect == ConversionEffect::Discard
        })
    };
    assert!(lost(at(sheet, 3, 0)) && lost(at(sheet, 0, 3)) && lost(at(sheet, 5, 1)));
    assert!(!lost(at(sheet, 0, 0)) && !lost(at(sheet, 9, 0)) && !lost(at(sheet, 10, 0)));
    let text = parts(&plan.encode_confirmed().unwrap());
    assert!(is_clean(&text) && !text.contains('\u{fffd}'));
    assert!(text.contains("r\u{10f000}s") && text.contains("\u{fdfd}，"));
}

#[test]
fn halves_of_an_emoji_are_read_calculated_and_saved_like_excel_does() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/halves");
    let data = std::fs::read(folder.join("halves.xlsx")).unwrap();
    let mut session = Session::default();
    let id = session.open_bytes(&data).unwrap();
    let document = session.document(id).unwrap();
    let opened = document.snapshot().unwrap();
    let sheet = opened.model().order()[0];
    check_typed(&opened, sheet);
    for (row, formula, answer) in formulas() {
        let cached = opened.model().formula_cache(at(sheet, row, 1)).unwrap();
        assert_eq!(shown(cached), answer, "stored: {formula}");
    }
    let calculated = Calculator::default()
        .calculate(document, opened.version(), Command::Rebuild, CONTEXT)
        .unwrap()
        .snapshot;
    let mut wrong = Vec::new();
    for (row, formula, answer) in formulas() {
        let found = calculated.confirmed_result(at(sheet, row, 1)).map(shown);
        let agrees = found.as_deref() == Some(answer);
        if agrees == KNOWN.contains(&formula) {
            wrong.push(format!("{formula}\t{found:?}\t{answer}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    let saved = session.encode(&calculated, SaveTarget::NewFile).unwrap();
    let mut again = Session::default();
    let id = again.open_bytes(&saved).unwrap();
    let reopened = again.document(id).unwrap().snapshot().unwrap();
    let sheet = reopened.model().order()[0];
    check_typed(&reopened, sheet);
    for (row, formula, answer) in formulas().filter(|(_, formula, _)| !KNOWN.contains(formula)) {
        let cached = reopened.model().formula_cache(at(sheet, row, 1)).unwrap();
        assert_eq!(shown(cached), answer, "saved: {formula}");
    }
}
