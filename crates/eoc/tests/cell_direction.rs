//! Side and order of texts in both directions against the pages that Microsoft Excel 16.0.20625 prints.
use eoc::model::{CellDirection, CellReading, Document, Snapshot};
use eoc::table::grid::GridView;
use eoc::table::{edit, workbook};
use eoc::text::{Cluster, Fonts, TextStyle};
use eoc::{SaveTarget, Session, Source};
use eoc_io::{Conformance, DocumentApp, OdfVersion, Result};

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/direction.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/direction.tsv");
/// The same turned cells as Excel saves them in both formats.
const TURNED: [&[u8]; 2] = [
    include_bytes!("../../../tests/excel/look/turned.xlsx"),
    include_bytes!("../../../tests/excel/look/turned.ods"),
];
const LETTERS: &str = include_str!("../../../tests/excel/look/turned.tsv");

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

/// The signs of the clusters in the order in which they are shown. Equal ones stand once.
fn signs(text: &str, shown: &[&Cluster]) -> String {
    let parts = shown.iter().map(|cluster| &text[cluster.bytes.clone()]);
    let mut signs: Vec<_> = parts.flat_map(|part| part.chars().map(kind)).collect();
    signs.dedup();
    signs.into_iter().collect()
}

fn fonts() -> (Fonts, TextStyle) {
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
    (fonts, style)
}

#[test]
fn texts_of_both_directions_stand_and_run_as_in_excel() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let state = session.document(file)?.snapshot()?;
    let (mut fonts, style) = fonts();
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
            line.push_str(&signs(text, &shown));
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
fn orders(state: &Snapshot) -> Vec<Option<CellReading>> {
    let sheets = state.model().order()[..2].iter();
    let grids = sheets.map(|&id| workbook::table(state.model(), id).unwrap().grid().unwrap());
    grids
        .flat_map(|grid| (0..756).map(|row| grid.reading(row, 1)))
        .collect()
}

/// Changes the orders of two cells, and gives the state with the orders that it has to keep.
fn changed(doc: &Document, first: &Snapshot) -> Result<(Snapshot, Vec<Option<CellReading>>)> {
    use CellDirection::{LeftToRight, RightToLeft};
    let answers = ANSWERS.lines().skip(1);
    let excel = answers.map(|answer| match answer.split('\t').nth(4).unwrap() {
        "-5003" => Some(LeftToRight.into()),
        "-5004" => Some(RightToLeft.into()),
        _ => None,
    });
    let mut wanted: Vec<_> = excel.collect();
    assert_eq!(orders(first), wanted);
    assert_eq!((wanted[0], wanted[2]), (None, Some(LeftToRight.into())));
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
    (wanted[0], wanted[2]) = (Some(LeftToRight.into()), None);
    assert_eq!(orders(&state), wanted);
    Ok((state, wanted))
}

fn read(bytes: &[u8]) -> Result<Vec<Option<CellReading>>> {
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

/// What a cell states: its turn and its order as Excel names them.
type Turn = (i32, i32);

fn turns(state: &Snapshot) -> Vec<Turn> {
    let table = workbook::table(state.model(), state.model().order()[0]).unwrap();
    let grid = table.grid().unwrap();
    let cells = (0..36).flat_map(|row| (0..6).map(move |column| (row, column)));
    cells
        .map(|(row, column)| {
            let alignment = grid.look(row, column).map(|look| look.alignment);
            let alignment = alignment.unwrap_or_default();
            let turn = match grid.direction(row, column) {
                CellDirection::BottomToTop => 90,
                CellDirection::TopToBottom => -90,
                _ if alignment.stacked => -4166,
                _ => i32::from(alignment.rotation),
            };
            let order = match grid.reading(row, column).and_then(CellReading::leftward) {
                None => -5002,
                Some(false) => -5003,
                Some(true) => -5004,
            };
            (turn, order)
        })
        .collect()
}

fn turned(bytes: &[u8]) -> Result<Vec<Turn>> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(turns(&session.document(file)?.snapshot()?))
}

