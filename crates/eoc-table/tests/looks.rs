use std::sync::Arc;

use eoc_model::{
    BorderLine, Cell, CellAddress, CellFill, CellLook, CellRange, CellValue, Document, FillPattern,
    GradientStop, LineStyle, ModelError, ObjectId, SheetPrintSettings, Snapshot,
};
use eoc_render::{DeviceRect, EMU_PER_LOGICAL_PX, Point};
use eoc_table::edit::{self, BorderEdit};
use eoc_table::grid::{GridView, Selection};
use eoc_table::print::{paginate, set_settings};
use eoc_table::workbook::{new_workbook, table};
use eoc_text::{Fonts, TextStyle};

const PIXEL: u32 = EMU_PER_LOGICAL_PX as u32;
const GRID_LINE: [u8; 3] = [205, 211, 219];

type Result<T> = std::result::Result<T, ModelError>;

fn range(table: ObjectId, rows: [u32; 2], columns: [u32; 2]) -> CellRange {
    CellRange {
        table,
        first_row: rows[0],
        first_column: columns[0],
        row_count: rows[1] - rows[0],
        column_count: columns[1] - columns[0],
    }
}

fn line(width: u32, style: LineStyle, rgb: [u8; 3]) -> BorderLine {
    BorderLine {
        width_emu: width * PIXEL,
        style,
        rgb,
    }
}

fn solid(rgb: [u8; 3]) -> impl FnMut(&mut CellLook) {
    move |look| look.fill = Some(CellFill::Solid(rgb))
}

fn start() -> Result<(Document, ObjectId)> {
    let doc = new_workbook()?;
    let id = doc.snapshot()?.model().order()[0];
    Ok((doc, id))
}

struct Image {
    width: u32,
    pixels: Vec<[u8; 4]>,
}

impl Image {
    fn at(&self, x: u32, y: u32) -> [u8; 3] {
        let [r, g, b, a] = self.pixels[(y * self.width + x) as usize];
        assert_eq!(a, 255);
        [r, g, b]
    }
}

fn view(width: u32, height: u32) -> GridView {
    GridView::new(width, height, 1., 1.).unwrap()
}

fn tile(view: &GridView, state: &Snapshot, id: ObjectId, area: DeviceRect) -> Image {
    let layout = view.layout(state, id).unwrap();
    let mut fonts = Fonts::default();
    let tile = layout
        .paint(&mut fonts, &TextStyle::default(), area, 1 << 24)
        .unwrap();
    Image {
        width: area.width,
        pixels: tile.pixels().as_chunks::<4>().0.to_vec(),
    }
}

fn whole(view: &GridView, state: &Snapshot, id: ObjectId, width: u32, height: u32) -> Image {
    let area = DeviceRect {
        x: 0,
        y: 0,
        width,
        height,
    };
    tile(view, state, id, area)
}

#[test]
fn a_fill_covers_the_grid_lines_and_one_undo_restores_them() -> Result<()> {
    let (doc, id) = start()?;
    let before = doc.snapshot()?;
    let red = [200, 10, 20];
    let state = doc.edit(before.version(), |tx| {
        edit::update_look(tx, range(id, [1, 2], [1, 2]), solid(red))
    })?;
    let view = view(192, 60);
    let image = whole(&view, &state, id, 192, 60);
    for (x, y) in [(64, 20), (127, 39), (100, 30)] {
        assert_eq!(image.at(x, y), red);
    }
    assert_eq!(image.at(63, 30), GRID_LINE);
    assert_eq!(image.at(128, 30), [255; 3]);
    assert_eq!(image.at(191, 30), GRID_LINE);
    let undone = doc.undo(state.version())?;
    assert_eq!(
        table(undone.model(), id)?.grid(),
        table(before.model(), id)?.grid()
    );
    assert_eq!(whole(&view, &undone, id, 192, 60).at(127, 30), GRID_LINE);
    let redone = doc.redo(undone.version())?;
    assert_eq!(whole(&view, &redone, id, 192, 60).at(127, 30), red);
    Ok(())
}

