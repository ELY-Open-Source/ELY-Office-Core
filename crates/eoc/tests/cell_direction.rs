//! Side and order of texts in both directions against the pages that Microsoft Excel 16.0.20625 prints.
use eoc::model::{CellDirection, Document, Snapshot};
use eoc::table::grid::GridView;
use eoc::table::{edit, workbook};
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session, Source};
use eoc_io::{DocumentApp, OdfVersion, Result};

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/direction.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/direction.tsv");

/// Width of the view in pixels.
const WIDTH: u32 = 600;

/// The signs of bench/office/excel_direction.py.
fn kind(c: char) -> char {
    match c {
        '\u{590}'..='\u{8ff}' => 'A',
        c if c.is_alphabetic() => 'L',
        c if c.is_numeric() => '9',
        c => c,
    }
}

#[test]
fn texts_of_both_directions_stand_and_run_as_in_excel() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let state = session.document(file)?.snapshot()?;
    let mut fonts = Fonts::default();
    for data in [
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf").as_slice(),
        include_bytes!("../../../tests/fixtures/fonts/Arab/font.ttf"),
        include_bytes!("../../../tests/fixtures/fonts/Hebr/font.ttf"),
        include_bytes!("../../../tests/fixtures/fonts/Hans/font.ttf"),
    ] {
        fonts.add_embedded(data.into()).unwrap();
    }
    let style = TextStyle {
        families: ["EOC-Latn", "EOC-Arab", "EOC-Hebr", "EOC-Hans"]
            .map(Into::into)
            .to_vec(),
        ..TextStyle::default()
    };
    let view = GridView::new(WIDTH, 40_000, 1., 1.).unwrap();
    let layouts: Vec<_> = state.model().order()[..2]
        .iter()
        .map(|&id| view.layout(&state, id).unwrap())
        .collect();
    let (mut compared, mut wrong) = (0, Vec::new());
    for answer in ANSWERS.lines().skip(1) {
        let fields: Vec<_> = answer.split('\t').collect();
        let row = fields[1].parse::<u32>().unwrap() - 1;
        let layout = &layouts[fields[0].parse::<usize>().unwrap()];
        let found = layout
            .visible()
            .iter()
            .position(|cell| (cell.address.row, cell.address.column) == (row, 1));
        let placed = layout
            .placed_text(found.unwrap(), &mut fonts, &style)
            .unwrap()
            .unwrap();
        let text = &placed.text.value.text;
        let cell = layout.bounds(row, 1).unwrap().unwrap();
        let mut edges = [cell.left, cell.right].map(|edge| edge * placed.scale);
        // The view shows the sheet from right to left from its right edge on.
        if fields[0] == "1" {
            edges = [edges[1], edges[0]].map(|edge| f64::from(WIDTH) - edge);
        }
        let lines = placed.lines.iter().map(|&(index, at)| {
            let line = &placed.text.layout.lines[index];
            let mut shown: Vec<_> = line
                .clusters
                .iter()
                .filter(|cluster| !text[cluster.bytes.clone()].trim().is_empty())
                .collect();
            shown.sort_by_key(|cluster| cluster.start);
            let (first, last) = (shown[0], shown[shown.len() - 1]);
            let left = at.x + first.start as f64 * placed.scale - edges[0];
            let end = at.x + (last.start + last.advance) as f64 * placed.scale;
            let lean = left - (edges[1] - end);
            let mut line = String::from(match lean {
                lean if lean.abs() < 20. => 'C',
                lean if lean < 0. => 'L',
                _ => 'R',
            });
            let signs = shown.iter().flat_map(|cluster| {
                let part = text[cluster.bytes.clone()].chars();
                part.map(kind).collect::<Vec<_>>()
            });
            let mut before = None;
            for sign in signs {
                if before != Some(sign) {
                    line.push(sign);
                }
                before = Some(sign);
            }
            line
        });
        let own = lines.collect::<Vec<_>>().join(" ");
        compared += 1;
        if own != fields[6] {
            wrong.push(format!("{answer} | {own}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {compared}:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(compared, 1512);
    Ok(())
}

/// What column B states in both sheets.
fn orders(state: &Snapshot) -> Vec<Option<CellDirection>> {
    let sheets = state.model().order()[..2].iter();
    let grids = sheets.map(|&id| workbook::table(state.model(), id).unwrap().grid().unwrap());
    grids
        .flat_map(|grid| (0..756).map(|row| grid.stated_direction(row, 1)))
        .collect()
}

/// Changes the orders of two cells, and gives the state with the orders that it has to keep.
fn changed(doc: &Document, first: &Snapshot) -> Result<(Snapshot, Vec<Option<CellDirection>>)> {
    use CellDirection::{LeftToRight, RightToLeft};
    let answers = ANSWERS.lines().skip(1);
    let excel = answers.map(|answer| match answer.split('\t').nth(4).unwrap() {
        "-5003" => Some(LeftToRight),
        "-5004" => Some(RightToLeft),
        _ => None,
    });
    let mut wanted: Vec<_> = excel.collect();
    assert_eq!(orders(first), wanted);
    assert_eq!((wanted[0], wanted[2]), (None, Some(LeftToRight)));
    // Context becomes left to right in one cell, and the other way round in another. The new weight makes
    // every style of the column be written again.
    let id = first.model().order()[0];
    let state = doc.edit(first.version(), |tx| {
        edit::configure(tx, id, |grid| {
            grid.set_direction(0..1, 1..2, LeftToRight)?;
            grid.set_direction(2..3, 1..2, None)?;
            grid.set_bold(0..756, 1..2, true)
        })
    })?;
    (wanted[0], wanted[2]) = (Some(LeftToRight), None);
    assert_eq!(orders(&state), wanted);
    Ok((state, wanted))
}

fn read(bytes: &[u8]) -> Result<Vec<Option<CellDirection>>> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(orders(&session.document(file)?.snapshot()?))
}

#[test]
fn the_three_reading_orders_of_excel_stay_apart_when_cells_are_edited_and_saved() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let (state, wanted) = changed(doc, &first)?;
    let plan = session.plan_conversion(&state, DocumentApp::Table.odf(OdfVersion::V1_4))?;
    assert_eq!(read(&session.encode(&state, SaveTarget::NewFile)?)?, wanted);
    assert_eq!(read(&plan.encode_confirmed()?)?, wanted);
    let undone = session.document(file)?.undo(state.version())?;
    assert_eq!(orders(&undone), orders(&first));
    Ok(())
}

#[test]
fn the_reading_orders_are_saved_over_the_file_on_disk() -> Result<()> {
    let name = format!("eoc-reading-orders-{}.xlsx", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, BOOK).unwrap();
    let source = std::fs::File::open(&path).unwrap();
    let mut session = Session::default();
    let id = session.open(Source {
        file: &source,
        credential: None,
    })?;
    let doc = session.document(id)?;
    let (state, wanted) = changed(doc, &doc.snapshot()?)?;
    let saved = session.encode(&state, SaveTarget::Original)?;
    drop(session);
    drop(source);
    std::fs::write(&path, saved).unwrap();
    let found = read(&std::fs::read(&path).unwrap());
    std::fs::remove_file(&path).unwrap();
    assert_eq!(found?, wanted);
    Ok(())
}
