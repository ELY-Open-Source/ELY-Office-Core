//! Looks that tables take from built-in styles, against what Microsoft Excel shows for each cell.
use std::collections::BTreeMap;

use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{
    BorderLine, CellAddress, CellBorders, CellFill, EMU_PER_LOGICAL_PX, LineStyle, Location,
    ObjectId, Snapshot, Table,
};
use eoc::render::{CellScene, DeviceRect, LineRun};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::GridView;
use eoc::table::{edit, print, workbook};
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::Result;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/tables.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/tables.tsv");
const BAND: [u8; 3] = [0xc0, 0xe6, 0xf5];

type Rgb = [u8; 3];
type Cell = (u32, u32);

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn sheet<'a>(state: &'a Snapshot, name: &str) -> (ObjectId, &'a Table) {
    let model = state.model();
    let mut sheets = model.order().iter().copied();
    sheets
        .find_map(|id| {
            let table = workbook::table(model, id).ok()?;
            (model.sheet(id)?.name == name).then_some((id, table))
        })
        .unwrap()
}

fn fonts() -> (Fonts, TextStyle) {
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    (fonts, style)
}

fn hex([r, g, b]: Rgb) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

fn solid(fill: &CellFill) -> Rgb {
    match fill {
        CellFill::Solid(rgb) => *rgb,
        other => panic!("{other:?}"),
    }
}

/// Written as the frozen answers have it: line style, weight and color.
fn drawn(line: Option<BorderLine>) -> String {
    let Some(line) = line else { return "-".into() };
    let kind = match (line.style, line.width_emu / EMU_PER_LOGICAL_PX as u32) {
        (LineStyle::Solid, 1) => "1:2",
        (LineStyle::Solid, 2) => "1:-4138",
        (LineStyle::Solid, 3) => "1:4",
        (LineStyle::Double, 3) => "-4119:4",
        other => panic!("{other:?}"),
    };
    format!("{kind}:{}", hex(line.rgb))
}

/// Sheet, row, column and the shown properties of every frozen cell.
fn answers() -> impl Iterator<Item = (&'static str, Cell, [&'static str; 4])> {
    ANSWERS.lines().skip(1).map(|line| {
        let fields: Vec<_> = line.split('\t').collect();
        let at = |i: usize| fields[i].parse::<u32>().unwrap() - 1;
        let fill = fields[3].strip_prefix("fill=").unwrap();
        let font = fields[4].strip_prefix("font=").unwrap();
        let (bold, color) = font.split_once(':').unwrap();
        (fields[0], (at(1), at(2)), [fill, bold, color, fields[5]])
    })
}

#[test]
fn every_cell_of_nineteen_tables_looks_as_in_excel() -> Result<()> {
    let state = open(BOOK)?;
    let mut compared = 0;
    for (name, (row, column), [fill, bold, color, edges]) in answers() {
        let (id, table) = sheet(&state, name);
        let looks = state.model().table_looks(table);
        assert!(looks.unknown().is_empty());
        let own = |(row, column)| table.grid().unwrap().look(row, column);
        let shown = own((row, column))
            .and_then(|look| look.fill.as_ref().map(solid))
            .or_else(|| looks.fill(row, column));
        let place = format!("{name} {row} {column}");
        assert_eq!(shown.map_or("-".into(), hex), fill, "{place}");
        let format = state.model().cell_format(CellAddress {
            table: id,
            row,
            column,
        })?;
        let weight = if format.bold == Some(true) {
            "True"
        } else {
            "False"
        };
        assert_eq!(weight, bold, "{place}");
        assert_eq!(hex(format.color_rgb.unwrap_or_default()), color, "{place}");
        let borders = |at: Option<Cell>| -> CellBorders {
            at.and_then(own)
                .map(|look| look.borders)
                .unwrap_or_default()
        };
        let here = Some((row, column));
        let left = column.checked_sub(1).map(|column| (row, column));
        let above = row.checked_sub(1).map(|row| (row, column));
        let (right, below) = (Some((row, column + 1)), Some((row + 1, column)));
        let upright = |a, b| {
            BorderLine::resolve(borders(a).right, borders(b).left)
                .or_else(|| looks.line(a, b, false))
        };
        let level = |a, b| {
            BorderLine::resolve(borders(a).bottom, borders(b).top)
                .or_else(|| looks.line(a, b, true))
        };
        let lines = [
            upright(left, here),
            level(above, here),
            level(here, below),
            upright(here, right),
        ];
        assert_eq!(lines.map(drawn).join(" "), edges, "{place}");
        compared += 1;
    }
    assert_eq!(compared, 19 * 54, "every frozen cell");
    Ok(())
}

fn fills(scene: &CellScene) -> BTreeMap<[i64; 2], Rgb> {
    let areas = scene.areas.iter();
    areas
        .map(|area| {
            let corner = [area.frame.top, area.frame.left].map(|v| v.round() as i64);
            (corner, solid(&area.fill))
        })
        .collect()
}