#[test]
fn an_unchanged_look_publishes_no_grid() -> Result<()> {
    let (doc, id) = start()?;
    let before = doc.snapshot()?;
    let same = doc.edit(before.version(), |tx| {
        edit::update_look(tx, range(id, [0, 9], [0, 9]), |look| look.fill = None)
    })?;
    assert_eq!(table(same.model(), id)?, table(before.model(), id)?);
    let outside = doc.edit(same.version(), |tx| {
        edit::update_look(tx, range(id, [1_048_570, 1_048_577], [0, 1]), solid([0; 3]))
    });
    assert!(matches!(outside, Err(ModelError::InvalidRange(_))));
    Ok(())
}

#[test]
fn borders_lie_on_the_shared_edge_and_the_stronger_neighbor_wins() -> Result<()> {
    let (doc, id) = start()?;
    let before = doc.snapshot()?;
    let (blue, green) = ([0, 0, 250], [0, 150, 0]);
    let state = doc.edit(before.version(), |tx| {
        edit::set_borders(
            tx,
            range(id, [1, 2], [1, 2]),
            BorderEdit::outline(Some(line(1, LineStyle::Solid, blue))),
        )?;
        // The next cell brings its own wider line to the same edge.
        edit::configure(tx, id, |grid| {
            grid.update_look(1..2, 2..3, |look| {
                look.borders.left = Some(line(3, LineStyle::Solid, green));
            })
        })
    })?;
    let image = whole(&view(256, 80), &state, id, 256, 80);
    // The line of one pixel replaces the grid line of the cell before the edge.
    assert_eq!(image.at(63, 30), blue);
    assert_eq!(image.at(64, 30), [255; 3]);
    assert_eq!((image.at(90, 19), image.at(90, 39)), (blue, blue));
    assert_eq!((image.at(63, 19), image.at(63, 39)), (blue, blue));
    for x in 126..129 {
        assert_eq!(image.at(x, 30), green, "{x}");
    }
    assert_ne!(image.at(125, 30), green);
    assert_ne!(image.at(129, 30), green);
    // Redrawing the edge from the first cell removes the facing line.
    let next = doc.edit(state.version(), |tx| {
        edit::set_borders(
            tx,
            range(id, [1, 2], [1, 2]),
            BorderEdit {
                right: Some(None),
                ..BorderEdit::default()
            },
        )
    })?;
    assert_eq!(
        whole(&view(256, 80), &next, id, 256, 80).at(127, 30),
        GRID_LINE
    );
    Ok(())
}

#[test]
fn the_first_edges_of_the_sheet_stay_visible() -> Result<()> {
    let (doc, id) = start()?;
    let before = doc.snapshot()?;
    let black = line(1, LineStyle::Solid, [0; 3]);
    for rtl in [false, true] {
        let state = doc.edit(doc.snapshot()?.version(), |tx| {
            edit::configure(tx, id, |grid| {
                grid.rtl = rtl;
                Ok(())
            })?;
            edit::set_borders(
                tx,
                range(id, [0, 1], [0, 1]),
                BorderEdit::outline(Some(black)),
            )
        })?;
        let image = whole(&view(128, 40), &state, id, 128, 40);
        let (outer, inner) = if rtl { (127, 63) } else { (0, 63) };
        for x in [outer, inner] {
            assert_eq!(image.at(x, 10), [0; 3], "rtl={rtl} x={x}");
        }
        assert_eq!((image.at(outer, 0), image.at(outer, 19)), ([0; 3], [0; 3]));
    }
    assert!(table(before.model(), id)?.grid().is_none());
    Ok(())
}

