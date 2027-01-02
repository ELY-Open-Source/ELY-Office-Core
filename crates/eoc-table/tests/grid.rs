use eoc_model::{
    Cell, CellAddress, CellDirection, Document, Model, Object, ObjectId, Snapshot, Table,
};
use eoc_render::{DevicePoint, DeviceRect, EMU_PER_LOGICAL_PX, Grid, Point, RenderError, Viewport};
use eoc_table::grid::{DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT, GridView, Selection};
use eoc_text::{Fonts, TextStyle};

const ROWS: u32 = 1_048_576;
const COLUMNS: u32 = 16_384;
const PIXEL: u64 = EMU_PER_LOGICAL_PX as u64;

fn snapshot(table: Table) -> Result<(Snapshot, ObjectId), RenderError> {
    let mut model = Model::default();
    let id = model.insert(Object::Table(table))?;
    Ok((Document::new(model)?.snapshot()?, id))
}

fn address(table: ObjectId, row: u32, column: u32) -> CellAddress {
    CellAddress { table, row, column }
}

fn merge(rows: u32, columns: u32) -> Cell {
    Cell {
        row_span: rows,
        column_span: columns,
        text: "EOC".into(),
        ..Cell::default()
    }
}

#[test]
fn separate_frozen_views_keep_their_own_selection_and_hit_the_far_corner() -> Result<(), RenderError>
{
    for rtl in [false, true] {
        let mut table = Table::new(ROWS, COLUMNS).unwrap();
        table.set(0, 0, merge(1, 1)).unwrap();
        table.set(ROWS - 2, COLUMNS - 2, merge(2, 2)).unwrap();
        let grid = table.grid_mut();
        grid.rtl = rtl;
        grid.freeze(1, 1).unwrap();
        grid.rows.set_default_size(Some(24 * PIXEL)).unwrap();
        grid.columns.set_default_size(Some(50 * PIXEL)).unwrap();
        grid.rows.set_hidden(100..ROWS - 5, true).unwrap();
        grid.columns
            .set_group(100..COLUMNS - 5, Some(true))
            .unwrap();
        grid.set_locked(ROWS - 2..ROWS, 0..COLUMNS, false).unwrap();
        grid.set_wrap(0..ROWS, COLUMNS - 2..COLUMNS, true).unwrap();
        grid.set_direction(
            ROWS - 2..ROWS,
            COLUMNS - 2..COLUMNS,
            CellDirection::BottomToTop,
        )
        .unwrap();
        let mut near = GridView::new(150, 72, 1., 1.)?;
        near.cell_limit = 9;
        near.prefetch = u32::MAX;
        near.selection = Some(Selection::new(&table, (0, 0), (0, 0))?);
        let mut far = near.clone();
        far.scroll = Point::from_logical_px(102. * 50., 102. * 24.)?;
        let corner = (ROWS - 1, COLUMNS - 1);
        far.selection = Some(Selection::new(&table, corner, corner)?);
        let (snapshot, sheet) = snapshot(table)?;
        let first = near.layout(&snapshot, sheet)?;
        let last = far.layout(&snapshot, sheet)?;
        let origin = address(sheet, 0, 0);
        let anchor = address(sheet, ROWS - 2, COLUMNS - 2);
        let trailing = DevicePoint {
            x: if rtl { 0.5 } else { 149.5 },
            y: 71.5,
        };
        let leading = DevicePoint {
            x: if rtl { 149.5 } else { 0.5 },
            y: 0.5,
        };
        assert_eq!(first.visible().len(), 9);
        assert_eq!(last.visible().len(), 6);
        assert_eq!(first.extent(), (105 * 50 * PIXEL, 105 * 24 * PIXEL));
        assert_eq!(last.extent(), first.extent());
        assert!(first.prefetched().is_empty() && last.prefetched().is_empty());
        assert_eq!(first.hit(leading)?, Some(origin));
        assert_eq!(last.hit(leading)?, Some(origin));
        assert_eq!(first.hit(trailing)?, Some(address(sheet, 2, 2)));
        assert_eq!(last.hit(trailing)?, Some(anchor));
        assert_eq!(
            first
                .visible()
                .iter()
                .filter(|cell| cell.selected)
                .map(|c| c.address)
                .collect::<Vec<_>>(),
            [origin]
        );
        let selected = last
            .visible()
            .iter()
            .filter(|cell| cell.selected)
            .collect::<Vec<_>>();
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].address, anchor);
        assert!(selected[0].wrap && !selected[0].locked);
        assert_eq!(selected[0].reading, Some(CellDirection::BottomToTop.into()));
        assert_eq!(
            selected[0].clip,
            DeviceRect {
                x: if rtl { 0 } else { 50 },
                y: 24,
                width: 100,
                height: 48
            }
        );
        assert_eq!(near.layout(&snapshot, sheet)?.visible(), first.visible());
    }
    Ok(())
}

