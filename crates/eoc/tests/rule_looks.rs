//! Cells under conditional formats look as in Excel 16.0.20625, which made the workbooks of
//! `bench/office/excel_rule_looks.ps1` and wrote down what each cell shows.
use std::collections::BTreeMap;

use eoc::model::{
    BorderLine, CellAddress, CellBorders, CellFill, CellRange, FillPattern, LineStyle, RuleLook,
    Snapshot, Strike, Underline,
};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::organize::{Arriving, CopiedCells, PasteLimits, paste_cells};
use eoc::table::rules::Evaluator;
use eoc::table::workbook;
use eoc::{SaveTarget, Session};
use eoc_export::sheet::SheetOutput;
use eoc_io::Result;

const LOOKS: &str = include_str!("../../eoc-table/tests/excel/rule_looks.tsv");
const BOOKS: [(&str, &[u8]); 4] = [
    (
        "office",
        include_bytes!("../../../tests/fixtures/rules/office.xlsx"),
    ),
    (
        "second",
        include_bytes!("../../../tests/fixtures/rules/second.xlsx"),
    ),
    (
        "copied",
        include_bytes!("../../../tests/fixtures/rules/copied.xlsx"),
    ),
    (
        "kept",
        include_bytes!("../../../tests/fixtures/rules/kept.xlsx"),
    ),
];
/// The day on which Excel looked at the rule for today.
const CONTEXT: Context = Context {
    now: 46_389.5,
    seed: 1,
    cell_limit: 10_000,
};
const ROWS: u32 = 6;
const COLUMNS: u32 = 26;

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

/// The fill in the words of the recorded answers, which are the constants of Excel.
fn fill(fill: Option<CellFill>) -> String {
    match fill {
        None => "-".to_owned(),
        Some(CellFill::Solid(rgb)) => hex(rgb),
        Some(CellFill::Pattern {
            pattern,
            ink,
            paper,
        }) => {
            let pattern = match pattern {
                FillPattern::LightGray => -4124,
                FillPattern::MediumGray => -4125,
                FillPattern::DarkGrid => 9,
                FillPattern::LightUp => 14,
                other => panic!("{other:?}"),
            };
            format!("pattern {pattern} {} {}", hex(ink), hex(paper))
        }
        Some(CellFill::Linear { angle, stops }) => {
            let stops = stops
                .iter()
                .map(|stop| format!(" {}={}", f64::from(stop.offset) / 1e5, hex(stop.rgb)));
            format!("gradient {}{}", angle / 60_000, stops.collect::<String>())
        }
        Some(other) => panic!("{other:?}"),
    }
}

fn line(line: Option<BorderLine>) -> String {
    const PIXEL: u32 = 9_525;
    let Some(line) = line else {
        return "-".to_owned();
    };
    let kind = match (line.style, line.width_emu / PIXEL) {
        (LineStyle::Solid, 1) => "1/2",
        (LineStyle::Solid, 3) => "1/4",
        (LineStyle::Dashed, 1) => "-4115/2",
        (LineStyle::Dotted, 1) => "-4118/2",
        other => panic!("{other:?}"),
    };
    format!("{kind}/{}", hex(line.rgb))
}

/// Fill, font, lines and text of every cell.
fn looks(state: &Snapshot) -> BTreeMap<String, [String; 4]> {
    let model = state.model();
    let sheet = model.order()[0];
    let table = workbook::table(model, sheet).unwrap();
    let output = SheetOutput::new(state, sheet, Locale::EnUs, &CONTEXT, 20, &mut || false);
    let output = output.unwrap();
    assert!(output.skipped_rules().is_empty());
    let mut found = BTreeMap::new();
    for cell in output.preview().iter().flat_map(|page| &page.cells) {
        let at = cell.address;
        if at.row >= ROWS || at.column >= COLUMNS {
            continue;
        }
        let own = table.grid().and_then(|grid| grid.look(at.row, at.column));
        let (own_fill, own_lines) = own
            .map(|look| (look.fill.clone(), look.borders))
            .unwrap_or((None, CellBorders::default()));
        let ruled = &cell.conditional;
        let shown = match &ruled.fill {
            Some(rule) => rule.over(own_fill.as_ref()),
            None => own_fill,
        };
        let mut format = model.cell_format(at).unwrap();
        format.overlay(&ruled.font);
        let mut font = hex(format.color_rgb.unwrap_or_default());
        for (set, mark) in [
            (format.bold == Some(true), " b"),
            (format.italic == Some(true), " i"),
            (format.underline == Some(Underline::Single), " u2"),
            (format.strike == Some(Strike::Single), " s"),
        ] {
            font.push_str(if set { mark } else { "" });
        }
        let lines = [
            ruled.borders.left.unwrap_or(own_lines.left),
            ruled.borders.top.unwrap_or(own_lines.top),
            ruled.borders.right.unwrap_or(own_lines.right),
            ruled.borders.bottom.unwrap_or(own_lines.bottom),
        ];
        let name = format!("{}{}", char::from(b'A' + at.column as u8), at.row + 1);
        let look = [
            fill(shown),
            font,
            lines.map(line).join(" "),
            cell.value.text.clone(),
        ];
        assert_eq!(found.insert(name, look), None);
    }
    found
}

