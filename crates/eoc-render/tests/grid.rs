use eoc_model::{Cell, Table};
use eoc_render::{Grid, MAX_EMU, Point, Rect, RenderError};

fn span(row_span: u32, column_span: u32) -> Cell {
    Cell {
        row_span,
        column_span,
        ..Cell::default()
    }
}

#[test]
fn empty_cells_and_filled_cells_have_half_open_bounds() {
    let mut table = Table::new(2, 2).unwrap();
    table
        .set(
            0,
            0,
            Cell {
                text: "1".into(),
                ..Cell::default()
            },
        )
        .unwrap();
    let grid = Grid::new(&table, &[7, 11], &[13, 23]).unwrap();
    for (x, y, cell) in [
        (0.0, 0.0, (0, 0)),
        (12.99, 6.99, (0, 0)),
        (13.0, 0.0, (0, 1)),
        (0.0, 7.0, (1, 0)),
        (13.0, 7.0, (1, 1)),
        (35.99, 17.99, (1, 1)),
    ] {
        assert_eq!(grid.hit(Point { x, y }), Some(cell));
    }
    assert_eq!(
        grid.bounds(1, 1).unwrap(),
        Some(Rect {
            left: 13.0,
            top: 7.0,
            right: 36.0,
            bottom: 18.0,
        })
    );
    assert_eq!(grid.hit(Point { x: 36.0, y: 7.0 }), None);
    assert_eq!(grid.hit(Point { x: 13.0, y: 18.0 }), None);
    for outside in [-0.01, f64::NEG_INFINITY, f64::INFINITY, f64::NAN, f64::MAX] {
        assert_eq!(grid.hit(Point { x: outside, y: 0.0 }), None);
        assert_eq!(grid.hit(Point { x: 0.0, y: outside }), None);
    }
}

#[test]
fn hidden_runs_do_not_capture_points_at_shared_edges() {
    let table = Table::new(6, 6).unwrap();
    let grid = Grid::new(&table, &[0, 7, 0, 0, 11, 0], &[0, 0, 13, 0, 23, 0]).unwrap();
    assert_eq!(grid.hit(Point { x: 0.0, y: 0.0 }), Some((1, 2)));
    assert_eq!(grid.hit(Point { x: 13.0, y: 7.0 }), Some((4, 4)));
    assert_eq!(grid.hit(Point { x: 36.0, y: 0.0 }), None);
    assert_eq!(grid.hit(Point { x: 0.0, y: 18.0 }), None);
    for row in 0..6 {
        for column in 0..6 {
            assert_eq!(
                grid.bounds(row, column).unwrap().is_some(),
                [1, 4].contains(&row) && [2, 4].contains(&column)
            );
        }
    }
}

#[test]
fn hidden_anchor_keeps_ownership_across_hidden_rows_and_columns() {
    let mut table = Table::new(6, 6).unwrap();
    table.set(1, 1, span(4, 4)).unwrap();
    let grid = Grid::new(&table, &[5, 0, 10, 0, 11, 6], &[7, 0, 13, 0, 17, 8]).unwrap();
    for row in 1..5 {
        for column in 1..5 {
            assert_eq!(
                grid.bounds(row, column).unwrap(),
                Some(Rect {
                    left: 7.0,
                    top: 5.0,
                    right: 37.0,
                    bottom: 26.0,
                })
            );
        }
    }
    for x in [7.0, 20.0, 36.9] {
        for y in [5.0, 15.0, 25.9] {
            assert_eq!(grid.hit(Point { x, y }), Some((1, 1)));
        }
    }
    assert_eq!(grid.hit(Point { x: 37.0, y: 15.0 }), Some((4, 5)));
    assert_eq!(grid.hit(Point { x: 20.0, y: 26.0 }), Some((5, 4)));
}

