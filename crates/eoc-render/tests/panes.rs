use eoc_model::{Cell, Table};
use eoc_render::{DevicePoint, EMU_PER_LOGICAL_PX, Grid, Point, Viewport};

const HEIGHT: u64 = 24 * EMU_PER_LOGICAL_PX as u64;
const WIDTH: u64 = 80 * EMU_PER_LOGICAL_PX as u64;

fn px(x: f64, y: f64) -> Point {
    Point::from_logical_px(x, y).unwrap()
}

fn span(row_span: u32, column_span: u32) -> Cell {
    Cell {
        row_span,
        column_span,
        ..Cell::default()
    }
}

fn panes(width: u32, height: u32, zoom: f64, scale: f64, rtl: bool) -> Viewport {
    Viewport::new(width, height, zoom, scale)
        .unwrap()
        .with_frozen(px(80.0, 24.0))
        .unwrap()
        .with_scroll(px(160.0, 24.0))
        .unwrap()
        .with_rtl(rtl)
}

fn hit(grid: &Grid, view: Viewport, x: f64, y: f64) -> Option<(u32, u32)> {
    grid.hit(view.unproject(DevicePoint { x, y }).unwrap())
}

fn check_selection(grid: &Grid, view: Viewport, cell: (u32, u32), edges: [f64; 4]) {
    let bounds = grid.bounds(cell.0, cell.1).unwrap().unwrap();
    let actual = view.project_rect(bounds).unwrap().unwrap();
    let [left, top, right, bottom] = edges;
    let expected = [(left, top), (right, top), (right, bottom), (left, bottom)];
    assert_eq!(actual, expected.map(|(x, y)| DevicePoint { x, y }));
}

#[test]
fn frozen_b2_replay_hits_a1_d1_a3_d3_and_projects_their_shared_edges() {
    let table = Table::new(6, 8).unwrap();
    let grid = Grid::new(&table, &[HEIGHT; 6], &[WIDTH; 8]).unwrap();
    let view = panes(400, 120, 1.0, 1.0, true);
    for (x, y, cell, edges) in [
        (360.0, 12.0, (0, 0), [400.0, 0.0, 320.0, 24.0]),
        (280.0, 12.0, (0, 3), [320.0, 0.0, 240.0, 24.0]),
        (360.0, 36.0, (2, 0), [400.0, 24.0, 320.0, 48.0]),
        (280.0, 36.0, (2, 3), [320.0, 24.0, 240.0, 48.0]),
    ] {
        assert_eq!(hit(&grid, view, x, y), Some(cell));
        check_selection(&grid, view, cell, edges);
    }
    assert_eq!(
        view.project(px(280.0, 60.0)).unwrap(),
        Some(DevicePoint { x: 280.0, y: 36.0 })
    );
}

#[test]
fn zoom_and_system_scale_apply_to_frozen_and_scrolling_cells_in_both_directions() {
    let table = Table::new(6, 8).unwrap();
    let grid = Grid::new(&table, &[HEIGHT; 6], &[WIDTH; 8]).unwrap();
    for (rtl, a, d, edges) in [
        (false, 75.0, 225.0, [150.0, 45.0, 300.0, 90.0]),
        (true, 675.0, 525.0, [600.0, 45.0, 450.0, 90.0]),
    ] {
        let view = panes(750, 225, 1.5, 1.25, rtl);
        assert_eq!(hit(&grid, view, a, 22.5), Some((0, 0)));
        assert_eq!(hit(&grid, view, d, 22.5), Some((0, 3)));
        assert_eq!(hit(&grid, view, a, 67.5), Some((2, 0)));
        assert_eq!(hit(&grid, view, d, 67.5), Some((2, 3)));
        check_selection(&grid, view, (2, 3), edges);
    }
}

