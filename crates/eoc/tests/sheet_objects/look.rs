//! Form controls on screen and on paper, and which part of them a click meets.
use eoc::model::DrawingAnchor;
use eoc::table::controls::{Press, press};
use eoc::table::grid::{GridLayout, Spot};
use eoc::table::slicers::{Pick, SlicerButton, pick};

use super::controls::{FORMS, controls};
use super::*;

const ZOOM: f64 = 2.;
const WHOLE: DeviceRect = DeviceRect {
    x: 0,
    y: 0,
    width: 900,
    height: 1_200,
};

fn view() -> GridView {
    GridView::new(WHOLE.width, WHOLE.height, ZOOM, 1.).unwrap()
}

fn fonts() -> Fonts {
    let mut fonts = Fonts::default();
    let face = include_bytes!("../../../../tests/fixtures/fonts/Latn/font.ttf");
    fonts.add_embedded(face.as_slice().into()).unwrap();
    fonts
}

/// Left, top, right and bottom of every control in device pixels.
fn frames(grid: &GridLayout<'_>, snapshot: &Snapshot) -> Vec<[f64; 4]> {
    let id = snapshot.model().order()[0];
    let edge = |row: u32, column: u32, offset: [u64; 2]| {
        let cell = grid
            .visible()
            .iter()
            .find(|cell| cell.address == at(id, row, column))
            .unwrap();
        let [x, y] = offset.map(|v| v as f64 / 9_525. * ZOOM);
        [f64::from(cell.clip.x) + x, f64::from(cell.clip.y) + y]
    };
    controls(snapshot)
        .iter()
        .map(|(drawing, _)| {
            let DrawingAnchor::Cells([from, to]) = drawing.anchor else {
                panic!("{drawing:?}")
            };
            let [left, top] = edge(from.row, from.column, from.offset);
            let [right, bottom] = edge(to.row, to.column, to.offset);
            [left, top, right, bottom]
        })
        .collect()
}

#[test]
fn a_click_meets_the_part_of_a_control_that_is_drawn_there() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let hit = |state: &Snapshot, index: usize, place: [f64; 2]| {
        let view = view();
        let grid = view.layout(state, id).unwrap();
        let [left, top, right, bottom] = frames(&grid, state)[index];
        let point = DevicePoint {
            x: left + (right - left) * place[0],
            y: top + (bottom - top) * place[1],
        };
        match grid.object_at(point).unwrap() {
            Some((index, Spot::Control(press))) => Some((index, press)),
            other => {
                assert_eq!(other, None);
                None
            }
        }
    };
    // Control, place as a share of its width and height, and the action there.
    for (index, place, expected) in [
        (0, [0.5, 0.5], Some((0, Some(Press::Click)))),
        // The buttons of a group box are reached through it.
        (1, [0.95, 0.5], None),
        (1, [0.5, 0.4], Some((2, Some(Press::Click)))),
        (3, [0.1, 0.5], Some((3, Some(Press::Click)))),
        (4, [0.3, 0.05], Some((4, Some(Press::Entry(1))))),
        (4, [0.3, 0.37], Some((4, Some(Press::Entry(3))))),
        (4, [0.3, 0.95], Some((4, None))),
        (4, [0.95, 0.5], Some((4, None))),
        (5, [0.3, 0.05], Some((5, Some(Press::Entry(1))))),
        (6, [0.95, 0.5], Some((6, None))),
        (7, [0.02, 0.5], Some((7, Some(Press::Steps(-1))))),
        (7, [0.2, 0.5], Some((7, Some(Press::Pages(-1))))),
        (7, [0.4, 0.5], Some((7, None))),
        (7, [0.6, 0.5], Some((7, Some(Press::Pages(1))))),
        (7, [0.98, 0.5], Some((7, Some(Press::Steps(1))))),
        (8, [0.5, 0.2], Some((8, Some(Press::Steps(-1))))),
        (8, [0.5, 0.8], Some((8, Some(Press::Steps(1))))),
        (9, [0.5, 0.5], Some((9, Some(Press::Click)))),
        (10, [0.5, 0.5], Some((10, None))),
        (10, [0.5, 1.5], None),
    ] {
        assert_eq!(hit(&start, index, place), expected, "{index} {place:?}");
    }
    // The thumb follows the linked cell, so the same place then pages the other way.
    let end = doc.edit(start.version(), |tx| {
        set_value(tx, at(id, 4, 4), CellValue::Number(50.))
    })?;
    assert_eq!(hit(&end, 7, [0.6, 0.5]), Some((7, Some(Press::Pages(-1)))));
    Ok(())
}

