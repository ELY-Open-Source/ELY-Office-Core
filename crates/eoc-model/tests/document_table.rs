use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BorderStyle, Cell, CellBorder, CellDirection, CellLayout, Document, Model, Object,
    PreferredWidth, RowLayout, Style, Table, TableError, TableLayout, VerticalAlign,
};

fn text(value: &str) -> Cell {
    Cell {
        text: value.into(),
        ..Cell::default()
    }
}

fn inner(value: &str) -> Table {
    let mut table = Table::new(1, 1).unwrap();
    table.set(0, 0, text(value)).unwrap();
    table
}

fn nested(entries: Vec<(u32, Table)>) -> CellLayout {
    CellLayout {
        nested: entries,
        ..CellLayout::default()
    }
}

fn at(key: (u32, u32), cell: CellLayout) -> TableLayout {
    TableLayout {
        cells: BTreeMap::from([(key, cell)]),
        ..TableLayout::default()
    }
}

fn border(style: BorderStyle, width_eighth_pt: u16, color: [u8; 3]) -> CellBorder {
    CellBorder {
        width_eighth_pt,
        style,
        color,
    }
}

fn appearance() -> CellLayout {
    CellLayout {
        horizontal: Some(Alignment::Center),
        vertical: VerticalAlign::Bottom,
        direction: CellDirection::TopToBottom,
        borders: [
            Some(border(BorderStyle::Single, 8, [1, 2, 3])),
            None,
            Some(border(BorderStyle::Double, 6, [4, 5, 6])),
            None,
        ],
        fill: Some([7, 8, 9]),
        ..CellLayout::default()
    }
}

#[test]
fn defaults_are_sparse_and_removal_only_affects_a_stored_anchor() -> Result<(), TableError> {
    let last = u32::MAX - 1;
    let mut table = Table::new(u32::MAX, u32::MAX)?;
    let original = table.clone();
    let mut empty = at((last, last), CellLayout::default());
    empty.rows.insert(last, RowLayout::default());
    table.set_document_layout(empty)?;
    assert_eq!(table, original);
    assert!(table.document_layout().is_none());
    table.set_document_layout(at((last, last), nested(vec![(1, inner("A"))])))?;
    let saved = table.clone();
    assert_eq!(table.remove(last, last), None);
    assert_eq!(table, saved);
    assert!(matches!(
        table.set(0, 0, Cell { row_span: u32::MAX, column_span: u32::MAX, ..Cell::default() }),
        Err(TableError::Overlap { other_row, other_column, .. }) if (other_row, other_column) == (last, last)
    ));
    assert_eq!(table, saved);
    table.set(last, last, text("B"))?;
    assert!(std::ptr::eq(
        table.document_layout().unwrap(),
        saved.document_layout().unwrap()
    ));
    assert_eq!(table.remove(last, last), Some(text("B")));
    assert_eq!(table, original);
    assert_eq!(
        saved.document_layout().unwrap().cells[&(last, last)].nested,
        [(1, inner("A"))]
    );
    assert_eq!(
        table.column_widths(600, &BTreeMap::new()),
        Err(TableError::ResourceLimit)
    );
    Ok(())
}

#[test]
fn invalid_layouts_and_shortened_text_leave_the_old_state_intact() -> Result<(), TableError> {
    let mut table = Table::new(2, 3)?;
    table.set(0, 0, text("A\nB\n"))?;
    table.merge(1, 0, 1, 2)?;
    let valid = at(
        (0, 0),
        nested(vec![(0, inner("A")), (3, inner("B")), (3, inner("C"))]),
    );
    table.set_document_layout(valid)?;
    let before = table.clone();
    let mut invalid_border = appearance();
    invalid_border.borders[1] = Some(border(BorderStyle::Dashed, 0, [0; 3]));
    for layout in [
        TableLayout {
            widths: vec![200, 300],
            ..TableLayout::default()
        },
        TableLayout {
            widths: vec![100, 0, 300, 400],
            ..TableLayout::default()
        },
        TableLayout {
            header_rows: 3,
            ..TableLayout::default()
        },
        TableLayout {
            rows: BTreeMap::from([(
                2,
                RowLayout {
                    keep_together: true,
                    ..RowLayout::default()
                },
            )]),
            ..TableLayout::default()
        },
        TableLayout {
            rows: BTreeMap::from([(
                0,
                RowLayout {
                    height: Some(0),
                    ..RowLayout::default()
                },
            )]),
            ..TableLayout::default()
        },
        TableLayout {
            rows: BTreeMap::from([(
                0,
                RowLayout {
                    exact: true,
                    ..RowLayout::default()
                },
            )]),
            ..TableLayout::default()
        },
        at((0, 3), appearance()),
        at((1, 1), appearance()),
        at((0, 0), invalid_border),
        at((0, 0), nested(vec![(4, inner("A"))])),
        at((0, 0), nested(vec![(2, inner("A")), (1, inner("B"))])),
    ] {
        assert!(table.set_document_layout(layout).is_err());
        assert_eq!(table, before);
    }
    assert_eq!(
        table.set(0, 0, text("B\nC")),
        Err(TableError::InvalidCell { row: 0, column: 0 })
    );
    assert_eq!(table, before);
    table.set(0, 0, text("X\nY\nZ"))?;
    assert_eq!(table.document_layout(), before.document_layout());
    table.set_document_layout(TableLayout::default())?;
    assert!(table.document_layout().is_none());
    Ok(())
}