#[test]
fn turned_texts_keep_the_order_of_excel() -> Result<()> {
    let answers: Vec<Vec<_>> = LETTERS
        .lines()
        .skip(1)
        .map(|line| line.split('\t').collect())
        .collect();
    let number = |field: &str| field.parse::<i32>().unwrap();
    let wanted: Vec<_> = answers
        .iter()
        .map(|fields| (number(fields[3]), number(fields[4])))
        .collect();
    let (mut fonts, style) = fonts();
    let view = GridView::new(1_000, 10_000, 1., 1.).unwrap();
    for book in TURNED {
        let mut session = Session::default();
        let file = session.open_bytes(book)?;
        let state = session.document(file)?.snapshot()?;
        assert_eq!(turns(&state), wanted);
        let layout = view.layout(&state, state.model().order()[0]).unwrap();
        let mut compared = 0;
        for fields in answers.iter().filter(|fields| !fields[7].is_empty()) {
            let at = (number(fields[0]) as u32 - 1, number(fields[1]) as u32 - 1);
            let mut cells = layout.visible().iter();
            let found = cells.position(|cell| (cell.address.row, cell.address.column) == at);
            let placed = layout.placed_text(found.unwrap(), &mut fonts, &style);
            let text = placed.unwrap().unwrap().text;
            assert_eq!(text.layout.lines.len(), 1, "{fields:?}");
            let text_of = &text.value.text;
            let mut shown: Vec<_> = text.layout.lines[0]
                .clusters
                .iter()
                .filter(|cluster| !text_of[cluster.bytes.clone()].trim().is_empty())
                .collect();
            shown.sort_by_key(|cluster| cluster.start);
            assert_eq!(signs(text_of, &shown), fields[7], "{fields:?}");
            compared += 1;
        }
        assert_eq!(compared, 108);
    }
    Ok(())
}

#[test]
fn a_turn_and_a_reading_order_change_apart_and_are_saved_together() -> Result<()> {
    use CellDirection::{BottomToTop, TopToBottom};
    for book in TURNED {
        let mut session = Session::default();
        let file = session.open_bytes(book)?;
        let doc = session.document(file)?;
        let first = doc.snapshot()?;
        let id = first.model().order()[0];
        let state = doc.edit(first.version(), |tx| {
            edit::configure(tx, id, |grid| {
                // Another order, another turn, no order and no turn.
                let cells = [
                    (0, CellReading::new(Some(BottomToTop), Some(true))),
                    (2, CellReading::new(Some(TopToBottom), Some(false))),
                    (4, CellReading::new(Some(BottomToTop), None)),
                    (10, CellReading::new(None, Some(true))),
                    (30, CellReading::new(Some(TopToBottom), Some(true))),
                ];
                for (row, reading) in cells {
                    grid.set_direction(row..row + 1, 0..1, reading)?;
                }
                grid.set_bold(0..36, 0..6, true)
            })
        })?;
        let mut wanted = turns(&first);
        for (row, turn) in [
            (0, (90, -5004)),
            (2, (-90, -5003)),
            (4, (90, -5002)),
            (10, (0, -5004)),
            (30, (-90, -5004)),
        ] {
            wanted[row * 6] = turn;
        }
        assert_eq!(turns(&state), wanted);
        assert_eq!(
            turned(&session.encode(&state, SaveTarget::NewFile)?)?,
            wanted
        );
        let other = if book == TURNED[0] {
            DocumentApp::Table.odf(OdfVersion::V1_4)
        } else {
            DocumentApp::Table.ooxml(Conformance::Transitional)
        };
        for format in [DocumentApp::Table.odf(OdfVersion::V1_2), other] {
            let plan = session.plan_conversion(&state, format)?;
            assert_eq!(turned(&plan.encode_confirmed()?)?, wanted);
        }
    }
    Ok(())
}
