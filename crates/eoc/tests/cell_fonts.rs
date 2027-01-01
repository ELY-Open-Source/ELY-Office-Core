//! Fonts of worksheet cells and of single characters, against the frozen answers of Microsoft Excel.
use std::io::{Cursor, Read};
use std::num::NonZeroU32;

use eoc::model::{
    CellAddress, CellFill, CellRange, CellValue, EditTarget, Format, ObjectId, Script, Snapshot,
    Table, TextFormat,
};
use eoc::render::DeviceRect;
use eoc::table::grid::GridView;
use eoc::table::{edit, workbook};
use eoc::text::{Fonts, TextStyle};
use eoc::{SaveTarget, Session};
use eoc_io::{Conformance, DocumentApp, FileFormat, OdfVersion, Result};
use zip::ZipArchive;

const BOOK: &[u8] = include_bytes!("../../../tests/excel/look/fonts.xlsx");
const ANSWERS: &str = include_str!("../../../tests/excel/look/fonts.tsv");

fn part(bytes: &[u8], path: &str) -> String {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    let mut file = archive.by_name(path).unwrap();
    file.read_to_string(&mut text).unwrap();
    text
}

fn open(bytes: &[u8]) -> Result<Snapshot> {
    let mut session = Session::default();
    let file = session.open_bytes(bytes)?;
    Ok(session.document(file)?.snapshot()?)
}

fn sheet(state: &Snapshot) -> (ObjectId, &Table) {
    let id = state.model().order()[0];
    (id, workbook::table(state.model(), id).unwrap())
}

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, rows: std::ops::Range<u32>, columns: std::ops::Range<u32>) -> CellRange {
    CellRange {
        table,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.end - rows.start,
        column_count: columns.end - columns.start,
    }
}

/// Family, size, weight, slant, position and color, written as the frozen answers have them.
fn shown(format: &Format) -> [String; 7] {
    let truth = |value| if value { "True" } else { "False" }.to_owned();
    let size = format.font_size_hundredths_pt.unwrap().get();
    let [r, g, b] = format.color_rgb.unwrap_or_default();
    [
        format.font_family.clone().unwrap(),
        (f64::from(size) / 100.).to_string(),
        truth(format.bold == Some(true)),
        truth(format.italic == Some(true)),
        truth(format.script == Some(Script::Superscript)),
        truth(format.script == Some(Script::Subscript)),
        format!("{r:02X}{g:02X}{b:02X}"),
    ]
}

fn hex([r, g, b]: [u8; 3]) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

#[test]
fn stored_fonts_colors_and_runs_read_as_in_excel() -> Result<()> {
    let state = open(BOOK)?;
    let (id, table) = sheet(&state);
    let mut compared = 0;
    for line in ANSWERS.lines().skip(1) {
        let fields: Vec<_> = line.split('\t').collect();
        let row = fields[1].parse::<u32>().unwrap() - 1;
        let font = &fields[3..12];
        let expected = [0, 1, 2, 3, 6, 7, 8].map(|i| font[i].to_owned());
        let cell = at(id, row, 0);
        let runs = state.model().layout_formats(EditTarget::Cell(cell))?;
        if let Some(index) = fields[2].strip_prefix("char ") {
            let byte = index.parse::<usize>().unwrap() - 1;
            let run = runs.iter().find(|run| run.bytes.contains(&byte)).unwrap();
            assert_eq!(shown(&run.format), expected, "{line}");
            compared += 1;
            continue;
        }
        if !font.contains(&"mixed") {
            assert_eq!(shown(&state.model().cell_format(cell)?), expected, "{line}");
            compared += 1;
        }
        if fields[12] == "1" && fields[0] != "indexed 64" {
            let look = table.grid().unwrap().look(row, 0).unwrap();
            let Some(CellFill::Solid(rgb)) = look.fill else {
                panic!("{line}");
            };
            assert_eq!(hex(rgb), fields[13], "{line}");
        }
    }
    assert_eq!(compared, 190 + 2 * 20, "every case of the frozen answers");
    Ok(())
}

