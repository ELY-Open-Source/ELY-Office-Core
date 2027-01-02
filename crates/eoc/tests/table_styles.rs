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
/// Tables with styles of the workbook itself. See bench/office/excel_own_styles.ps1.
const OWN: &[u8] = include_bytes!("../../../tests/excel/look/own_styles.xlsx");
const SHOWN: &str = include_str!("../../../tests/excel/look/own_styles.tsv");
/// The same for pivot tables. See bench/office/excel_own_pivots.ps1.
const PIVOTS: &[u8] = include_bytes!("../../../tests/excel/look/own_pivots.xlsx");
const PIVOT_CELLS: &str = include_str!("../../../tests/excel/look/own_pivots.tsv");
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

#[test]
fn styles_of_the_workbook_look_as_in_excel_in_every_cell() -> Result<()> {
    shown_as_in_excel(OWN, SHOWN, 0)
}

#[test]
fn pivot_styles_of_the_workbook_look_as_in_excel_in_every_cell() -> Result<()> {
    shown_as_in_excel(PIVOTS, PIVOT_CELLS, 1)
}

/// The answers count the sheets after the first `before` ones.
fn shown_as_in_excel(book: &[u8], answers: &str, before: usize) -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(book)?;
    let state = session.document(file)?.snapshot()?;
    let saved = open(&session.encode(&state, SaveTarget::NewFile)?)?;
    for state in [&state, &saved] {
        let model = state.model();
        let (mut compared, mut wrong) = (0, Vec::new());
        for (number, &id) in model.order()[before..].iter().enumerate() {
            let table = workbook::table(model, id)?;
            let looks = model.table_looks(table);
            assert!(looks.unknown().is_empty());
            assert_eq!(looks.unknown_pivots(id).count(), 0);
            let start = format!("{}\t", number + 1);
            for answer in answers.lines().filter(|line| line.starts_with(&start)) {
                let fields: Vec<_> = answer.split('\t').collect();
                // Excel names colors from blue to red, and tints one step beside ours.
                let same = |excel: &str, own: Option<Rgb>| match (excel, own) {
                    ("-", own) => own.is_none(),
                    (excel, Some([r, g, b])) => {
                        let [_, blue, green, red] =
                            u32::from_str_radix(excel, 16).unwrap().to_be_bytes();
                        [(r, red), (g, green), (b, blue)]
                            .iter()
                            .all(|(a, b)| a.abs_diff(*b) <= 1)
                    }
                    _ => false,
                };
                let [row, column] = [1, 2].map(|i| fields[i].parse::<u32>().unwrap() - 1);
                let at = Some((row, column));
                let format = looks.format(row, column);
                let on = |index: usize| fields[index] != "0" && fields[index] != "-4142";
                let mut good = same(fields[3], looks.fill(row, column))
                    && same(fields[4], Some(format.color_rgb.unwrap_or_default()))
                    && format.bold.unwrap_or_default() == on(5)
                    && format.italic.unwrap_or_default() == on(6)
                    && format.underline.is_some() == on(7)
                    && format.strike.is_some() == on(8);
                let before = |step: [u32; 2]| {
                    Some((row.checked_sub(step[0])?, column.checked_sub(step[1])?))
                };
                let lines = [
                    looks.line(before([0, 1]), at, false),
                    looks.line(before([1, 0]), at, true),
                    looks.line(at, Some((row, column + 1)), false),
                    looks.line(at, Some((row + 1, column)), true),
                ];
                for (line, excel) in lines.iter().zip(&fields[9..]) {
                    let parts: Vec<_> = excel.split(':').collect();
                    good &= match (line, &parts[..]) {
                        (None, ["-"]) => true,
                        (Some(line), [style, weight, color]) => {
                            let (pixels, kind) = match (*style, *weight) {
                                ("-4119", _) => (3, LineStyle::Double),
                                (_, "2") => (1, LineStyle::Solid),
                                (_, "-4138") => (2, LineStyle::Solid),
                                _ => (3, LineStyle::Solid),
                            };
                            line.width_emu == pixels * EMU_PER_LOGICAL_PX as u32
                                && line.style == kind
                                && same(color, Some(line.rgb))
                        }
                        _ => false,
                    };
                }
                compared += 1;
                if !good {
                    wrong.push(format!("{answer}\n  {format:?} {lines:?}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{}\n{}",
            wrong.len(),
            wrong[..wrong.len().min(8)].join("\n")
        );
        assert_eq!(compared, answers.lines().count() - 1);
    }
    Ok(())
}