#[test]
fn nesting_counts_the_root_and_rejects_foreign_cell_styles() -> Result<(), TableError> {
    let mut tree = inner("A");
    for _ in 1..16 {
        let mut parent = Table::new(1, 1)?;
        parent.set_document_layout(at((0, 0), nested(vec![(0, tree.clone()), (0, tree)])))?;
        tree = parent;
    }
    let mut parent = inner("B");
    let before = parent.clone();
    assert_eq!(
        parent.set_document_layout(at((0, 0), nested(vec![(1, tree)]))),
        Err(TableError::NestingLimit)
    );
    assert_eq!(parent, before);
    let style = Model::default().insert_style(Style::default()).unwrap();
    let mut child = inner("C");
    child.set(
        0,
        0,
        Cell {
            style: Some(style),
            ..text("D")
        },
    )?;
    assert_eq!(
        parent.set_document_layout(at((0, 0), nested(vec![(1, child)]))),
        Err(TableError::InvalidCell { row: 0, column: 0 })
    );
    assert_eq!(parent, before);
    Ok(())
}

#[test]
fn merge_rebases_nested_paragraphs_and_split_keeps_each_child_once() -> Result<(), TableError> {
    let mut table = Table::new(2, 3)?;
    table.set(0, 0, Cell::default())?;
    table.set(0, 1, text("A\nB"))?;
    table.set(0, 2, text("C"))?;
    table.set(1, 2, text("D"))?;
    let mut layout = at((0, 1), nested(vec![(0, inner("1")), (2, inner("2"))]));
    layout.cells.insert((0, 2), nested(vec![(0, inner("3"))]));
    layout.cells.insert((1, 0), nested(vec![(0, inner("4"))]));
    table.set_document_layout(layout)?;
    let before = table.clone();
    table.merge(0, 0, 2, 3)?;
    assert_eq!(table.cells().count(), 1);
    assert_eq!(
        table.cell(0, 0),
        Some(&Cell {
            row_span: 2,
            column_span: 3,
            ..text("A\nB\nC\n\nD")
        })
    );
    let expected = at(
        (0, 0),
        nested(vec![
            (0, inner("1")),
            (2, inner("2")),
            (2, inner("3")),
            (3, inner("4")),
        ]),
    );
    assert_eq!(table.document_layout(), Some(&expected));
    assert!(!table.is_anchor(1, 2));
    let merged = table.clone();
    assert!(table.split(1, 1).is_err());
    assert_eq!(table, merged);
    table.split(0, 0)?;
    assert!(table.is_anchor(1, 2));
    assert_eq!(table.cell(0, 0), Some(&text("A\nB\nC\n\nD")));
    assert_eq!(table.document_layout(), Some(&expected));
    assert_eq!(before.cell(0, 1), Some(&text("A\nB")));
    assert_eq!(before.document_layout().unwrap().cells.len(), 3);
    Ok(())
}