fn formats() -> Vec<FileFormat> {
    let app = DocumentApp::Table;
    [Conformance::Strict, Conformance::Transitional]
        .map(|class| app.ooxml(class))
        .into_iter()
        .chain([OdfVersion::V1_2, OdfVersion::V1_4].map(|version| app.odf(version)))
        .collect()
}

fn font() -> Format {
    Format {
        font_family: Some("Courier New".into()),
        font_size_hundredths_pt: NonZeroU32::new(1450),
        bold: Some(true),
        italic: Some(true),
        color_rgb: Some([192, 0, 64]),
        ..Format::default()
    }
}

#[test]
fn an_edited_font_is_saved_undone_and_cleared_without_touching_its_neighbors() -> Result<()> {
    for format in formats() {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = sheet(&blank).0;
        let filled = doc.edit(blank.version(), |tx| {
            for column in 0..3 {
                edit::set_value(tx, at(id, 0, column), CellValue::Text("Ab".into()))?;
            }
            Ok(())
        })?;
        let state = doc.edit(filled.version(), |tx| {
            edit::set_font(tx, area(id, 0..1, 1..2), &font())
        })?;
        let saved = session.encode(&state, SaveTarget::NewFile)?;
        let reopened = open(&saved)?;
        let (copy, _) = sheet(&reopened);
        for (model, id) in [(state.model(), id), (reopened.model(), copy)] {
            let cell = model.cell_format(at(id, 0, 1))?;
            assert_eq!(
                cell.font_family.as_deref(),
                Some("Courier New"),
                "{format:?}"
            );
            assert_eq!(cell.font_size_hundredths_pt, NonZeroU32::new(1450));
            assert_eq!((cell.bold, cell.italic), (Some(true), Some(true)));
            assert_eq!(cell.color_rgb, Some([192, 0, 64]), "{format:?}");
            for column in [0, 2] {
                assert_eq!(model.cell_format(at(id, 0, column))?, Format::default());
            }
        }
        let undone = doc.undo(state.version())?;
        assert_eq!(undone.model().cell_format(at(id, 0, 1))?, Format::default());
        // Black, upright and light again is the plain font apart from its name and size.
        let plain = Format {
            bold: Some(false),
            italic: Some(false),
            color_rgb: Some([0; 3]),
            ..Format::default()
        };
        let again = doc.redo(undone.version())?;
        let cleared = doc.edit(again.version(), |tx| {
            edit::set_font(tx, area(id, 0..1, 1..2), &plain)
        })?;
        let cell = cleared.model().cell_format(at(id, 0, 1))?;
        assert_eq!((cell.bold, cell.italic, cell.color_rgb), (None, None, None));
        let saved = open(&session.encode(&cleared, SaveTarget::NewFile)?)?;
        let cell = saved.model().cell_format(at(sheet(&saved).0, 0, 1))?;
        assert_eq!((cell.bold, cell.italic, cell.color_rgb), (None, None, None));
        assert_eq!(cell.font_size_hundredths_pt, NonZeroU32::new(1450));
    }
    Ok(())
}

#[test]
fn a_changed_font_keeps_the_other_properties_of_its_record() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let (id, _) = sheet(&state);
    let row = ANSWERS
        .lines()
        .skip(1)
        .find(|line| line.starts_with("underline\t"))
        .and_then(|line| line.split('\t').nth(1))
        .unwrap()
        .parse::<u32>()
        .unwrap()
        - 1;
    let red = Format {
        color_rgb: Some([255, 0, 0]),
        ..Format::default()
    };
    let state = doc.edit(state.version(), |tx| {
        edit::set_font(tx, area(id, row..row + 1, 0..1), &red)
    })?;
    let saved = session.encode(&state, SaveTarget::NewFile)?;
    let styles = part(&saved, "xl/styles.xml");
    let before = part(BOOK, "xl/styles.xml");
    let fonts = styles.matches("<font>").count() + styles.matches("<font ").count();
    assert_eq!(fonts, before.matches("<font>").count() + 1);
    let last = styles.split("</fonts>").next().unwrap();
    let last = &last[last.rfind("<font").unwrap()..];
    assert!(
        last.contains("<u/>") && last.contains(r#"rgb="FFFF0000""#),
        "{last}"
    );
    Ok(())
}