#[test]
fn every_control_is_drawn_and_shows_its_state() -> Result {
    let (session, start) = open(FORMS)?;
    let doc = session.document(start.version().document)?;
    let id = start.model().order()[0];
    let mut fonts = fonts();
    let mut paint = |state: &Snapshot| {
        let view = view();
        let grid = view.layout(state, id).unwrap();
        let tile = grid
            .paint(&mut fonts, &super::style(), WHOLE, 1 << 24)
            .unwrap();
        (tile.pixels().to_vec(), tile.stride(), frames(&grid, state))
    };
    let (before, stride, places) = paint(&start);
    // Pixels of one control that differ between two pictures.
    let differ = |a: &[u8], b: &[u8], [left, top, right, bottom]: [f64; 4]| {
        (top as usize..bottom as usize)
            .flat_map(|y| (left as usize..right as usize).map(move |x| y * stride + x * 4))
            .filter(|&at| a[at..at + 4] != b[at..at + 4])
            .count()
    };
    let bare = doc.edit(start.version(), |tx| {
        let mut sheet = table(tx.model(), id)?.clone();
        sheet.set_drawings(Vec::new()).unwrap();
        tx.replace(id, eoc::model::Object::Table(sheet))
    })?;
    let (empty, ..) = paint(&bare);
    for (index, place) in places.iter().enumerate() {
        assert!(differ(&before, &empty, *place) > 40, "{index}");
    }
    let mut state = doc.undo(bare.version())?;

    for (index, action) in [
        (0, Press::Click),
        (2, Press::Click),
        (4, Press::Entry(5)),
        (5, Press::Entry(2)),
        (6, Press::Entry(4)),
        (7, Press::Pages(2)),
    ] {
        let (old, ..) = paint(&state);
        state = doc.edit(state.version(), |tx| press(tx, id, index, action).map(drop))?;
        let (new, ..) = paint(&state);
        assert!(differ(&old, &new, places[index]) > 10, "{index} {action:?}");
        // The other button of the group is released in the same step, and nothing else changes.
        for (other, place) in places.iter().enumerate() {
            let related = other == index || index == 2 && matches!(other, 1 | 3);
            if !related {
                assert_eq!(differ(&old, &new, *place), 0, "{index} changed {other}");
            }
        }
    }
    Ok(())
}

