//! Interactive objects of worksheets. The sample files and expected answers come from Excel 16.0.20625.

#[path = "sheet_objects/alone.rs"]
mod alone;
#[path = "sheet_objects/clicks.rs"]
mod clicks;
#[path = "sheet_objects/controls.rs"]
mod controls;
#[path = "sheet_objects/edits.rs"]
mod edits;
#[path = "sheet_objects/groups.rs"]
mod groups;
#[path = "sheet_objects/guards.rs"]
mod guards;
#[path = "sheet_objects/links.rs"]
mod links;
#[path = "sheet_objects/look.rs"]
mod look;
#[path = "sheet_objects/moves.rs"]
mod moves;
#[path = "sheet_objects/pivots.rs"]
mod pivots;
#[path = "sheet_objects/slicers.rs"]
mod slicers;

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use eoc::export::PageSelection;
use eoc::export::sheet::{SheetOptions, SheetOutput, SheetPages};
use eoc::model::{
    CalculatedValue, CellAddress, CellHorizontal, CellRange, CellValue, CellVertical, ModelError,
    ObjectId, Snapshot,
};
use eoc::render::{DevicePoint, DeviceRect, Rect};
use eoc::table::calculation::{Calculator, Command};
use eoc::table::controls::{check_box, insert_check_boxes, remove_check_boxes, toggle_check_box};
use eoc::table::edit::{set_value, update_look};
use eoc::table::eval::Context;
use eoc::table::format::Locale;
use eoc::table::grid::GridView;
use eoc::table::workbook::table;
use eoc::text::{Fonts, TextStyle};
use eoc::{
    Conformance::{Strict, Transitional},
    FileError,
    FileFormat::{Ods, Xlsx},
    OdfVersion::V1_4,
    SaveTarget, Session,
};

type Result<T = ()> = std::result::Result<T, FileError>;

const BOXES: &[u8] = include_bytes!("../../../tests/fixtures/objects/cell_checkbox.xlsx");
const BAG: &str = "xl/featurePropertyBag/featurePropertyBag.xml";
const CONTEXT: Context = Context {
    now: 46_022.5,
    seed: 1,
    cell_limit: 1 << 20,
};

fn at(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn area(table: ObjectId, first_row: u32, first_column: u32, rows: u32, columns: u32) -> CellRange {
    CellRange {
        table,
        first_row,
        first_column,
        row_count: rows,
        column_count: columns,
    }
}

fn parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..zip.len())
        .map(|i| {
            let mut entry = zip.by_index(i).unwrap();
            let name = entry.name().unwrap().into_owned();
            let mut data = Vec::new();
            entry.read_to_end(&mut data).unwrap();
            (name, data)
        })
        .collect()
}

fn part(bytes: &[u8], name: &str) -> String {
    String::from_utf8(parts(bytes).remove(name).unwrap()).unwrap()
}

fn boxes(snapshot: &Snapshot, cells: &[(u32, u32)]) -> Vec<Option<bool>> {
    let id = snapshot.model().order()[0];
    cells
        .iter()
        .map(|&(row, column)| check_box(snapshot, at(id, row, column)).unwrap())
        .collect()
}

fn open(bytes: &[u8]) -> Result<(Session<'static>, Snapshot)> {
    let mut session = Session::default();
    let id = session.open_bytes(bytes)?;
    let snapshot = session.document(id)?.snapshot()?;
    Ok((session, snapshot))
}

/// The results of all formulas, which filters and pages need.
fn calculated(session: &Session<'_>, state: &Snapshot) -> Snapshot {
    let doc = session.document(state.version().document).unwrap();
    Calculator::default()
        .calculate(doc, state.version(), Command::Edit, CONTEXT)
        .unwrap()
        .snapshot
}

