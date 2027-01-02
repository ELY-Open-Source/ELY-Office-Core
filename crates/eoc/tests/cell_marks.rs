//! Data bars and icons in cells, against what Microsoft Excel prints for the same workbooks.
use std::collections::BTreeSet;

use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{CellAddress, IconSet, ObjectId, Snapshot};
use eoc::render::DeviceRect;
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::GridView;
use eoc::table::rules::{Evaluator, icon};
use eoc::table::workbook;
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::Result;

const BARS: &[u8] = include_bytes!("../../../tests/excel/look/bars.xlsx");
const PRINTED: &str = include_str!("../../../tests/excel/look/bars.tsv");
const ICONS: &[u8] = include_bytes!("../../../tests/excel/look/icons.xlsx");
const CONTEXT: Context = Context {
    now: 46_388.,
    seed: 1,
    cell_limit: 4096,
};

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn sheet(state: &Snapshot, name: &str) -> ObjectId {
    let model = state.model();
    let mut sheets = model.order().iter().copied();
    sheets
        .find(|&id| model.sheet(id).unwrap().name == name)
        .unwrap()
}

fn cell(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

/// The ends of every bar and its axis, as shares of the cell.
fn check_bars(state: &Snapshot) {
    let id = sheet(state, "bars");
    let mut evaluator = Evaluator::new(state, &CONTEXT);
    let mut compared = 0;
    for line in PRINTED.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let [column, row] = [0, 3].map(|i: usize| fields[i].parse::<u32>().unwrap() - 1);
        let [left, right, axis] = [4, 5, 6].map(|i: usize| fields[i].parse::<f64>().ok());
        let (_, mark) = evaluator.cell(cell(id, row, column)).unwrap();
        assert_eq!(mark.hides_value, fields[1] == "only", "{line}");
        let found = mark.bar.as_ref().map(|bar| {
            let [from, to] = bar.ends;
            [from.min(to), from.max(to)]
        });
        // A line of the axis and the rounding of pictures make up the difference.
        let near = |a: f64, b: Option<f64>| b.is_some_and(|b| (a - b).abs() < 0.025);
        match found {
            Some([low, high]) if high - low > 0.03 => {
                assert!(near(low, left) && near(high, right), "{line} {low} {high}");
            }
            // Beside an axis such a short bar may still be left.
            short => assert!(left.is_none() || short.is_some(), "{line}"),
        }
        let found = mark.bar.and_then(|bar| bar.axis);
        assert_eq!(found.is_some(), axis.is_some(), "{line}");
        if let Some((at, _)) = found {
            assert!(near(at, axis), "{line} {at}");
        }
        compared += 1;
    }
    assert_eq!(compared, 300);
    assert_eq!(evaluator.skipped().count(), 0);
}

#[test]
fn every_bar_is_as_long_as_excel_prints_it_and_stays_in_a_saved_file() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BARS)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    check_bars(&state);
    let id = sheet(&state, "sizes");
    let edited = doc.edit(state.version(), |tx| {
        let value = eoc::model::CellValue::Number(0.5);
        eoc::table::edit::set_value(tx, cell(id, 1, 1), value)
    })?;
    let saved = open(&session.encode(&edited, SaveTarget::NewFile)?)?;
    check_bars(&saved);
    Ok(())
}

#[test]
fn every_icon_set_gives_each_step_its_icon() -> Result<()> {
    let state = open(ICONS)?;
    let id = sheet(&state, "size 11");
    let mut evaluator = Evaluator::new(&state, &CONTEXT);
    let mut shown = BTreeSet::new();
    // The sets stand in the order of XlIconSet, each with the values one to its number of icons.
    for column in 0..20 {
        let table = workbook::table(state.model(), id)?;
        let steps = (0..5).filter(|&row| table.cell(row, column).is_some());
        for row in steps {
            let (_, mark) = evaluator.cell(cell(id, row, column)).unwrap();
            let (set, step) = mark.icon.unwrap();
            assert_eq!(u32::from(step), row, "{set:?}");
            let pieces = icon(set, step);
            let inside = |v: f64| (-0.5..=24.5).contains(&v);
            assert!(
                pieces.iter().all(|(corners, _)| corners.len() > 2
                    && corners.iter().flatten().all(|&v| inside(v))),
                "{set:?} {step} {pieces:?}"
            );
            let (_, name) = IconSet::NAMES
                .iter()
                .find(|(known, _)| *known == set)
                .unwrap();
            shown.insert((*name, step));
        }
    }
    assert_eq!(shown.len(), 75, "{shown:?}");
    assert_eq!(evaluator.skipped().count(), 0);
    Ok(())
}

#[test]
fn bars_and_icons_are_painted_on_screen_and_on_paper() -> Result<()> {
    let state = open(BARS)?;
    let id = sheet(&state, "bars");
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 600,
        height: 220,
    };
    let mut view = GridView::new(area.width, area.height, 1., 1.).unwrap();
    view.calculation = CONTEXT;
    let layout = view.layout(&state, id).unwrap();
    assert!(layout.skipped_rules().is_empty());
    let tile = layout.paint(&mut fonts, &style, area, 1 << 24).unwrap();
    assert!(tile.undrawn().is_empty());
    let pixels = tile.pixels().as_chunks::<4>().0;
    // The fifth column has red bars before the axis and blue ones behind it.
    let pixel = |row: u32, share: f64| {
        let bounds = layout.bounds(row, 4).unwrap().unwrap();
        let place = |from: f64, to: f64, share: f64| ((from + (to - from) * share) / 9525.) as u32;
        let x = place(bounds.left, bounds.right, share);
        let y = place(bounds.top, bounds.bottom, 0.3);
        let [r, g, b, _] = pixels[(y * area.width + x) as usize];
        [r, g, b]
    };
    assert_eq!(pixel(0, 0.2), [255, 0, 0]);
    assert_eq!(pixel(0, 0.6), [255, 255, 255]);
    assert_eq!(pixel(9, 0.2), [255, 255, 255]);
    assert_eq!(pixel(9, 0.6), [0x63, 0x8e, 0xc6]);

    let id = sheet(&state, "icons");
    let output = [SheetOutput::new(&state, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let options = SheetOptions {
        style,
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    // The settings of a printer that Excel stored beside the sheet are not missing on the page.
    assert_eq!(pages.omissions(), []);
    let page = &pages.pages()[0];
    assert!(!page.cells.shapes.is_empty());
    // Rows from the 42nd on show only their icon, all others their number too.
    let texts = pages.pages().iter().flat_map(|page| &page.texts);
    assert_eq!(texts.map(|text| text.address.row).max(), Some(40));
    let pdf = pages.pdf(&mut || false).unwrap();
    assert!(pdf.starts_with(b"%PDF"));
    Ok(())
}