#[test]
fn controls_are_printed_except_for_buttons() -> Result {
    let (_, start) = open(FORMS)?;
    let id = start.model().order()[0];
    let output = [SheetOutput::new(&start, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let options = SheetOptions {
        style: super::style(),
        ..SheetOptions::default()
    };
    let (mut fonts, all) = (fonts(), PageSelection::default());
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert!(pages.omissions().is_empty());
    let printed: Vec<_> = pages.pages()[0]
        .drawings
        .iter()
        .map(|drawing| drawing.name.as_str())
        .collect();
    let expected: Vec<_> = controls(&start)
        .iter()
        .map(|(drawing, _)| drawing.name.clone())
        .filter(|name| name != "Button 10")
        .collect();
    assert_eq!(printed, expected);
    assert!(pages.pdf(&mut || false).is_ok());
    Ok(())
}

#[test]
fn a_slicer_is_drawn_like_in_excel_and_its_items_can_be_hit() -> Result {
    let bytes = include_bytes!("../../../../tests/fixtures/objects/table_slicer.xlsx");
    let (session, start) = open(bytes)?;
    let start = calculated(&session, &start);
    let id = start.model().order()[0];
    let view = GridView::new(2_200, 700, ZOOM, 1.).unwrap();
    let mut fonts = fonts();
    let grid = view.layout(&start, id).unwrap();
    let whole = DeviceRect {
        x: 0,
        y: 0,
        width: 2_200,
        height: 700,
    };
    let tile = grid
        .paint(&mut fonts, &super::style(), whole, 1 << 24)
        .unwrap();
    assert!(tile.undrawn().is_empty(), "{:?}", tile.undrawn());
    let corner = |index: usize| {
        let sheet = table(start.model(), id).unwrap();
        let DrawingAnchor::Cells([from, _]) = sheet.drawings()[index].anchor else {
            panic!()
        };
        let cell = grid
            .visible()
            .iter()
            .find(|cell| cell.address == at(id, from.row, from.column))
            .unwrap();
        let [x, y] = from.offset.map(|v| v as f64 / 9_525. * ZOOM);
        [f64::from(cell.clip.x) + x, f64::from(cell.clip.y) + y]
    };
    let pixel = |[x, y]: [f64; 2]| {
        let place = y as usize * tile.stride() + x as usize * 4;
        [0, 1, 2].map(|i| tile.pixels()[place + i])
    };
    let near = |found: [u8; 3], expected: [u8; 3]| {
        let close = |(a, b): (&u8, &u8)| a.abs_diff(*b) <= 2;
        assert!(
            found.iter().zip(&expected).all(close),
            "{found:x?} {expected:x?}"
        );
    };
    // Points measured in the PDF of Excel, from the corner of the slicer.
    let point = |index: usize, x: f64, y: f64| {
        let [left, top] = corner(index);
        [left + x * ZOOM * 96. / 72., top + y * ZOOM * 96. / 72.]
    };
    let (white, accent, orange) = ([255; 3], [0x15, 0x60, 0x82], [0xe9, 0x71, 0x32]);
    near(pixel(point(0, 0.5, 60.)), accent);
    near(pixel(point(0, 60., 19.8)), accent);
    // East, North and West are on, South is off.
    for (row, color) in [
        (0., [0x83, 0xca, 0xeb]),
        (2., white),
        (3., [0x83, 0xca, 0xeb]),
    ] {
        near(pixel(point(0, 100., 33. + row * 20.17)), color);
    }
    near(pixel(point(0, 100., 24.4)), [0x99; 3]);
    near(pixel(point(0, 100., 130.)), white);
    near(pixel(point(1, 0.5, 60.)), orange);
    for x in [80., 150.] {
        near(pixel(point(1, x, 33.)), orange);
    }
    near(pixel(point(1, 150., 53.)), white);

    let hit = |index: usize, x: f64, y: f64| {
        let [x, y] = point(index, x, y);
        grid.object_at(DevicePoint { x, y }).unwrap()
    };
    assert_eq!(hit(0, 60., 10.), Some((0, Spot::Slicer(None))));
    // The buttons beside the caption, from the screen pictures of Excel. South is off, so one is red.
    let places = (0..300).map(|x| (f64::from(x), hit(0, f64::from(x), 10.)));
    let places: Vec<_> = places.take_while(|(_, hit)| hit.is_some()).collect();
    let width = places.len() as f64;
    for (from, to, button) in [
        (51., 27., SlicerButton::Several),
        (27., 3., SlicerButton::Clear),
    ] {
        let here = |(_, hit): &&(f64, _)| *hit == Some((0, Spot::SlicerButton(button)));
        let found: Vec<_> = places.iter().filter(here).map(|(x, _)| *x).collect();
        let (first, last) = (found[0], found[found.len() - 1]);
        assert!(
            (width - from - first).abs() <= 1. && (width - to - last).abs() <= 1.5,
            "{found:?}"
        );
    }
    assert_eq!(places[60].1, Some((0, Spot::Slicer(None))));
    assert_eq!(hit(0, 60., 53.), Some((0, Spot::Slicer(Some(1)))));
    assert_eq!(hit(1, 150., 33.), Some((1, Spot::Slicer(Some(1)))));
    assert_eq!(hit(1, 150., 53.), Some((1, Spot::Slicer(None))));
    assert_eq!(hit(0, -5., 33.), None);
    // A click hides most rows below the slicer, and it keeps its place and size above them.
    let doc = session.document(start.version().document)?;
    let clicked = pick(doc, &start, id, 0, Pick::Only(0)).unwrap();
    let after = view.layout(&clicked, id).unwrap();
    for y in [33., 180.] {
        let [x, y] = point(0, 60., y);
        let point = DevicePoint { x, y };
        assert_eq!(
            after.object_at(point).unwrap(),
            grid.object_at(point).unwrap()
        );
    }

    let output = [SheetOutput::new(&start, id, Locale::EnUs, &CONTEXT, 8, &mut || false).unwrap()];
    let options = SheetOptions {
        style: super::style(),
        ..SheetOptions::default()
    };
    let all = PageSelection::default();
    let pages = SheetPages::new(&output, &mut fonts, &options, &all, &mut || false).unwrap();
    assert!(pages.omissions().is_empty());
    assert!(pages.pdf(&mut || false).is_ok());
    Ok(())
}