#[test]
fn full_sheet_merge_is_clipped_to_four_frozen_panes_without_expanding_covered_cells()
-> Result<(), RenderError> {
    let mut table = Table::new(ROWS, COLUMNS).unwrap();
    table.set(0, 0, merge(ROWS, COLUMNS)).unwrap();
    table.grid_mut().freeze(1, 1).unwrap();
    let corner = (ROWS - 1, COLUMNS - 1);
    let mut view = GridView::new(128, 40, 1., 1.)?;
    view.selection = Some(Selection::new(&table, corner, corner)?);
    view.scroll = Point {
        x: (u64::from(COLUMNS - 2) * DEFAULT_COLUMN_WIDTH) as f64,
        y: (u64::from(ROWS - 2) * DEFAULT_ROW_HEIGHT) as f64,
    };
    view.cell_limit = 4;
    view.prefetch = u32::MAX;
    assert_eq!(table.allocated_blocks(), 1);
    let (snapshot, sheet) = snapshot(table)?;
    let layout = view.layout(&snapshot, sheet)?;
    assert_eq!(layout.visible().len(), 4);
    assert!(layout.prefetched().is_empty());
    let anchor = address(sheet, 0, 0);
    assert_eq!(layout.bounds(corner.0, corner.1)?, layout.bounds(0, 0)?);
    for cell in layout.visible() {
        assert_eq!(cell.address, anchor);
        assert!(cell.selected);
        assert_eq!((cell.clip.width, cell.clip.height), (64, 20));
        let p = DevicePoint {
            x: f64::from(cell.clip.x) + 63.5,
            y: f64::from(cell.clip.y) + 19.5,
        };
        assert_eq!(layout.hit(p)?, Some(anchor));
    }
    Ok(())
}

#[test]
fn last_four_cells_of_a_million_row_sheet_take_priority_over_prefetch() -> Result<(), RenderError> {
    let mut table = Table::new(ROWS, COLUMNS).unwrap();
    for (r, c) in [(0, 0), (ROWS - 3, COLUMNS - 3), (ROWS - 1, COLUMNS - 1)] {
        table.set(r, c, merge(1, 1)).unwrap();
    }
    let (snapshot, sheet) = snapshot(table)?;
    let mut view = GridView::new(128, 40, 1., 1.)?;
    view.scroll = Point {
        x: (u64::from(COLUMNS - 2) * DEFAULT_COLUMN_WIDTH) as f64,
        y: (u64::from(ROWS - 2) * DEFAULT_ROW_HEIGHT) as f64,
    };
    view.prefetch = u32::MAX;
    let layout = view.layout(&snapshot, sheet)?;
    assert_eq!(layout.version(), snapshot.version());
    assert_eq!(
        layout.extent(),
        (
            u64::from(COLUMNS) * DEFAULT_COLUMN_WIDTH,
            u64::from(ROWS) * DEFAULT_ROW_HEIGHT
        )
    );
    assert_eq!(layout.visible().len(), 4);
    assert_eq!(layout.prefetched(), [address(sheet, ROWS - 3, COLUMNS - 3)]);
    assert_eq!(
        layout.hit(DevicePoint { x: 127.5, y: 39.5 })?,
        Some(address(sheet, ROWS - 1, COLUMNS - 1))
    );
    assert_eq!(layout.hit(DevicePoint { x: 128., y: 39.5 })?, None);
    assert_eq!(
        layout.hit(DevicePoint {
            x: f64::NAN,
            y: 39.5
        }),
        Err(RenderError::InvalidGeometry)
    );
    view.cell_limit = 4;
    assert!(view.layout(&snapshot, sheet)?.prefetched().is_empty());
    view.cell_limit = 3;
    assert_eq!(
        view.layout(&snapshot, sheet).err(),
        Some(RenderError::ResourceLimit)
    );
    let tiny = GridView::new(128, 40, 0.0001, 1.)?;
    assert_eq!(
        tiny.layout(&snapshot, sheet).err(),
        Some(RenderError::ResourceLimit)
    );
    Ok(())
}