/// What the rules alone add to every cell, by row and column.
fn ruled(state: &Snapshot) -> Vec<RuleLook> {
    let table = state.model().order()[0];
    let mut rules = Evaluator::new(state, &CONTEXT);
    let cells = (0..ROWS).flat_map(|row| (0..COLUMNS).map(move |column| (row, column)));
    cells
        .map(|(row, column)| {
            let at = CellAddress { table, row, column };
            rules.style(at).unwrap()
        })
        .collect()
}

/// What Excel showed for one of the workbooks.
fn recorded(book: &str) -> BTreeMap<String, [String; 4]> {
    let rows = LOOKS.lines().skip(1).map(|line| line.split('\t'));
    let rows = rows.map(|fields| fields.collect::<Vec<_>>());
    let rows = rows.filter(|fields| fields[0] == book);
    rows.map(|fields| {
        let look = [fields[2], fields[3], fields[4], fields[6]];
        (fields[1].to_owned(), look.map(str::to_owned))
    })
    .collect()
}

fn compare(name: &str, state: &Snapshot, book: &str) {
    let (found, expected) = (looks(state), recorded(book));
    assert_eq!(expected.len(), (ROWS * COLUMNS) as usize);
    let wrong: Vec<_> = expected
        .iter()
        .filter(|(at, look)| match found.get(*at) {
            Some(found) => found != *look,
            // A cell that shows nothing at all is not on the page.
            None => [&look[0], &look[2], &look[3]] != ["-", "- - - -", ""],
        })
        .map(|(at, look)| format!("{at} {:?} Excel {look:?}", found.get(at)))
        .collect();
    assert!(wrong.is_empty(), "{name}: {wrong:#?}");
}

#[test]
fn every_rule_looks_as_in_excel_before_and_after_saving() -> Result<()> {
    for (name, bytes) in BOOKS {
        let mut session = Session::default();
        let file = session.open_bytes(bytes)?;
        let state = session.document(file)?.snapshot()?;
        compare(name, &state, name);
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let (_, reopened) = eoc_io::Package::open(&saved)?;
        compare(name, &reopened.snapshot()?, name);
    }
    Ok(())
}

#[test]
fn rules_of_another_workbook_take_the_theme_of_the_target() -> Result<()> {
    let [(_, source), (_, target), ..] = BOOKS;
    let mut session = Session::default();
    let file = session.open_bytes(source)?;
    let source = session.document(file)?.snapshot()?;
    let range = |state: &Snapshot| CellRange {
        table: state.model().order()[0],
        first_row: 0,
        first_column: 0,
        row_count: ROWS,
        column_count: COLUMNS,
    };
    let copied = CopiedCells {
        source: &source,
        range: range(&source),
        address: None,
        above: Arriving::default(),
    };
    let limits = PasteLimits {
        cells: 1_000,
        excel: true,
    };
    let mut session = Session::default();
    let file = session.open_bytes(target)?;
    let doc = session.document(file)?;
    let before = doc.snapshot()?;
    let pasted = paste_cells(doc, before.version(), copied, range(&before), limits)?;
    assert_eq!(pasted.left_out, 0);
    // The rules show the same as in the copy that Excel made there.
    let mut session_of_excel = Session::default();
    let file = session_of_excel.open_bytes(BOOKS[2].1)?;
    let copy = session_of_excel.document(file)?.snapshot()?;
    let expected = ruled(&copy);
    assert_eq!(expected.len(), (ROWS * COLUMNS) as usize);
    assert_eq!(ruled(&pasted.snapshot), expected);
    let saved = session.encode(&pasted.snapshot, SaveTarget::NewFile)?;
    let (_, reopened) = eoc_io::Package::open(&saved)?;
    assert_eq!(ruled(&reopened.snapshot()?), expected);
    Ok(())
}