#[test]
fn a_clicked_cell_check_box_changes_its_value_and_what_depends_on_it() -> Result {
    let (session, start) = open(BOXES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    // A1 to A4 hold values. C1 shows the formula =B1>0, and B1 counts the checked boxes.
    let cells = [(0, 0), (1, 0), (2, 0), (3, 0), (0, 2), (0, 1)];
    let (on, off) = (Some(true), Some(false));
    assert_eq!(boxes(&start, &cells), [on, off, off, off, on, None]);

    let clicked = doc.edit(start.version(), |tx| toggle_check_box(tx, at(id, 0, 0)))?;
    let report = Calculator::default()
        .calculate(doc, clicked.version(), Command::Edit, CONTEXT)
        .unwrap();
    let after = report.snapshot;
    assert_eq!(boxes(&after, &cells), [off, off, off, off, off, None]);
    assert_eq!(
        after.confirmed_result(at(id, 0, 1)),
        Some(&CalculatedValue::Number(0.))
    );
    for (row, column) in [(0, 2), (0, 1), (5, 5)] {
        let cell = at(id, row, column);
        let refused = doc.edit(after.version(), |tx| toggle_check_box(tx, cell));
        assert_eq!(refused.err(), Some(ModelError::InvalidCell(cell)));
    }

    // Only the cell and its dependants change in the file. The format and its record stay.
    let saved = session.encode(&after, SaveTarget::NewFile)?;
    let (old, new) = (parts(BOXES), parts(&saved));
    for name in [BAG, "xl/styles.xml", "xl/theme/theme1.xml"] {
        assert!(old[name] == new[name], "{name}");
    }
    let (_, again) = open(&saved)?;
    assert_eq!(boxes(&again, &cells), [off, off, off, off, off, None]);
    let undone = doc.undo(after.version())?;
    assert_eq!(undone.content_id(), start.content_id());
    Ok(())
}

#[test]
fn inserted_check_boxes_keep_other_values_and_reopen() -> Result {
    for class in [Strict, Transitional] {
        let mut session = Session::default();
        let key = session.create(Xlsx(class))?;
        let doc = session.document(key)?;
        let blank = doc.snapshot()?;
        let id = blank.model().order()[0];
        let filled = [
            CellValue::Text("word".into()),
            CellValue::Number(5.),
            CellValue::Boolean(true),
            CellValue::Error("#DIV/0!".into()),
        ];
        let made = doc.edit(blank.version(), |tx| {
            for (row, value) in filled.iter().enumerate() {
                set_value(tx, at(id, row as u32, 0), value.clone())?;
            }
            insert_check_boxes(tx, area(id, 0, 0, 5, 1))
        })?;
        // Excel keeps every present value and writes FALSE into the empty cell.
        let sheet = table(made.model(), id)?;
        for (row, value) in filled.iter().enumerate() {
            assert_eq!(&sheet.value(row as u32, 0), value);
        }
        assert_eq!(sheet.value(4, 0), CellValue::Boolean(false));
        let cells = [(0, 0), (1, 0), (2, 0), (3, 0), (4, 0)];
        let shown = [None, None, Some(true), None, Some(false)];
        assert_eq!(boxes(&made, &cells), shown);
        let cleared = doc.edit(made.version(), |tx| {
            set_value(tx, at(id, 2, 0), CellValue::Blank)
        })?;
        assert_eq!(boxes(&cleared, &[(2, 0)]), [None]);
        let look = |row| {
            table(cleared.model(), id)
                .unwrap()
                .grid()
                .unwrap()
                .look(row, 0)
        };
        assert!(look(2).unwrap().check_box);
        doc.undo(cleared.version())?;

        let made = doc.snapshot()?;
        let bytes = session.encode(&made, SaveTarget::NewFile)?;
        let (other, saved) = open(&bytes)?;
        assert_eq!(boxes(&saved, &cells), shown, "{class:?}");

        // A second format with a check box shares the record that the file already has.
        let doc = other.document(saved.version().document)?;
        let id = saved.model().order()[0];
        let more = doc.edit(saved.version(), |tx| {
            insert_check_boxes(tx, area(id, 9, 3, 1, 1))?;
            update_look(tx, area(id, 9, 3, 1, 1), |look| {
                look.alignment.indent_emu = 0;
                look.alignment.shrink = true;
            })
        })?;
        let second = other.encode(&more, SaveTarget::NewFile)?;
        let bag = |bytes: &[u8]| {
            let all = parts(bytes);
            let name = all.keys().find(|name| name.contains("eaturePropertyBag"));
            all[name.unwrap()].clone()
        };
        assert!(bag(&bytes) == bag(&second));
        let (_, reread) = open(&second)?;
        assert_eq!(boxes(&reread, &[(2, 0), (9, 3)]), [Some(true), Some(false)]);

        // Removing them leaves the values, which then show as TRUE and FALSE.
        let plain = doc.edit(more.version(), |tx| {
            remove_check_boxes(tx, area(id, 0, 0, 10, 4))
        })?;
        assert_eq!(boxes(&plain, &[(2, 0), (4, 0)]), [None, None]);
        let value = table(plain.model(), id)?.value(2, 0);
        assert_eq!(value, CellValue::Boolean(true));
        let (_, reread) = open(&other.encode(&plain, SaveTarget::NewFile)?)?;
        assert_eq!(boxes(&reread, &[(2, 0), (9, 3)]), [None, None]);
    }
    Ok(())
}

#[test]
fn a_check_box_written_by_excel_can_be_removed_and_is_named_when_ods_cannot_hold_it() -> Result {
    let (session, start) = open(BOXES)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let removed = doc.edit(start.version(), |tx| {
        remove_check_boxes(tx, area(id, 0, 0, 1, 1))
    })?;
    let bytes = session.encode(&removed, SaveTarget::NewFile)?;
    let sheet = part(&bytes, "xl/worksheets/sheet1.xml");
    assert!(sheet.contains(r#"<c r="A2" s="1""#), "{sheet}");
    let (_, saved) = open(&bytes)?;
    assert_eq!(boxes(&saved, &[(0, 0), (1, 0)]), [None, Some(false)]);

    let plan = session.plan_conversion(&start, Ods(V1_4))?;
    assert!(plan.requires_confirmation());
    let (_, ods) = open(&plan.encode_confirmed()?)?;
    let id = ods.model().order()[0];
    assert_eq!(boxes(&ods, &[(0, 0)]), [None]);
    assert_eq!(
        table(ods.model(), id)?.value(0, 0),
        CellValue::Boolean(true)
    );
    Ok(())
}

/// Eleven points, the font size of the cells that Excel printed.
const FONT: i64 = 11 * 12_700;

fn style() -> TextStyle {
    TextStyle {
        families: vec!["EOC-Latn".into()],
        size_emu: FONT,
        ..TextStyle::default()
    }
}

/// The extent of all dark pixels, in device pixels.
fn ink(pixels: &[u8], stride: usize) -> Option<[usize; 4]> {
    let mut found: Option<[usize; 4]> = None;
    for (at, pixel) in pixels.as_chunks::<4>().0.iter().enumerate() {
        if pixel[..3].iter().any(|&v| v > 90) {
            continue;
        }
        let (x, y) = (at % (stride / 4), at / (stride / 4));
        let [left, top, right, bottom] = found.unwrap_or([x, y, x, y]);
        found = Some([left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]);
    }
    found
}

#[test]
fn a_check_box_is_drawn_at_the_size_and_place_that_excel_gives_it() -> Result {
    const ZOOM: f64 = 4.;
    let mut session = Session::default();
    let key = session.create(Xlsx(Transitional))?;
    let doc = session.document(key)?;
    let blank = doc.snapshot()?;
    let id = blank.model().order()[0];
    let made = doc.edit(blank.version(), |tx| {
        insert_check_boxes(tx, area(id, 1, 1, 1, 1))
    })?;
    let on = doc.edit(made.version(), |tx| toggle_check_box(tx, at(id, 1, 1)))?;
    let corner = doc.edit(on.version(), |tx| {
        update_look(tx, area(id, 1, 1, 1, 1), |look| {
            look.alignment.horizontal = CellHorizontal::Left;
            look.alignment.vertical = CellVertical::Top;
        })
    })?;
    let mut fonts = Fonts::default();
    let face = include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(face.as_slice().into()).unwrap();

    let view = GridView::new(1_200, 400, ZOOM, 1.).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 1_200,
        height: 400,
    };
    let mut seen = Vec::new();
    for state in [&made, &on, &corner] {
        let grid = view.layout(state, id).unwrap();
        let tile = grid.paint(&mut fonts, &style(), whole, 1 << 24).unwrap();
        let cell = grid
            .visible()
            .iter()
            .find(|cell| cell.address == at(id, 1, 1))
            .unwrap();
        let frame = [cell.clip.x, cell.clip.y, cell.clip.width, cell.clip.height].map(f64::from);
        let found = ink(tile.pixels(), tile.stride()).unwrap().map(|v| v as f64);
        seen.push((frame, found, tile.pixels().to_vec()));

        // Only the box itself can be clicked.
        let hit = |x, y| {
            let point = DevicePoint { x, y };
            grid.check_box_at(point, &style()).unwrap()
        };
        let middle = [(found[0] + found[2]) / 2., (found[1] + found[3]) / 2.];
        assert_eq!(hit(middle[0], middle[1]), Some(at(id, 1, 1)));
        assert_eq!(hit(found[2] + 6., middle[1]), None);
        assert_eq!(hit(5., 5.), None);
    }
    let size = FONT as f64 / 9_525. * ZOOM;
    let gap = 1.5 * ZOOM;
    for (index, (cell, [left, top, right, bottom], _)) in seen.iter().enumerate() {
        let [x, y, width, height] = *cell;
        let near = |a: f64, b: f64| assert!((a - b).abs() <= 2., "{index} {a} {b} {cell:?}");
        near(right - left, size);
        near(bottom - top, size);
        if index == 2 {
            near(*left, x + gap);
            near(*top, y + gap);
        } else {
            near((left + right) / 2., x + width / 2.);
            near(*bottom, y + height - gap);
        }
    }
    // The mark is the only difference between the first two pictures.
    assert!(seen[0].2 != seen[1].2);

    // On paper the same lines stand in page units, and no TRUE is printed beside them.
    let output = [SheetOutput::new(&on, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let options = SheetOptions {
        style: style(),
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    let page = &pages.pages()[0];
    assert!(page.texts.is_empty());
    assert_eq!(page.cells.lines.len(), 6);
    let outer = page.cells.lines[..4].iter().fold(
        Rect {
            left: f64::MAX,
            top: f64::MAX,
            right: 0.,
            bottom: 0.,
        },
        |all, line| Rect {
            left: all.left.min(line.frame.left),
            top: all.top.min(line.frame.top),
            right: all.right.max(line.frame.right),
            bottom: all.bottom.max(line.frame.bottom),
        },
    );
    let stroke = f64::from(page.cells.lines[0].line.width_emu);
    for extent in [outer.right - outer.left, outer.bottom - outer.top] {
        assert!((extent + stroke - FONT as f64).abs() < 2., "{extent}");
    }
    assert!(pages.pdf(&mut || false).is_ok());
    Ok(())
}
