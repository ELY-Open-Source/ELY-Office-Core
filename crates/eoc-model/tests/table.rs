use eoc_model::{Cell, Table, TableError};

fn span(row_span: u32, column_span: u32) -> Cell {
    Cell {
        row_span,
        column_span,
        ..Cell::default()
    }
}

#[test]
fn dimensions_and_spans_must_be_positive() {
    for (rows, columns) in [(0, 0), (1, 0), (0, 1)] {
        assert_eq!(
            Table::new(rows, columns),
            Err(TableError::EmptyTable { rows, columns })
        );
    }
    let mut table = Table::new(3, 4).unwrap();
    assert_eq!((table.rows(), table.columns()), (3, 4));
    let cell = Cell::default();
    assert_eq!((cell.row_span, cell.column_span), (1, 1));
    assert!(cell.text.is_empty() && cell.style.is_none());
    table.set(1, 2, cell).unwrap();
    let before = table.clone();
    for invalid in [span(0, 1), span(1, 0), span(0, 0)] {
        assert_eq!(
            table.set(1, 2, invalid),
            Err(TableError::EmptySpan { row: 1, column: 2 })
        );
        assert_eq!(table, before);
    }
}

#[test]
fn rejected_resize_and_invalid_anchor_preserve_the_previous_cell() {
    let mut table = Table::new(3, 4).unwrap();
    table.set(1, 2, span(2, 2)).unwrap();
    let before = table.clone();
    for (row, column, cell) in [
        (1, 2, span(3, 1)),
        (1, 2, span(1, 3)),
        (3, 0, Cell::default()),
        (0, 4, Cell::default()),
    ] {
        assert_eq!(
            table.set(row, column, cell),
            Err(TableError::OutOfBounds { row, column })
        );
        assert_eq!(table, before);
    }
    for invalid in [span(u32::MAX, 1), span(1, u32::MAX)] {
        assert_eq!(
            table.set(1, 2, invalid),
            Err(TableError::Overflow { row: 1, column: 2 })
        );
        assert_eq!(table, before);
    }
}

#[test]
fn maximum_grid_and_merge_use_only_the_anchor() {
    let mut table = Table::new(u32::MAX, u32::MAX).unwrap();
    let last = u32::MAX - 1;
    table.set(last, last, Cell::default()).unwrap();
    assert_eq!(table.cells().count(), 1);
    let merged = span(u32::MAX, u32::MAX);
    assert_eq!(
        table.set(0, 0, merged.clone()),
        Err(TableError::Overlap {
            row: 0,
            column: 0,
            other_row: last,
            other_column: last,
        })
    );
    assert_eq!(table.remove(last, last), Some(Cell::default()));
    table.set(0, 0, merged.clone()).unwrap();
    assert_eq!(table.cells().collect::<Vec<_>>(), [((0, 0), &merged)]);
    assert_eq!(table.cell(last, last), None);
    assert_eq!(table.remove(last, last), None);
    assert_eq!(
        table.set(last, last, Cell::default()),
        Err(TableError::Overlap {
            row: last,
            column: last,
            other_row: 0,
            other_column: 0,
        })
    );
    assert_eq!(table.remove(0, 0), Some(merged));
    assert_eq!(table, Table::new(u32::MAX, u32::MAX).unwrap());
}

#[test]
fn replacing_the_anchor_frees_only_the_old_span() {
    let mut table = Table::new(3, 4).unwrap();
    table.set(1, 3, span(2, 1)).unwrap();
    table.set(0, 0, span(2, 3)).unwrap();
    let before = table.clone();
    assert_eq!(
        table.set(0, 0, span(2, 4)),
        Err(TableError::Overlap {
            row: 0,
            column: 0,
            other_row: 1,
            other_column: 3,
        })
    );
    assert_eq!(table, before);
    let replacement = Cell {
        text: "1250.00".into(),
        ..Cell::default()
    };
    table.set(0, 0, replacement.clone()).unwrap();
    table.set(0, 1, span(3, 2)).unwrap();
    assert_eq!(table.cell(0, 0), Some(&replacement));
    assert_eq!(table.cell(1, 3), Some(&span(2, 1)));
    let anchors: Vec<_> = table.cells().map(|(anchor, _)| anchor).collect();
    assert_eq!(anchors, [(0, 0), (0, 1), (1, 3)]);
}

#[test]
fn all_rectangle_pairs_match_occupied_squares_on_a_small_grid() {
    let mut rectangles = Vec::new();
    for row in 0..3 {
        for column in 0..3 {
            for height in 1..=3 - row {
                for width in 1..=3 - column {
                    let mut occupied = 0u16;
                    for r in row..row + height {
                        for c in column..column + width {
                            occupied |= 1 << (r * 3 + c);
                        }
                    }
                    rectangles.push((row, column, span(height, width), occupied));
                }
            }
        }
    }
    for &(r, c, ref first, squares) in &rectangles {
        let mut original = Table::new(3, 3).unwrap();
        original.set(r, c, first.clone()).unwrap();
        for &(row, column, ref second, covered) in &rectangles {
            let mut table = original.clone();
            let result = table.set(row, column, second.clone());
            if (row, column) != (r, c) && squares & covered != 0 {
                assert_eq!(
                    result,
                    Err(TableError::Overlap {
                        row,
                        column,
                        other_row: r,
                        other_column: c,
                    })
                );
                assert_eq!(table, original);
            } else {
                result.unwrap();
                assert_eq!(table.cell(row, column), Some(second));
                if (row, column) != (r, c) {
                    assert_eq!(table.cell(r, c), Some(first));
                }
            }
        }
    }
}