#[test]
fn hidden_merged_anchor_keeps_its_visible_remainder_and_lock() -> Result<(), RenderError> {
    let mut table = Table::new(ROWS, COLUMNS).unwrap();
    table.set(1, 1, merge(ROWS - 2, COLUMNS - 2)).unwrap();
    let grid = table.grid_mut();
    grid.rows.set_group(1..ROWS - 2, Some(true)).unwrap();
    grid.columns.set_hidden(1..COLUMNS - 2, true).unwrap();
    grid.set_locked(1..2, 1..2, false).unwrap();
    let mut view = GridView::new(192, 60, 1., 1.)?;
    view.selection = Some(Selection::new(
        &table,
        (ROWS - 2, COLUMNS - 2),
        (ROWS - 2, COLUMNS - 2),
    )?);
    let (snapshot, sheet) = snapshot(table)?;
    let layout = view.layout(&snapshot, sheet)?;
    assert_eq!(layout.visible().len(), 9);
    assert_eq!(layout.extent(), (192 * PIXEL, 60 * PIXEL));
    assert_eq!(layout.bounds(1, 1)?, layout.bounds(ROWS - 2, COLUMNS - 2)?);
    assert_eq!(layout.bounds(2, 0)?, None);
    assert_eq!(layout.bounds(0, 2)?, None);
    assert_eq!(
        layout.hit(DevicePoint { x: 70., y: 30. })?,
        Some(address(sheet, 1, 1))
    );
    let selected: Vec<_> = layout
        .visible()
        .iter()
        .filter(|cell| cell.selected)
        .collect();
    assert_eq!(selected.len(), 1);
    assert!(!selected[0].locked);
    assert_eq!(
        selected[0].clip,
        DeviceRect {
            x: 64,
            y: 20,
            width: 64,
            height: 20
        }
    );
    Ok(())
}

#[test]
fn reverse_selection_expands_again_when_an_earlier_merge_becomes_visible() -> Result<(), RenderError>
{
    let mut table = Table::new(8, 8).unwrap();
    table.set(1, 1, merge(2, 3)).unwrap();
    table.set(3, 2, merge(2, 4)).unwrap();
    let selection = Selection::new(&table, (4, 5), (4, 5))?.extend(&table, (2, 5))?;
    assert!(selection.contains(1, 1));
    assert!(!selection.contains(1, 0));
    assert_eq!(selection.anchor, (4, 5));
    assert_eq!(selection.focus, (2, 5));
    assert_eq!(
        selection.extend(&table, (8, 7)),
        Err(RenderError::InvalidSelection)
    );
    let (_, sheet) = snapshot(table)?;
    let range = selection.range(sheet);
    assert_eq!(
        (
            range.first_row,
            range.first_column,
            range.row_count,
            range.column_count
        ),
        (1, 1, 4, 5)
    );
    Ok(())
}

#[test]
fn merged_fragments_cross_frozen_seams_and_match_the_dense_grid_at_all_scales()
-> Result<(), RenderError> {
    for rtl in [false, true] {
        let mut table = Table::new(6, 8).unwrap();
        table.set(0, 0, merge(3, 4)).unwrap();
        let grid = table.grid_mut();
        grid.rtl = rtl;
        grid.freeze(1, 1).unwrap();
        grid.rows.set_size(0..6, Some(24 * PIXEL)).unwrap();
        grid.columns.set_size(0..8, Some(80 * PIXEL)).unwrap();
        let reference = Grid::new(&table, &[24 * PIXEL; 6], &[80 * PIXEL; 8])?;
        let (snapshot, sheet) = snapshot(table)?;
        for (zoom, scale) in [(1., 1.), (0.75, 1.25), (1.5, 1.25)] {
            let mut view = GridView::new(400, 120, zoom, scale)?;
            view.scroll = Point::from_logical_px(160., 24.)?;
            let viewport = Viewport::new(400, 120, zoom, scale)?
                .with_rtl(rtl)
                .with_scroll(view.scroll)?
                .with_frozen(Point::from_logical_px(80., 24.)?)?;
            let layout = view.layout(&snapshot, sheet)?;
            let anchor = address(sheet, 0, 0);
            assert_eq!(
                layout
                    .visible()
                    .iter()
                    .filter(|c| c.address == anchor)
                    .count(),
                4
            );
            for cell in layout.visible() {
                let clip = cell.clip;
                let center = DevicePoint {
                    x: f64::from(clip.x) + f64::from(clip.width) / 2.,
                    y: f64::from(clip.y) + f64::from(clip.height) / 2.,
                };
                assert_eq!(layout.hit(center)?, Some(cell.address));
            }
            for x in [0.5, 79.5, 80., 80.5, 159.5, 320., 399.5] {
                for y in [0.5, 23.5, 24., 24.5, 47.5, 119.5] {
                    let point = DevicePoint { x, y };
                    let expected = reference
                        .hit(viewport.unproject(point)?)
                        .map(|(r, c)| address(sheet, r, c));
                    assert_eq!(layout.hit(point)?, expected);
                }
            }
        }
    }
    Ok(())
}