#[test]
fn a_merge_with_no_visible_width_or_height_has_no_bounds() {
    let mut table = Table::new(4, 4).unwrap();
    table.set(0, 2, span(2, 2)).unwrap();
    table.set(2, 0, span(2, 2)).unwrap();
    let grid = Grid::new(&table, &[0, 0, 1, 2], &[0, 0, 1, 2]).unwrap();
    for (row, column) in [(0, 2), (1, 3), (2, 0), (3, 1)] {
        assert_eq!(grid.bounds(row, column).unwrap(), None);
    }
    assert_eq!(grid.hit(Point { x: 0.0, y: 0.0 }), Some((2, 2)));
    for (rows, columns) in [([0; 4], [1; 4]), ([1; 4], [0; 4])] {
        let hidden = Grid::new(&table, &rows, &columns).unwrap();
        assert_eq!(hidden.hit(Point { x: 0.0, y: 0.0 }), None);
        assert_eq!(hidden.bounds(3, 3).unwrap(), None);
    }
}

#[test]
fn long_merge_outlives_later_short_merges_without_owning_their_columns() {
    let mut table = Table::new(7, 5).unwrap();
    table.set(2, 0, span(1, 3)).unwrap();
    table.set(0, 3, span(6, 2)).unwrap();
    table.set(1, 0, span(1, 3)).unwrap();
    let grid = Grid::new(&table, &[1; 7], &[1; 5]).unwrap();
    assert_eq!(grid.hit(Point { x: 2.0, y: 2.0 }), Some((2, 0)));
    assert_eq!(grid.hit(Point { x: 2.0, y: 5.0 }), Some((5, 2)));
    assert_eq!(grid.hit(Point { x: 4.0, y: 5.0 }), Some((0, 3)));
    assert_eq!(grid.hit(Point { x: 4.0, y: 6.0 }), Some((6, 4)));
    assert_eq!(grid.bounds(5, 4), grid.bounds(0, 3));
}

#[test]
fn one_anchor_covers_more_than_four_billion_cells() {
    let size = 65_536;
    let mut table = Table::new(size, size).unwrap();
    table.set(0, 0, span(size, size)).unwrap();
    let sizes = vec![1; size as usize];
    let grid = Grid::new(&table, &sizes, &sizes).unwrap();
    assert_eq!(
        grid.hit(Point {
            x: 65535.5,
            y: 65535.5
        }),
        Some((0, 0))
    );
    assert_eq!(
        grid.bounds(size - 1, size - 1).unwrap(),
        Some(Rect {
            left: 0.0,
            top: 0.0,
            right: f64::from(size),
            bottom: f64::from(size),
        })
    );
}

#[test]
fn final_single_emu_cell_is_distinct_at_the_precision_limit() {
    let table = Table::new(2, 2).unwrap();
    let sizes = [MAX_EMU - 1, 1];
    let grid = Grid::new(&table, &sizes, &sizes).unwrap();
    let end = MAX_EMU as f64;
    let edge = end - 1.0;
    assert_eq!(
        grid.hit(Point {
            x: edge - 0.5,
            y: edge
        }),
        Some((1, 0))
    );
    assert_eq!(
        grid.hit(Point {
            x: edge,
            y: end - 0.5
        }),
        Some((1, 1))
    );
    assert_eq!(grid.hit(Point { x: end, y: edge }), None);
    assert_eq!(
        grid.bounds(1, 1).unwrap(),
        Some(Rect {
            left: edge,
            top: edge,
            right: end,
            bottom: end,
        })
    );
    for too_large in [[MAX_EMU, 1], [1, u64::MAX]] {
        assert_eq!(
            Grid::new(&table, &too_large, &sizes).unwrap_err(),
            RenderError::InvalidGeometry
        );
        assert_eq!(
            Grid::new(&table, &sizes, &too_large).unwrap_err(),
            RenderError::InvalidGeometry
        );
    }
}

#[test]
fn mismatched_dimensions_and_out_of_bounds_coordinates_are_errors() {
    let table = Table::new(1, 2).unwrap();
    assert_eq!(
        Grid::new(&table, &[], &[1, 1]).unwrap_err(),
        RenderError::InvalidGrid
    );
    assert_eq!(
        Grid::new(&table, &[1], &[1, 1, 1]).unwrap_err(),
        RenderError::InvalidGrid
    );
    let grid = Grid::new(&table, &[1], &[1, 1]).unwrap();
    for (row, column) in [(1, 0), (0, 2), (u32::MAX, u32::MAX)] {
        assert_eq!(grid.bounds(row, column), Err(RenderError::InvalidGrid));
    }
}