#[test]
fn merged_cells_use_the_outer_cells_or_the_anchor_as_the_format_asks() -> Result<()> {
    let (doc, id) = start()?;
    let first = doc.snapshot()?;
    let black = line(1, LineStyle::Solid, [0; 3]);
    let merged = range(id, [0, 2], [1, 3]);
    let state = doc.edit(first.version(), |tx| {
        edit::merge(tx, merged)?;
        edit::update_look(tx, range(id, [0, 1], [1, 2]), solid([9, 99, 199]))?;
        edit::set_borders(tx, merged, BorderEdit::all(Some(black)))
    })?;
    let view = view(256, 60);
    let image = whole(&view, &state, id, 256, 60);
    for (x, y) in [
        (63, 10),
        (63, 30),
        (191, 10),
        (191, 30),
        (100, 39),
        (180, 39),
    ] {
        assert_eq!(image.at(x, y), [0; 3], "{x},{y}");
    }
    // No line crosses the merge, and its anchor's fill reaches every corner.
    for (x, y) in [(127, 10), (100, 19), (190, 38), (64, 1)] {
        assert_eq!(image.at(x, y), [9, 99, 199], "{x},{y}");
    }
    let anchored = doc.edit(state.version(), |tx| {
        let grid = table(tx.model(), id)?.with_anchor_borders(true).unwrap().0;
        edit::configure(tx, id, |target| {
            *target = grid;
            // The outer cells keep no line of their own.
            for (r, c) in [(0, 2), (1, 1), (1, 2)] {
                target.set_look(r..r + 1, c..c + 1, None)?;
            }
            Ok(())
        })
    })?;
    assert_eq!(whole(&view, &anchored, id, 256, 60).pixels, image.pixels);
    let recolored = doc.edit(anchored.version(), |tx| {
        edit::set_borders(
            tx,
            merged,
            BorderEdit {
                right: Some(Some(line(1, LineStyle::Solid, [255, 0, 0]))),
                ..BorderEdit::default()
            },
        )
    })?;
    let grid = table(recolored.model(), id)?.grid().unwrap();
    assert!(grid.anchor_borders);
    assert_eq!(
        whole(&view, &recolored, id, 256, 60).at(191, 30),
        [255, 0, 0]
    );
    Ok(())
}

fn decorated(doc: &Document, id: ObjectId) -> Result<Snapshot> {
    let stop = |offset, rgb| GradientStop { offset, rgb };
    let fills = [
        CellFill::Solid([10, 200, 90]),
        CellFill::Pattern {
            pattern: FillPattern::LightTrellis,
            ink: [200, 0, 0],
            paper: [240, 240, 100],
        },
        CellFill::Linear {
            angle: 30 * 60_000,
            stops: vec![stop(0, [0; 3]), stop(100_000, [250; 3])],
        },
        CellFill::Path {
            inner: [50_000; 4],
            stops: vec![stop(0, [250, 0, 0]), stop(100_000, [0, 0, 250])],
        },
    ];
    let styles = [
        LineStyle::Hair,
        LineStyle::Dotted,
        LineStyle::Dashed,
        LineStyle::DashDot,
        LineStyle::DashDotDot,
        LineStyle::SlantDashDot,
        LineStyle::Double,
        LineStyle::Solid,
    ];
    let before = doc.snapshot()?;
    doc.edit(before.version(), |tx| {
        let merged = Cell {
            row_span: 3,
            column_span: 2,
            ..Cell::default()
        };
        let mut sheet = table(tx.model(), id)?.clone();
        sheet.set(4, 1, merged).unwrap();
        tx.replace(id, eoc_model::Object::Table(sheet))?;
        for i in 0..40u32 {
            let at = range(id, [i % 8, i % 8 + 1], [i / 8, i / 8 + 1]);
            let fill = fills[i as usize % fills.len()].clone();
            edit::update_look(tx, at, |look| {
                look.fill = (i % 5 != 4).then(|| fill.clone());
                if i % 3 == 0 {
                    look.borders.down = Some(line(2, LineStyle::Dashed, [90, 0, 90]));
                    look.borders.up = Some(line(1, LineStyle::Solid, [0, 90, 90]));
                }
            })?;
            let line = line(
                1 + i % 3,
                styles[i as usize % styles.len()],
                [i as u8 * 6, 0, 60],
            );
            edit::set_borders(tx, at, BorderEdit::outline(Some(line)))?;
        }
        Ok(())
    })
}

#[test]
fn tiles_of_any_size_join_without_a_seam() -> Result<()> {
    let (doc, id) = start()?;
    let base = decorated(&doc, id)?;
    for (rtl, zoom, frozen) in [
        (false, 1., 0),
        (false, 1.37, 2),
        (true, 0.83, 1),
        (true, 2.5, 0),
    ] {
        let state = doc.edit(doc.snapshot()?.version(), |tx| {
            edit::configure(tx, id, |grid| {
                grid.rtl = rtl;
                grid.freeze(frozen, frozen)
            })
        })?;
        let mut view = GridView::new(230, 170, zoom, 1.).unwrap();
        view.scroll = Point::from_logical_px(37.3, 11.7).unwrap();
        view.selection = Some(Selection::new(table(state.model(), id)?, (1, 1), (1, 1)).unwrap());
        let full = whole(&view, &state, id, 230, 170);
        for size in [[1, 170], [230, 1], [7, 13], [64, 64]] {
            for y in (0..170).step_by(size[1]) {
                for x in (0..230).step_by(size[0]) {
                    let (x, y) = (x as u32, y as u32);
                    let area = DeviceRect {
                        x,
                        y,
                        width: (size[0] as u32).min(230 - x),
                        height: (size[1] as u32).min(170 - y),
                    };
                    let part = tile(&view, &state, id, area);
                    for dy in 0..area.height {
                        for dx in 0..area.width {
                            assert_eq!(
                                part.at(dx, dy),
                                full.at(x + dx, y + dy),
                                "rtl={rtl} zoom={zoom} {area:?}"
                            );
                        }
                    }
                }
            }
        }
    }
    assert!(table(base.model(), id)?.grid().is_some());
    Ok(())
}