#[test]
fn screen_and_paper_draw_the_table_style() -> Result<()> {
    let state = open(BOOK)?;
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 600,
        height: 300,
    };
    let view = GridView::new(area.width, area.height, 1., 1.).unwrap();
    let (mut fonts, style) = fonts();
    let names: std::collections::BTreeSet<_> = answers().map(|answer| answer.0).collect();
    for name in names {
        let (id, _) = sheet(&state, name);
        let layout = view.layout(&state, id).unwrap();
        let tile = layout.paint(&mut fonts, &style, area, 1 << 24).unwrap();
        assert!(tile.undrawn().is_empty());
        let pixels = tile.pixels().as_chunks::<4>().0;
        let pixel = |x: u32, y: u32| {
            let [r, g, b, _] = pixels[(y * area.width + x) as usize];
            hex([r, g, b])
        };
        let plan = print::paginate(&state, id, 4).unwrap();
        let scene = plan
            .scene(&state, 0, &Default::default(), |_, _| None)
            .unwrap();
        let mut painted = Vec::new();
        for (_, (row, column), [fill, _, _, edges]) in answers().filter(|a| a.0 == name) {
            let bounds = layout.bounds(row, column).unwrap().unwrap();
            let [left, top, bottom] = [bounds.left, bounds.top, bounds.bottom]
                .map(|emu| (emu / EMU_PER_LOGICAL_PX as f64).round() as u32);
            let place = format!("{name} {row} {column}");
            // Near the corner no text and no line of the neighbors covers the fill.
            let expected = if fill == "-" { "FFFFFF" } else { fill };
            assert_eq!(pixel(left + 3, top + 3), expected, "{place}");
            if fill != "-" {
                painted.push(fill.to_owned());
            }
            let edge = edges.split(' ').next().unwrap();
            if let Some(rgb) = edge.strip_prefix("1:2:") {
                let y = (top + bottom) / 2;
                let near = [left - 1, left].map(|x| pixel(x, y));
                assert!(near.contains(&rgb.to_owned()), "{place} {near:?}");
            }
        }
        painted.sort();
        let mut printed: Vec<_> = fills(&scene).into_values().map(hex).collect();
        printed.sort();
        assert_eq!(printed, painted, "{name}");
        let header = scene
            .lines
            .iter()
            .any(|line| line.run == LineRun::Horizontal);
        assert!(header, "{name} has lines between rows");
    }
    Ok(())
}

/// Excel's answers to hidden, filtered and hidden column cases, from a table of eight rows.
#[test]
fn bands_count_only_the_shown_rows_and_columns() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let bands = |state: &Snapshot, name: &str, cells: &[Cell]| -> Vec<bool> {
        let (_, table) = sheet(state, name);
        let looks = state.model().table_looks(table);
        let fill = |&(row, column): &Cell| looks.fill(row, column) == Some(BAND);
        cells.iter().map(fill).collect()
    };
    let rows: Vec<Cell> = (2..7).map(|row| (row, 1)).collect();
    let before = [true, false, true, false, true];
    assert_eq!(bands(&first, "medium2", &rows), before);
    let id = sheet(&first, "medium2").0;
    let hidden = doc.edit(first.version(), |tx| {
        edit::configure(tx, id, |grid| grid.rows.set_hidden(3..4, true))
    })?;
    // The hidden fourth row takes no part, so the fifth has the second look.
    assert_eq!(
        bands(&hidden, "medium2", &[(2, 1), (4, 1), (5, 1), (6, 1)]),
        [true, false, true, false]
    );
    let columns = [(2, 1), (2, 2), (2, 3), (2, 4)];
    let name = "medium2-columns";
    assert_eq!(bands(&hidden, name, &columns), [true, false, true, false]);
    let id = sheet(&hidden, name).0;
    let narrow = doc.edit(hidden.version(), |tx| {
        edit::configure(tx, id, |grid| grid.columns.set_hidden(2..3, true))
    })?;
    assert_eq!(
        bands(&narrow, name, &[columns[0], columns[2], columns[3]]),
        [true, false, true]
    );
    let undone = doc.undo(narrow.version())?;
    assert_eq!(bands(&undone, name, &columns), [true, false, true, false]);
    Ok(())
}

#[test]
fn a_saved_table_keeps_its_look_and_an_unknown_style_is_named() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let first = doc.snapshot()?;
    let (id, table) = sheet(&first, "medium2");
    let range = table.structured_tables()[0].range(id);
    let mut tables = table.structured_tables().to_vec();
    let saved = open(&session.encode(&first, SaveTarget::NewFile)?)?;
    assert_eq!(saved.model().sheet_palette(), first.model().sheet_palette());
    let (_, again) = sheet(&saved, "medium2");
    assert_eq!(again.structured_tables(), table.structured_tables());

    tables[0].appearance.as_mut().unwrap().name = Some("Our own style".into());
    let next = doc.edit(first.version(), |tx| {
        let mut grid = workbook::table(tx.model(), id)?.clone();
        grid.set_structured_tables(tables).unwrap();
        tx.replace(id, eoc::model::Object::Table(grid))
    })?;
    let lost = [Location::Cells(range)];
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 400,
        height: 200,
    };
    let view = GridView::new(area.width, area.height, 1., 1.).unwrap();
    let layout = view.layout(&next, id).unwrap();
    let (mut fonts, style) = fonts();
    let tile = layout.paint(&mut fonts, &style, area, 1 << 24).unwrap();
    assert_eq!(tile.undrawn(), lost);
    let context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 64,
    };
    let output = [SheetOutput::new(&next, id, Locale::EnUs, &context, 8, &mut || false).unwrap()];
    let options = SheetOptions {
        style,
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert_eq!(pages.omissions(), lost);
    Ok(())
}