fn run(bytes: std::ops::Range<usize>, format: Format) -> TextFormat {
    TextFormat { bytes, format }
}

#[test]
fn character_fonts_move_with_their_cell_and_end_with_its_text() -> Result<()> {
    use edit::{Axis, Resize};
    for class in [Conformance::Strict, Conformance::Transitional] {
        let mut session = Session::default();
        let file = session.create(DocumentApp::Table.ooxml(class))?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = sheet(&blank).0;
        let runs = vec![run(1..3, font())];
        let state = doc.edit(blank.version(), |tx| {
            edit::set_value(tx, at(id, 1, 1), CellValue::Text("R&d <x>".into()))?;
            edit::set_rich_text(tx, at(id, 1, 1), runs.clone())
        })?;
        assert_eq!(sheet(&state).1.rich_text(1, 1), runs);
        let moved = doc.edit(state.version(), |tx| {
            edit::resize(tx, id, Axis::Rows, 0, 2, Resize::Insert)
        })?;
        assert_eq!(sheet(&moved).1.rich_text(3, 1), runs);
        assert!(sheet(&moved).1.rich_text(1, 1).is_empty());
        let saved = session.encode(&moved, SaveTarget::NewFile)?;
        let reopened = open(&saved)?;
        let (copy, table) = sheet(&reopened);
        assert_eq!(table.cell(3, 1).unwrap().text, "R&d <x>");
        let seen = reopened
            .model()
            .layout_formats(EditTarget::Cell(at(copy, 3, 1)))?;
        let colors: Vec<_> = (0..7)
            .map(|byte| {
                let run = seen.iter().find(|run| run.bytes.contains(&byte));
                run.and_then(|run| run.format.color_rgb).unwrap_or_default()
            })
            .collect();
        let red = [192, 0, 64];
        assert_eq!(colors, [[0; 3], red, red, [0; 3], [0; 3], [0; 3], [0; 3]]);
        // A font for the whole cell reaches its characters, and another text has none.
        let blue = Format {
            color_rgb: Some([0, 0, 255]),
            ..Format::default()
        };
        let colored = doc.edit(moved.version(), |tx| {
            edit::set_font(tx, area(id, 3..4, 1..2), &blue)
        })?;
        let run = &sheet(&colored).1.rich_text(3, 1)[0];
        assert_eq!(run.format.color_rgb, Some([0, 0, 255]));
        assert_eq!(run.format.font_family.as_deref(), Some("Courier New"));
        let typed = doc.edit(colored.version(), |tx| {
            edit::set_value(tx, at(id, 3, 1), CellValue::Text("new".into()))
        })?;
        assert!(sheet(&typed).1.rich_text(3, 1).is_empty());
        let undone = doc.undo(typed.version())?;
        assert!(!sheet(&undone).1.rich_text(3, 1).is_empty());
    }
    Ok(())
}