#[test]
fn gradients_and_patterns_follow_the_cell_and_not_the_scroll_offset() -> Result<()> {
    let (doc, id) = start()?;
    let state = decorated(&doc, id)?;
    let mut view = view(200, 100);
    let still = whole(&view, &state, id, 200, 100);
    view.scroll = Point::from_logical_px(30., 20.).unwrap();
    let moved = whole(&view, &state, id, 200, 100);
    for y in 0..80 {
        for x in 0..170 {
            assert_eq!(moved.at(x, y), still.at(x + 30, y + 20), "{x},{y}");
        }
    }
    Ok(())
}

#[test]
fn formatted_empty_cells_and_whole_columns_print_but_whole_rows_do_not_extend_the_area()
-> Result<()> {
    let (doc, id) = start()?;
    let before = doc.snapshot()?;
    let state = doc.edit(before.version(), |tx| {
        edit::set_value(
            tx,
            CellAddress {
                table: id,
                row: 0,
                column: 0,
            },
            CellValue::Number(1.),
        )?;
        edit::update_look(tx, range(id, [2, 3], [3, 4]), solid([1, 2, 3]))?;
        edit::update_look(tx, range(id, [0, 1_048_576], [9, 10]), solid([1, 2, 3]))?;
        edit::update_look(tx, range(id, [50, 51], [0, 16_384]), solid([1, 2, 3]))?;
        set_settings(tx, id, SheetPrintSettings::default())
    })?;
    let plan = paginate(&state, id, 10).unwrap();
    assert_eq!(plan.pages().len(), 1);
    assert_eq!(
        (
            plan.pages()[0].rows.clone(),
            plan.pages()[0].columns.clone()
        ),
        (0..3, 0..10)
    );
    let scene = plan
        .scene(&state, 0, &Default::default(), |_, _| None)
        .unwrap();
    // The single cell and three rows of the column.
    assert_eq!(scene.areas.len(), 1 + 3);
    Ok(())
}

#[test]
fn moved_and_pasted_cells_carry_their_look() -> Result<()> {
    let (doc, id) = start()?;
    let look = CellLook {
        fill: Some(CellFill::Solid([4, 5, 6])),
        ..CellLook::default()
    };
    let state = doc.edit(doc.snapshot()?.version(), |tx| {
        edit::configure(tx, id, |grid| {
            grid.set_look(0..1, 0..1, Some(Arc::new(look.clone())))
        })
    })?;
    let target = CellAddress {
        table: id,
        row: 3,
        column: 2,
    };
    let options = eoc_table::organize::PasteOptions {
        paste: eoc_table::organize::Paste::Formats,
        transpose: false,
        skip_blanks: false,
    };
    let source = range(id, [0, 1], [0, 1]);
    let pasted = eoc_table::organize::paste_special(&doc, &state, source, target, options, 10)?;
    let grid = table(pasted.model(), id)?.grid().unwrap();
    assert_eq!(
        (grid.look(3, 2), grid.look(0, 0)),
        (Some(&look), Some(&look))
    );
    let moved = doc.edit(pasted.version(), |tx| {
        let to = CellAddress {
            table: id,
            row: 6,
            column: 5,
        };
        eoc_table::remap::move_range(tx, range(id, [3, 4], [2, 3]), to)
    })?;
    let grid = table(moved.model(), id)?.grid().unwrap();
    assert_eq!((grid.look(3, 2), grid.look(6, 5)), (None, Some(&look)));
    Ok(())
}