#[test]
fn leading_and_trailing_split_panes_scroll_independently_in_both_directions()
-> Result<(), RenderError> {
    for rtl in [false, true] {
        let mut table = Table::new(20, 20).unwrap();
        let grid = table.grid_mut();
        grid.rtl = rtl;
        grid.split(64 * PIXEL, 20 * PIXEL).unwrap();
        let mut view = GridView::new(192, 80, 1., 1.)?;
        view.leading_scroll = Point::from_logical_px(64., 40.)?;
        view.scroll = Point::from_logical_px(256., 100.)?;
        let (snapshot, sheet) = snapshot(table)?;
        let layout = view.layout(&snapshot, sheet)?;
        for (x, column) in [(0.5, 1), (63.5, 1), (64., 4), (64.5, 4), (191.5, 5)] {
            for (y, row) in [(0.5, 2), (19.5, 2), (20., 5), (20.5, 5), (79.5, 7)] {
                let x = if rtl { 192. - x } else { x };
                assert_eq!(
                    layout.hit(DevicePoint { x, y })?,
                    Some(address(sheet, row, column))
                );
            }
        }
        assert_eq!(layout.visible().len(), 12);
    }
    Ok(())
}

#[test]
fn real_glyphs_wrap_rotate_and_clip_to_the_same_pixels_in_adjacent_tiles() -> Result<(), RenderError>
{
    let mut fonts = Fonts::default();
    fonts.add_embedded(
        include_bytes!("../../../tests/fixtures/fonts/Latn/font.ttf")
            .as_slice()
            .into(),
    )?;
    let style = TextStyle {
        families: vec!["EOC-Latn".into()],
        size_emu: 12 * EMU_PER_LOGICAL_PX,
        ..TextStyle::default()
    };
    let mut table = Table::new(2, 2).unwrap();
    for column in 0..2 {
        table
            .set(
                0,
                column,
                Cell {
                    text: "EOC EOC EOC".into(),
                    ..Cell::default()
                },
            )
            .unwrap();
        table.set(1, column, merge(1, 1)).unwrap();
    }
    let grid = table.grid_mut();
    grid.rows.set_size(0..2, Some(80 * PIXEL)).unwrap();
    grid.set_wrap(0..1, 0..1, true).unwrap();
    grid.set_direction(0..1, 1..2, CellDirection::RightToLeft)
        .unwrap();
    grid.set_direction(1..2, 0..1, CellDirection::TopToBottom)
        .unwrap();
    grid.set_direction(1..2, 1..2, CellDirection::BottomToTop)
        .unwrap();
    let mut view = GridView::new(128, 160, 1., 1.)?;
    view.selection = Some(Selection::new(&table, (1, 0), (1, 0))?);
    let (snapshot, sheet) = snapshot(table)?;
    let layout = view.layout(&snapshot, sheet)?;
    assert!(layout.text(0, &mut fonts, &style)?.unwrap().lines.len() > 1);
    assert_eq!(layout.text(1, &mut fonts, &style)?.unwrap().lines.len(), 1);
    let area = DeviceRect {
        x: 0,
        y: 0,
        width: 128,
        height: 160,
    };
    let limit = 128 * 160 * 4;
    assert_eq!(
        layout.paint(&mut fonts, &style, area, limit - 1).err(),
        Some(RenderError::ResourceLimit)
    );
    let full = layout.paint(&mut fonts, &style, area, limit)?;
    assert_eq!(full.version(), snapshot.version());
    let mut ink = [0; 4];
    for (i, [r, g, b, a]) in full.pixels().as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(*a, 255);
        if *r < 90 && *g < 90 && *b < 90 {
            ink[(i / 128 / 80) * 2 + (i % 128) / 64] += 1;
        }
    }
    assert!(ink.iter().all(|&v| v > 10));
    for (x, width) in [(0, 64), (64, 64)] {
        let tile = layout.paint(&mut fonts, &style, DeviceRect { x, width, ..area }, limit)?;
        assert_eq!(tile.area().x, x);
        for (row, pixels) in tile.pixels().chunks_exact(tile.stride()).enumerate() {
            let start = row * full.stride() + x as usize * 4;
            assert_eq!(pixels, &full.pixels()[start..start + tile.stride()]);
        }
    }
    Ok(())
}