#[test]
fn the_grid_paints_the_colors_of_the_cell_and_of_its_characters() -> Result<()> {
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.ooxml(Conformance::Transitional))?;
    let doc = session.document(file)?;
    let blank = doc.snapshot()?;
    let id = sheet(&blank).0;
    let colored = |rgb| Format {
        color_rgb: Some(rgb),
        ..Format::default()
    };
    let state = doc.edit(blank.version(), |tx| {
        for row in 0..2 {
            edit::set_value(tx, at(id, row, 0), CellValue::Text("MMMM".into()))?;
        }
        edit::set_font(tx, area(id, 0..2, 0..1), &colored([255, 0, 0]))?;
        edit::set_rich_text(tx, at(id, 1, 0), vec![run(2..4, colored([0, 0, 255]))])
    })?;
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let view = GridView::new(64, 40, 1., 1.).unwrap();
    let layout = view.layout(&state, id).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 64,
        height: 40,
    };
    let tile = layout.paint(&mut fonts, &style, whole, 1 << 20).unwrap();
    let count = |rows: std::ops::Range<usize>, wanted: fn(&[u8]) -> bool| {
        let pixels = tile.pixels().as_chunks::<4>().0;
        rows.flat_map(|y| &pixels[y * 64..][..64])
            .filter(|pixel| wanted(&pixel[..3]))
            .count()
    };
    let red = |p: &[u8]| p[0] > 200 && p[1] < 90 && p[2] < 90;
    let blue = |p: &[u8]| p[2] > 200 && p[0] < 90 && p[1] < 90;
    assert!(count(1..19, red) > 20 && count(1..19, blue) == 0);
    assert!(count(21..39, red) > 10 && count(21..39, blue) > 10);
    Ok(())
}

#[test]
fn another_format_keeps_the_fonts_and_the_plain_font_of_the_workbook() -> Result<()> {
    let mut session = Session::default();
    let file = session.open_bytes(BOOK)?;
    let doc = session.document(file)?;
    let state = doc.snapshot()?;
    let (id, _) = sheet(&state);
    // Runs have no form in the open format yet, so their rows go.
    let rows = sheet(&state).1.cells().count() as u32;
    let state = doc.edit(state.version(), |tx| {
        edit::resize(
            tx,
            id,
            edit::Axis::Rows,
            189,
            rows - 190,
            edit::Resize::Delete,
        )
    })?;
    let target = DocumentApp::Table.odf(OdfVersion::V1_4);
    let plan = session.plan_conversion(&state, target)?;
    let output = open(&plan.encode_confirmed()?)?;
    let (copy, _) = sheet(&output);
    for row in 0..190 {
        let old = state.model().cell_format(at(id, row, 0))?;
        let new = output.model().cell_format(at(copy, row, 0))?;
        assert_eq!(shown(&new), shown(&old), "row {row}");
    }
    Ok(())
}

#[test]
fn columns_are_as_wide_as_the_digits_of_the_default_font() -> Result<()> {
    use eoc::export::sheet::SheetOutput;
    use eoc::table::eval::Context;
    use eoc::table::format::Locale;
    use eoc::table::grid::ColumnMetrics;
    use eoc::table::print::Ruler;
    const CONTEXT: Context = Context {
        now: 45_000.,
        seed: 1,
        cell_limit: 4096,
    };
    let mut fonts = Fonts::default();
    let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(data.as_slice().into()).unwrap();
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        ..TextStyle::default()
    };
    let state = open(BOOK)?;
    let (id, _) = sheet(&state);
    let model = state.model();
    assert!(model.character_widths());
    let paper = ColumnMetrics::paper(model, &mut fonts, &style, 144).unwrap();
    let screen = ColumnMetrics::screen(model, &mut fonts, &style, 144).unwrap();
    let mut ruler = Ruler {
        metrics: &paper,
        fonts: &mut fonts,
        style: &style,
    };
    let output = SheetOutput::measured(
        &state,
        id,
        Locale::EnUs,
        &CONTEXT,
        &mut ruler,
        8,
        &mut || false,
    )
    .unwrap();
    // Whole units of 600 per inch on paper, and steps of 8 pixels on the screen.
    let width = output.preview()[0].cells[0].rect.width;
    assert_eq!((width, width % 1524), (paper.standard(), 0));
    assert_eq!(screen.standard() % (8 * 914_400 / 144), 0);
    let mut view = GridView::new(400, 40, 1., 1.5).unwrap();
    view.columns = screen.clone();
    let layout = view.layout(&state, id).unwrap();
    let first = layout.bounds(0, 0).unwrap().unwrap();
    assert_eq!((first.right - first.left) as u64, screen.standard());

    // The open format stores lengths, which no font changes.
    let mut session = Session::default();
    let file = session.create(DocumentApp::Table.odf(OdfVersion::V1_4))?;
    let plain = session.document(file)?.snapshot()?;
    let metrics = ColumnMetrics::paper(plain.model(), &mut fonts, &style, 144).unwrap();
    assert_eq!(metrics, ColumnMetrics::default());
    Ok(())
}