#[test]
fn exact_frozen_edges_belong_to_the_scrolled_pane() {
    let table = Table::new(6, 8).unwrap();
    let grid = Grid::new(&table, &[HEIGHT; 6], &[WIDTH; 8]).unwrap();
    for (rtl, x) in [(false, 80.0_f64), (true, 320.0_f64)] {
        let view = panes(400, 120, 1.0, 1.0, rtl);
        let fixed = if rtl { x.next_up() } else { x.next_down() };
        let scrolled = if rtl { x.next_down() } else { x.next_up() };
        let y = 24.0_f64;
        for (x, column) in [(fixed, 0), (x, 3), (scrolled, 3)] {
            for (y, row) in [(y.next_down(), 0), (y, 2), (y.next_up(), 2)] {
                assert_eq!(hit(&grid, view, x, y), Some((row, column)));
            }
        }
        assert_eq!(
            view.project(px(240.0, 48.0)).unwrap(),
            Some(DevicePoint { x, y })
        );
        for point in [
            px(80.0, 12.0),
            px(239.99, 12.0),
            px(40.0, 24.0),
            px(40.0, 47.99),
        ] {
            assert_eq!(view.project(point).unwrap(), None);
        }
    }
}

#[test]
fn one_merge_crosses_all_four_panes_without_occupying_adjacent_cells() {
    let mut table = Table::new(6, 8).unwrap();
    table.set(0, 0, span(3, 4)).unwrap();
    let grid = Grid::new(&table, &[HEIGHT; 6], &[WIDTH; 8]).unwrap();
    let view = panes(400, 120, 1.0, 1.0, true);
    for x in [360.0, 320.0, 280.0] {
        for y in [12.0, 24.0, 36.0] {
            assert_eq!(hit(&grid, view, x, y), Some((0, 0)));
        }
    }
    check_selection(&grid, view, (2, 3), [400.0, 0.0, 240.0, 48.0]);
    assert_eq!(hit(&grid, view, 240.0, 36.0), Some((2, 4)));
    assert_eq!(hit(&grid, view, 280.0, 48.0), Some((3, 3)));
}

#[test]
fn hidden_b2_anchor_remains_addressable_through_the_visible_part_of_e4() {
    let mut table = Table::new(6, 8).unwrap();
    table.set(1, 1, span(3, 4)).unwrap();
    let mut rows = [HEIGHT; 6];
    let mut columns = [WIDTH; 8];
    rows[1] = 0;
    columns[1] = 0;
    let grid = Grid::new(&table, &rows, &columns).unwrap();
    let view = panes(400, 120, 1.0, 1.0, true);
    assert_eq!(grid.bounds(1, 0).unwrap(), None);
    assert_eq!(grid.bounds(0, 1).unwrap(), None);
    assert_eq!(view.project(px(80.0, 24.0)).unwrap(), None);
    assert_eq!(hit(&grid, view, 280.0, 12.0), Some((0, 4)));
    assert_eq!(hit(&grid, view, 360.0, 36.0), Some((3, 0)));
    assert_eq!(hit(&grid, view, 280.0, 36.0), Some((1, 1)));
    check_selection(&grid, view, (1, 1), [320.0, 24.0, 240.0, 48.0]);
}

#[test]
fn merges_entirely_behind_either_frozen_strip_cannot_receive_hits() {
    let mut table = Table::new(6, 8).unwrap();
    let covered = [(0, 1), (1, 1), (1, 3)];
    for (row, column) in covered {
        table.set(row, column, span(1, 2)).unwrap();
    }
    let grid = Grid::new(&table, &[HEIGHT; 6], &[WIDTH; 8]).unwrap();
    let view = panes(400, 120, 1.0, 1.0, false);
    for (row, column) in covered {
        let bounds = grid.bounds(row, column).unwrap().unwrap();
        assert_eq!(view.project_rect(bounds).unwrap(), None);
    }
    for x in 0..400 {
        for y in 0..120 {
            let row = [0, 2, 3, 4, 5][y as usize / 24];
            let column = [0, 3, 4, 5, 6][x as usize / 80];
            assert_eq!(
                hit(&grid, view, f64::from(x), f64::from(y)),
                Some((row, column))
            );
        }
    }
}