#[test]
fn partial_merges_and_incompatible_cell_styles_are_atomic() -> Result<(), TableError> {
    let mut table = Table::new(3, 4)?;
    table.set(1, 1, text("A"))?;
    table.merge(1, 1, 2, 2)?;
    let before = table.clone();
    for (row, column, height, width) in [(1, 1, 1, 3), (0, 0, 2, 2), (2, 2, 1, 2)] {
        assert!(matches!(
            table.merge(row, column, height, width),
            Err(TableError::Overlap { .. })
        ));
        assert_eq!(table, before);
    }
    table.set(1, 3, text("B"))?;
    let mut layout = at((1, 1), appearance());
    layout.cells.insert(
        (1, 3),
        CellLayout {
            direction: CellDirection::RightToLeft,
            ..appearance()
        },
    );
    table.set_document_layout(layout.clone())?;
    let before = table.clone();
    assert_eq!(
        table.merge(1, 1, 2, 3),
        Err(TableError::ContentLoss { row: 1, column: 3 })
    );
    assert_eq!(table, before);
    layout.cells.insert((1, 3), appearance());
    table.set_document_layout(layout)?;
    let style = Model::default().insert_style(Style::default()).unwrap();
    table.set(
        1,
        3,
        Cell {
            style: Some(style),
            ..text("B")
        },
    )?;
    let before = table.clone();
    assert!(matches!(
        table.merge(1, 1, 2, 3),
        Err(TableError::ContentLoss { .. })
    ));
    assert_eq!(table, before);
    table.set(1, 3, text("B"))?;
    table.merge(1, 1, 2, 3)?;
    assert_eq!(table.cell(1, 1).unwrap().text, "A\nB");
    assert_eq!(table.document_layout(), Some(&at((1, 1), appearance())));
    Ok(())
}

#[test]
fn row_and_column_edits_move_layout_with_merges_and_trim_header_rows() -> Result<(), TableError> {
    let mut table = Table::new(5, 4)?;
    table.set(0, 0, text("A"))?;
    table.set(
        1,
        1,
        Cell {
            row_span: 3,
            column_span: 2,
            ..text("B")
        },
    )?;
    table.set(4, 3, text("C"))?;
    let exact = RowLayout {
        height: Some(420),
        exact: true,
        keep_together: true,
        ..RowLayout::default()
    };
    let minimum = RowLayout {
        height: Some(360),
        ..RowLayout::default()
    };
    let anchor = CellLayout {
        nested: vec![(1, inner("D"))],
        ..appearance()
    };
    let initial = TableLayout {
        fixed: true,
        widths: vec![100, 200, 300, 400],
        header_rows: 2,
        rows: BTreeMap::from([(0, exact), (3, minimum)]),
        cells: BTreeMap::from([((1, 1), anchor.clone()), ((4, 0), appearance())]),
        ..TableLayout::default()
    };
    table.set_document_layout(initial.clone())?;
    let original = table.clone();
    table.insert_rows(2, 2)?;
    table.insert_columns(2, 2)?;
    let layout = table.document_layout().unwrap();
    assert_eq!(layout.header_rows, 2);
    assert_eq!(layout.rows[&5], minimum);
    assert_eq!(layout.cells[&(6, 0)], appearance());
    assert_eq!(layout.widths, [100, 200, 200, 200, 300, 400]);
    assert_eq!(
        table.cell(1, 1),
        Some(&Cell {
            row_span: 5,
            column_span: 4,
            ..text("B")
        })
    );
    assert_eq!(table.cell(6, 5), Some(&text("C")));
    table.insert_rows(1, 1)?;
    table.insert_columns(0, 1)?;
    let layout = table.document_layout().unwrap();
    assert_eq!(layout.header_rows, 3);
    assert_eq!(layout.cells[&(2, 2)], anchor);
    assert_eq!(layout.widths, [100, 100, 200, 200, 200, 300, 400]);
    table.delete_columns(0, 1)?;
    table.delete_rows(1, 1)?;
    table.delete_columns(2, 2)?;
    table.delete_rows(2, 2)?;
    assert_eq!(table, original);

    table.delete_rows(0, 2)?;
    table.delete_columns(0, 2)?;
    assert_eq!((table.rows(), table.columns()), (3, 2));
    assert_eq!(
        table.cell(0, 0),
        Some(&Cell {
            row_span: 2,
            ..text("B")
        })
    );
    assert_eq!(table.cell(2, 1), Some(&text("C")));
    assert!(!table.is_anchor(1, 0));
    let layout = table.document_layout().unwrap();
    assert!(layout.fixed);
    assert_eq!(layout.header_rows, 0);
    assert_eq!(layout.rows, BTreeMap::from([(1, minimum)]));
    assert_eq!(layout.widths, [300, 400]);
    assert_eq!(layout.cells, BTreeMap::from([((0, 0), anchor)]));
    table.delete_rows(0, 2)?;
    table.delete_columns(0, 1)?;
    assert_eq!(table.cell(0, 0), Some(&text("C")));
    assert!(table.document_layout().unwrap().cells.is_empty());
    assert!(table.document_layout().unwrap().rows.is_empty());
    assert_eq!(original.document_layout(), Some(&initial));
    Ok(())
}