#[test]
fn lines_under_and_through_cells_are_saved_undone_and_drawn() -> Result<()> {
    use eoc::model::{Strike, Underline};
    use eoc::table::grid::ColumnMetrics;
    for format in formats() {
        let mut session = Session::default();
        let file = session.create(format)?;
        let doc = session.document(file)?;
        let blank = doc.snapshot()?;
        let id = sheet(&blank).0;
        let mut kinds = vec![
            (Underline::Single, Strike::None),
            (Underline::Double, Strike::Single),
            (Underline::None, Strike::Single),
        ];
        let accounting = matches!(format, FileFormat::Xlsx(_));
        if accounting {
            kinds.push((Underline::Accounting, Strike::None));
            kinds.push((Underline::DoubleAccounting, Strike::None));
        }
        let lined = doc.edit(blank.version(), |tx| {
            for (row, &(underline, strike)) in kinds.iter().enumerate() {
                let row = row as u32;
                edit::set_value(tx, at(id, row, 0), CellValue::Text("Hgy".into()))?;
                let font = Format {
                    underline: Some(underline),
                    strike: Some(strike),
                    ..Format::default()
                };
                edit::set_font(tx, area(id, row..row + 1, 0..1), &font)?;
            }
            Ok(())
        })?;
        let read = |state: &Snapshot, row: usize| -> Result<(Underline, Strike)> {
            let cell = at(sheet(state).0, row as u32, 0);
            let font = state.model().cell_format(cell)?;
            Ok((
                font.underline.unwrap_or_default(),
                font.strike.unwrap_or_default(),
            ))
        };
        let saved = open(&session.encode(&lined, SaveTarget::NewFile)?)?;
        for (row, &kind) in kinds.iter().enumerate() {
            assert_eq!(read(&lined, row)?, kind);
            assert_eq!(read(&saved, row)?, kind, "{format:?} {row}");
        }
        let doc = session.document(file)?;
        let undone = doc.undo(lined.version())?;
        assert_eq!(read(&undone, 1)?, Default::default());

        let mut fonts = Fonts::default();
        let data = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
        fonts.add_embedded(data.as_slice().into()).unwrap();
        let style = TextStyle {
            families: vec!["EOC-Latn".into()],
            ..TextStyle::default()
        };
        let mut view = GridView::new(64, 140, 1., 1.).unwrap();
        view.columns = ColumnMetrics::screen(saved.model(), &mut fonts, &style, 96).unwrap();
        let layout = view.layout(&saved, sheet(&saved).0).unwrap();
        let window = DeviceRect {
            x: 0,
            y: 0,
            width: 64,
            height: 140,
        };
        let tile = layout.paint(&mut fonts, &style, window, 1 << 20).unwrap();
        let pixels = tile.pixels().as_chunks::<4>().0;
        // The longest run of dark pixels in the lower part of a row is its underline.
        let widest = |row: usize| {
            let bounds = layout.bounds(row as u32, 0).unwrap().unwrap();
            let [top, bottom] = [bounds.top, bounds.bottom].map(|emu| (emu / 9525.) as usize);
            let lines = ((top + bottom) / 2 + 3..bottom - 1).map(|y| {
                let dark = |x: &usize| pixels[y * 64 + x][0] < 200;
                (0..62).filter(dark).count()
            });
            lines.max().unwrap()
        };
        assert!(widest(0) > widest(2), "{format:?}");
        if accounting {
            // It runs from one inset of the cell to the other.
            assert!((58..=62).contains(&widest(3)), "{}", widest(3));
            assert!(widest(4) >= 58 && widest(0) < 40);
        }
    }
    Ok(())
}