#[test]
fn all_small_row_deletions_preserve_exactly_the_surviving_squares() -> Result<(), TableError> {
    for start in 0..5 {
        for end in start + 1..=5 {
            let mut source = Table::new(5, 1)?;
            source.set(
                start,
                0,
                Cell {
                    row_span: end - start,
                    ..text("A")
                },
            )?;
            source.set_document_layout(at((start, 0), appearance()))?;
            for first in 0..5 {
                for last in first + 1..=5 {
                    if first == 0 && last == 5 {
                        continue;
                    }
                    let surviving: Vec<_> = (0..5)
                        .filter(|r| !(first..last).contains(r))
                        .enumerate()
                        .filter(|(_, r)| (start..end).contains(r))
                        .map(|(r, _)| r as u32)
                        .collect();
                    let mut table = source.clone();
                    table.delete_rows(first, last - first)?;
                    if let Some(&r) = surviving.first() {
                        assert_eq!(
                            table.cell(r, 0),
                            Some(&Cell {
                                row_span: surviving.len() as u32,
                                ..text("A")
                            })
                        );
                        assert_eq!(table.document_layout(), Some(&at((r, 0), appearance())));
                        for row in 0..table.rows() {
                            assert_eq!(
                                table.is_anchor(row, 0),
                                row == r || !surviving.contains(&row)
                            );
                        }
                    } else {
                        assert!(table.document_layout().is_none());
                        assert_eq!(table.cells().count(), 0);
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn bounds_failures_do_not_modify_storage_or_layout() -> Result<(), TableError> {
    let mut table = Table::new(2, 2)?;
    table.set(0, 0, text("A"))?;
    table.set_document_layout(TableLayout {
        widths: vec![1200, 900],
        header_rows: 1,
        ..at((0, 0), appearance())
    })?;
    let saved = table.clone();
    assert!(matches!(
        table.delete_rows(0, 2),
        Err(TableError::EmptyTable { .. })
    ));
    assert!(matches!(
        table.delete_columns(1, 2),
        Err(TableError::OutOfBounds { .. })
    ));
    assert!(matches!(
        table.insert_rows(2, 0),
        Err(TableError::EmptySpan { .. })
    ));
    assert!(matches!(
        table.insert_columns(3, 1),
        Err(TableError::OutOfBounds { .. })
    ));
    assert!(matches!(
        table.insert_rows(0, u32::MAX),
        Err(TableError::Overflow { .. })
    ));
    assert_eq!(
        table.insert_columns(1, u32::MAX - 2),
        Err(TableError::ResourceLimit)
    );
    assert!(matches!(
        table.merge(1, 1, 0, 1),
        Err(TableError::EmptySpan { .. })
    ));
    assert!(matches!(
        table.merge(1, 1, 1, u32::MAX),
        Err(TableError::Overflow { .. })
    ));
    assert_eq!(table, saved);
    let mut sparse = Table::new(1, 1)?;
    sparse.insert_rows(1, u32::MAX - 1)?;
    sparse.insert_columns(1, u32::MAX - 1)?;
    sparse.merge(0, 0, u32::MAX, u32::MAX)?;
    assert_eq!(sparse.cells().count(), 1);
    sparse.delete_columns(0, u32::MAX - 1)?;
    sparse.delete_rows(0, u32::MAX - 1)?;
    assert_eq!(sparse.cell(0, 0), Some(&Cell::default()));
    assert!(sparse.document_layout().is_none());
    Ok(())
}

#[test]
fn fixed_widths_are_not_scaled_and_auto_widths_honor_crossing_span_constraints()
-> Result<(), TableError> {
    let mut table = Table::new(3, 3)?;
    table.merge(0, 0, 1, 2)?;
    table.merge(1, 1, 1, 2)?;
    let minimum = BTreeMap::from([((0, 0), 700), ((1, 1), 700), ((2, 0), 100), ((2, 2), 100)]);
    let mut layout = TableLayout {
        fixed: true,
        widths: vec![100, 200, 100],
        ..TableLayout::default()
    };
    table.set_document_layout(layout.clone())?;
    assert_eq!(table.column_widths(150, &minimum)?, [100, 200, 100]);
    assert_eq!(table.column_widths(1000, &minimum)?, [100, 200, 100]);
    layout.fixed = false;
    table.set_document_layout(layout)?;
    assert_eq!(table.column_widths(1000, &minimum)?, [250, 500, 250]);
    assert_eq!(table.column_widths(800, &minimum)?, [100, 600, 100]);
    assert_eq!(table.column_widths(700, &minimum)?, [100, 600, 100]);
    assert_eq!(
        table.column_widths(1000, &BTreeMap::from([((0, 1), 50)])),
        Err(TableError::InvalidCell { row: 0, column: 1 })
    );
    assert!(matches!(
        table.column_widths(1000, &BTreeMap::from([((3, 2), 50)])),
        Err(TableError::OutOfBounds { .. })
    ));
    assert_eq!(
        table.column_widths(0, &minimum),
        Err(TableError::InvalidLayout)
    );
    table.set_document_layout(TableLayout::default())?;
    assert_eq!(table.column_widths(100, &BTreeMap::new())?, [33, 34, 33]);
    assert_eq!(table.column_widths(1, &BTreeMap::new())?, [1, 1, 1]);
    table.set_document_layout(TableLayout {
        widths: vec![u32::MAX; 3],
        ..TableLayout::default()
    })?;
    let huge = BTreeMap::from([((2, 0), u32::MAX), ((2, 1), u32::MAX), ((2, 2), u32::MAX)]);
    assert_eq!(table.column_widths(u32::MAX, &huge)?, [u32::MAX; 3]);
    Ok(())
}

#[test]
fn border_weight_style_brightness_and_reading_order_break_ties() {
    let single = border(BorderStyle::Single, 6, [10, 5, 10]);
    let double = border(BorderStyle::Double, 2, [0; 3]);
    let thin = border(BorderStyle::Single, 5, [0; 3]);
    let dots = border(BorderStyle::Dotted, 8, [0; 3]);
    let dashes = border(BorderStyle::Dashed, 32, [0; 3]);
    assert_eq!(CellBorder::resolve(None, None), None);
    assert_eq!(CellBorder::resolve(None, Some(single)), Some(single));
    for (winner, other) in [
        (double, thin),
        (single, double),
        (dots, dashes),
        (thin, dashes),
        (
            single,
            CellBorder {
                color: [11, 5, 10],
                ..single
            },
        ),
        (
            single,
            CellBorder {
                color: [9, 5, 11],
                ..single
            },
        ),
        (
            single,
            CellBorder {
                color: [10, 6, 8],
                ..single
            },
        ),
    ] {
        assert_eq!(CellBorder::resolve(Some(winner), Some(other)), Some(winner));
        assert_eq!(CellBorder::resolve(Some(other), Some(winner)), Some(winner));
    }
    let wider = CellBorder {
        width_eighth_pt: 16,
        ..dots
    };
    assert_eq!(CellBorder::resolve(Some(wider), Some(dots)), Some(wider));
    assert_eq!(CellBorder::resolve(Some(dots), Some(wider)), Some(dots));
}

#[test]
fn layout_only_change_invalidates_the_document_table_and_undo_restores_the_old_snapshot() {
    let mut model = Model::default();
    let mut table = inner("A");
    let original = Object::Table(table.clone());
    let id = model.insert(original.clone()).unwrap();
    let doc = Document::new(model).unwrap();
    let base = doc.snapshot().unwrap();
    table
        .set_document_layout(TableLayout {
            header_rows: 1,
            ..at((0, 0), nested(vec![(1, inner("B"))]))
        })
        .unwrap();
    let expected = Object::Table(table);
    let changed = doc
        .edit(base.version(), |tx| tx.replace(id, expected.clone()))
        .unwrap();
    assert_eq!(base.model().object(id), Ok(&original));
    assert_eq!(changed.model().object(id), Ok(&expected));
    assert!(changed.changes().updated.contains(&id));
    assert!(changed.changes().invalidated.contains(&id));
    assert!(changed.changes().cells.is_empty());
    let undone = doc.undo(changed.version()).unwrap();
    assert_eq!(undone.model().object(id), Ok(&original));
    assert_eq!(
        doc.redo(undone.version()).unwrap().model().object(id),
        Ok(&expected)
    );
    assert_eq!(changed.model().object(id), Ok(&expected));
}

#[test]
fn uneven_rows_keep_their_gaps_when_rows_and_columns_change() -> Result<(), TableError> {
    let gaps = |before, after| RowLayout {
        before,
        after,
        ..RowLayout::default()
    };
    let mut table = Table::new(3, 4)?;
    let layout = TableLayout {
        rows: BTreeMap::from([(1, gaps(1, 0)), (2, gaps(0, 2))]),
        ..TableLayout::default()
    };
    table.set_document_layout(layout.clone())?;
    let original = table.clone();
    let columns = |table: &Table| -> Vec<_> {
        (0..table.rows())
            .map(|row| table.cell_columns(row))
            .collect()
    };
    assert_eq!(columns(&table), [0..4, 1..4, 0..2]);
    assert!(!table.is_anchor(1, 0) && table.is_anchor(1, 1) && !table.is_anchor(2, 2));
    assert_eq!(
        table.set(1, 0, text("A")),
        Err(TableError::InvalidCell { row: 1, column: 0 })
    );
    assert_eq!(
        table.merge(1, 1, 2, 2),
        Err(TableError::InvalidCell { row: 1, column: 1 })
    );
    assert_eq!(table, original);
    // A column beside the cells of a row belongs to it, one inside its gap does not.
    for (at, expected) in [
        (0, [0..5, 2..5, 0..3]),
        (1, [0..5, 1..5, 0..3]),
        (2, [0..5, 1..5, 0..3]),
        (3, [0..5, 1..5, 0..2]),
        (4, [0..5, 1..5, 0..2]),
    ] {
        table.insert_columns(at, 1)?;
        assert_eq!(columns(&table), expected, "{at}");
        table.delete_columns(at, 1)?;
        assert_eq!(table, original, "{at}");
    }
    table.insert_rows(2, 1)?;
    assert_eq!(columns(&table), [0..4, 1..4, 1..4, 0..2]);
    table.delete_rows(2, 1)?;
    assert_eq!(table, original);
    assert_eq!(table.delete_columns(0, 2), Err(TableError::InvalidLayout));
    table.delete_columns(0, 1)?;
    assert_eq!(columns(&table), [0..3, 0..3, 0..1]);
    for rows in [
        BTreeMap::from([(0, gaps(2, 2))]),
        BTreeMap::from([(0, gaps(0, 4))]),
    ] {
        let mut table = original.clone();
        let wrong = TableLayout {
            rows,
            ..TableLayout::default()
        };
        assert_eq!(
            table.set_document_layout(wrong),
            Err(TableError::InvalidLayout)
        );
    }
    let mut filled = Table::new(3, 4)?;
    filled.set(1, 0, text("A"))?;
    assert_eq!(
        filled.set_document_layout(layout),
        Err(TableError::InvalidCell { row: 1, column: 0 })
    );
    Ok(())
}

#[test]
fn columns_of_a_fixed_table_follow_their_widest_cell_like_in_word() -> Result<(), TableError> {
    let widths = |grid: &[u32], rows: &[&[(u32, u32)]]| -> Result<Vec<u32>, TableError> {
        let mut table = Table::new(rows.len() as u32, 3)?;
        let mut layout = TableLayout {
            fixed: true,
            widths: grid.to_vec(),
            ..TableLayout::default()
        };
        for (row, cells) in (0..).zip(rows) {
            let mut column = 0;
            for &(width, span) in *cells {
                if span > 1 {
                    table.merge(row, column, 1, span)?;
                }
                if width > 0 {
                    let cell = CellLayout {
                        preferred_width: Some(PreferredWidth::Twips(width)),
                        ..CellLayout::default()
                    };
                    layout.cells.insert((row, column), cell);
                }
                column += span;
            }
        }
        table.set_document_layout(layout)?;
        table.column_widths(9000, &BTreeMap::new())
    };
    let grid = [2000; 3];
    let single: [&[(u32, u32)]; 5] = [
        &[(1000, 1), (3000, 1), (1500, 1)],
        &[(1000, 1), (0, 1), (1500, 1)],
        &[(6000, 1), (6000, 1), (6000, 1)],
        &[(2500, 1), (1000, 1), (1200, 1)],
        &[(1000, 1), (1200, 1), (1500, 1)],
    ];
    // Word 16.0.20625
    assert_eq!(widths(&grid, &single[..1])?, [1000, 3000, 1500]);
    assert_eq!(widths(&[], &single[..1])?, [1000, 3000, 1500]);
    assert_eq!(widths(&grid, &single[1..2])?, [1000, 2000, 1500]);
    assert_eq!(widths(&grid, &single[2..3])?, [6000, 6000, 6000]);
    assert_eq!(widths(&grid, &[single[0], single[3]])?, [2500, 3000, 1500]);
    let wide: &[(u32, u32)] = &[(3000, 2), (1500, 1)];
    assert_eq!(widths(&grid, &[wide, single[4]])?, [1000, 2000, 1500]);
    Ok(())
}
