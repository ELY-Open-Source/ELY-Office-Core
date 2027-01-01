use eoc_model::{Cell, CellDirection, GridPanes, Model, Table, TableError, WorksheetGrid};

const ROWS: u32 = 1_048_576;
const COLUMNS: u32 = 16_384;

#[test]
fn xfd_insertions_keep_continuous_formatting_on_both_sides_of_an_override() -> Result<(), TableError>
{
    let style = Model::default().insert_style(Default::default()).unwrap();
    let (r, c) = (ROWS - 2, COLUMNS - 2);
    for by_row in [true, false] {
        let mut table = Table::new(ROWS - 1, COLUMNS - 1)?;
        table.set(
            r,
            c,
            Cell {
                style: Some(style),
                ..Cell::default()
            },
        )?;
        let grid = table.grid_mut();
        grid.rows.set_default_size(Some(3000))?;
        grid.columns.set_default_size(Some(7000))?;
        grid.rows.set_size(r..r + 1, Some(4100))?;
        grid.columns.set_size(c..c + 1, Some(9100))?;
        grid.rows.set_hidden(1..r, true)?;
        grid.columns.set_group(1..c, Some(true))?;
        let regions = if by_row {
            [(0..r, 0..c + 1), (r..r + 1, 0..c)]
        } else {
            [(0..r + 1, 0..c), (0..r, c..c + 1)]
        };
        for (rows, columns) in regions {
            grid.set_locked(rows.clone(), columns.clone(), false)?;
            grid.set_concealed(rows.clone(), columns.clone(), true)?;
            grid.set_wrap(rows.clone(), columns.clone(), true)?;
            grid.set_direction(rows, columns, CellDirection::RightToLeft)?;
        }
        grid.set_direction(r..r + 1, c..c + 1, CellDirection::BottomToTop)?;
        let before = table.clone();
        table.insert_rows(r, 1)?;
        table.insert_columns(c, 1)?;
        assert_eq!((table.rows(), table.columns()), (ROWS, COLUMNS));
        assert_eq!(table.allocated_blocks(), 1);
        assert_eq!(
            table.formatted_cells().collect::<Vec<_>>(),
            [(ROWS - 1, COLUMNS - 1)]
        );
        assert_eq!(
            table.cell(ROWS - 1, COLUMNS - 1).unwrap().style,
            Some(style)
        );
        let grid = table.grid().unwrap();
        assert_eq!(grid.rows.size(r), Some(3000));
        assert_eq!(grid.rows.size(ROWS - 1), Some(4100));
        assert_eq!(grid.columns.size(c), Some(7000));
        assert_eq!(grid.columns.size(COLUMNS - 1), Some(9100));
        assert!(grid.rows.is_hidden(r - 1) && !grid.rows.is_hidden(r));
        assert!(grid.columns.is_hidden(c - 1) && !grid.columns.is_hidden(c));
        for (row, column) in [
            (0, c),
            (r, 0),
            (r - 1, c),
            (r, c - 1),
            (r + 1, 0),
            (0, c + 1),
        ] {
            assert!(!grid.is_locked(row, column));
            assert!(grid.is_concealed(row, column));
            assert!(grid.is_wrapped(row, column));
            assert_eq!(grid.direction(row, column), CellDirection::RightToLeft);
        }
        for (row, column) in [(r, c), (r + 1, c), (r, c + 1), (r + 1, c + 1)] {
            assert!(grid.is_locked(row, column));
            assert!(!grid.is_concealed(row, column));
            assert!(!grid.is_wrapped(row, column));
            let expected = if row > r && column > c {
                CellDirection::BottomToTop
            } else {
                CellDirection::LeftToRight
            };
            assert_eq!(grid.direction(row, column), expected);
        }
        assert_eq!(grid.unlocked().count(), 2);
        assert_eq!(grid.wrapped().count(), 2);
        assert_eq!(grid.directions().count(), 3);
        table.delete_columns(c, 1)?;
        table.delete_rows(r, 1)?;
        assert_eq!(table, before);
    }
    Ok(())
}

#[test]
fn whole_column_formats_support_point_overrides_without_allocating_cells() -> Result<(), TableError>
{
    let mut table = Table::new(ROWS, COLUMNS)?;
    let grid = table.grid_mut();
    for c in (0..COLUMNS).step_by(2) {
        grid.set_wrap(0..ROWS, c..c + 1, true)?;
        grid.set_locked(0..ROWS, c..c + 1, false)?;
        grid.set_direction(0..ROWS, c..c + 1, CellDirection::TopToBottom)?;
    }
    assert_eq!(grid.wrapped().count(), COLUMNS as usize / 2);
    grid.set_wrap(ROWS - 1..ROWS, 0..COLUMNS, true)?;
    grid.set_locked(ROWS - 1..ROWS, 0..COLUMNS, false)?;
    grid.set_direction(ROWS - 1..ROWS, 0..COLUMNS, CellDirection::RightToLeft)?;
    for c in 0..COLUMNS {
        assert_eq!(grid.is_wrapped(ROWS - 2, c), c % 2 == 0);
        assert_eq!(grid.is_locked(ROWS - 2, c), c % 2 != 0);
        assert_eq!(
            grid.direction(ROWS - 2, c),
            if c % 2 == 0 {
                CellDirection::TopToBottom
            } else {
                CellDirection::LeftToRight
            }
        );
        assert!(grid.is_wrapped(ROWS - 1, c));
        assert!(!grid.is_locked(ROWS - 1, c));
        assert_eq!(grid.direction(ROWS - 1, c), CellDirection::RightToLeft);
    }
    grid.set_wrap(ROWS - 1..ROWS, COLUMNS - 1..COLUMNS, false)?;
    grid.set_locked(ROWS - 1..ROWS, COLUMNS - 1..COLUMNS, true)?;
    grid.set_direction(
        ROWS - 1..ROWS,
        COLUMNS - 1..COLUMNS,
        CellDirection::LeftToRight,
    )?;
    assert!(!grid.is_wrapped(ROWS - 1, COLUMNS - 1));
    assert!(grid.is_locked(ROWS - 1, COLUMNS - 1));
    assert_eq!(
        grid.direction(ROWS - 1, COLUMNS - 1),
        CellDirection::LeftToRight
    );
    assert!(grid.is_wrapped(ROWS - 1, COLUMNS - 2));
    assert_eq!(table.allocated_blocks(), 0);
    assert_eq!(table.formatted_cells().count(), 0);
    Ok(())
}

#[test]
fn sparse_outline_visibility_tracks_expansion_removal_and_projection() -> Result<(), TableError> {
    let mut grid = WorksheetGrid::default();
    let tracks = &mut grid.rows;
    for start in (0..ROWS).step_by(128) {
        tracks.set_group(start..start + 64, Some(start % 256 != 0))?;
    }
    let saved = tracks.clone();
    tracks.set_group(0..ROWS, Some(true))?;
    assert!(tracks.is_hidden(0) && tracks.is_hidden(ROWS - 1));
    tracks.set_group(0..ROWS, Some(false))?;
    for start in (0..ROWS).step_by(128) {
        assert_eq!(tracks.is_hidden(start), start % 256 != 0);
        assert_eq!(tracks.is_hidden(start + 63), start % 256 != 0);
        assert!(!tracks.is_hidden(start + 64));
    }
    tracks.set_group(0..ROWS, None)?;
    assert_eq!(*tracks, saved);
    assert_eq!(
        tracks.set_group(ROWS - 100..ROWS, Some(true)),
        Err(TableError::InvalidLayout)
    );
    assert_eq!(*tracks, saved);
    let projected = grid.resized(true, 0, ROWS - 128, false)?;
    projected.validate(128, 1)?;
    assert_eq!(projected.rows.groups().collect::<Vec<_>>(), [(0..64, true)]);
    assert!(projected.rows.is_hidden(63));
    assert!(!projected.rows.is_hidden(64));
    Ok(())
}

#[test]
fn million_row_locks_and_independent_formatting_are_rectangles_not_cell_lists()
-> Result<(), TableError> {
    let mut table = Table::new(1_048_576, 16_384)?;
    let grid = table.grid_mut();
    let rows = 0..1_048_576;
    let columns = 0..16_384;
    assert!(grid.is_locked(0, 0));
    grid.set_locked(rows.clone(), columns.clone(), false)?;
    grid.set_wrap(1..1_048_576, 2..16_384, true)?;
    grid.set_direction(40..50, 30..40, CellDirection::BottomToTop)?;
    grid.set_locked(40..50, 30..40, true)?;
    assert_eq!(grid.unlocked().count(), 4);
    assert_eq!(grid.wrapped().count(), 1);
    assert_eq!(grid.directions().count(), 1);
    assert!(grid.is_locked(40, 30) && grid.is_wrapped(40, 30));
    assert_eq!(grid.direction(49, 39), CellDirection::BottomToTop);
    assert_eq!(grid.direction(50, 39), CellDirection::LeftToRight);
    assert!(!grid.is_locked(1_048_575, 16_383));
    let area: u64 = grid
        .unlocked()
        .map(|(r, c)| u64::from(r.end - r.start) * u64::from(c.end - c.start))
        .sum();
    assert_eq!(area, 1_048_576_u64 * 16_384 - 100);
    let before = grid.clone();
    assert_eq!(
        grid.set_wrap(7..7, 0..1, true),
        Err(TableError::EmptySpan { row: 7, column: 0 })
    );
    assert_eq!(
        grid.validate(1_048_575, 16_384),
        Err(TableError::InvalidLayout)
    );
    assert_eq!(grid, &before);
    grid.set_locked(40..50, 30..40, false)?;
    assert_eq!(
        grid.unlocked().collect::<Vec<_>>(),
        [(rows.clone(), columns.clone())]
    );
    grid.set_locked(rows.clone(), columns.clone(), true)?;
    grid.set_wrap(rows.clone(), columns.clone(), false)?;
    grid.set_direction(rows, columns, CellDirection::LeftToRight)?;
    assert_eq!(*grid, WorksheetGrid::default());
    assert_eq!(table.cells().count(), 0);
    Ok(())
}

#[test]
fn nested_outlines_keep_manual_hiding_and_remember_sizes_when_expanded() -> Result<(), TableError> {
    let mut grid = WorksheetGrid::default();
    let tracks = &mut grid.rows;
    tracks.set_size(2..14, Some(900))?;
    tracks.set_size(5..10, Some(300))?;
    tracks.set_size(7..9, None)?;
    assert_eq!(
        tracks.sizes().collect::<Vec<_>>(),
        [(2..5, 900), (5..7, 300), (9..10, 300), (10..14, 900)]
    );
    tracks.set_size(5..10, Some(900))?;
    assert_eq!(tracks.sizes().collect::<Vec<_>>(), [(2..14, 900)]);
    tracks.set_hidden(4..8, true)?;
    tracks.set_hidden(6..7, false)?;
    tracks.set_group(2..12, Some(true))?;
    tracks.set_group(6..9, Some(true))?;
    assert_eq!(tracks.hidden().collect::<Vec<_>>(), [4..6, 7..8]);
    let saved = tracks.clone();
    assert_eq!(
        tracks.set_size(4..5, Some(0)),
        Err(TableError::InvalidLayout)
    );
    assert_eq!(
        tracks.set_group(3..8, Some(true)),
        Err(TableError::InvalidLayout)
    );
    assert_eq!(*tracks, saved);
    assert!(tracks.is_hidden(2));
    tracks.set_group(2..12, Some(false))?;
    assert!(!tracks.is_hidden(2));
    assert!(tracks.is_hidden(6));
    tracks.set_group(6..9, None)?;
    assert!(!tracks.is_hidden(6));
    assert!(tracks.is_hidden(7));
    assert_eq!(tracks.size(7), Some(900));
    Ok(())
}

#[test]
fn insertion_and_deletion_map_all_metadata_and_keep_old_table_snapshots_unchanged()
-> Result<(), TableError> {
    let mut table = Table::new(24, 20)?;
    let grid = table.grid_mut();
    grid.freeze(5, 3)?;
    grid.rtl = true;
    grid.rows.set_size(3..7, Some(3000))?;
    grid.rows.set_group(2..8, Some(true))?;
    grid.columns.set_hidden(4..9, true)?;
    grid.set_locked(1..8, 3..8, false)?;
    grid.set_direction(3..5, 4..9, CellDirection::RightToLeft)?;
    grid.set_wrap(1..7, 0..2, true)?;
    let old = table.clone();
    table.insert_rows(4, 2)?;
    table.insert_columns(3, 3)?;
    let grid = table.grid().unwrap();
    assert_eq!(
        grid.panes(),
        GridPanes::Frozen {
            rows: 7,
            columns: 3
        }
    );
    assert_eq!(grid.rows.sizes().next(), Some((3..9, 3000)));
    assert_eq!(grid.rows.groups().next(), Some((2..10, true)));
    assert_eq!(grid.columns.hidden().next(), Some(7..12));
    assert_eq!(grid.unlocked().next(), Some((1..10, 6..11)));
    assert_eq!(
        grid.directions().next(),
        Some((3..7, 7..12, CellDirection::RightToLeft))
    );
    assert_eq!(grid.wrapped().next(), Some((1..9, 0..2)));
    assert_eq!(
        old.grid().unwrap().panes(),
        GridPanes::Frozen {
            rows: 5,
            columns: 3
        }
    );
    table.delete_rows(4, 2)?;
    table.delete_columns(3, 3)?;
    assert_eq!(table, old);
    table.delete_rows(0, 7)?;
    table.delete_columns(0, 9)?;
    let grid = table.grid().unwrap();
    assert_eq!(grid.panes(), GridPanes::Normal);
    assert_eq!(grid.rows.groups().next(), Some((0..1, true)));
    assert_eq!(grid.unlocked().count(), 0);
    assert!(grid.rtl);
    table.grid_mut().split(5000, 9000)?;
    table.insert_rows(0, 2)?;
    assert_eq!(
        table.grid().unwrap().panes(),
        GridPanes::Split {
            x_emu: 5000,
            y_emu: 9000
        }
    );
    Ok(())
}

#[test]
fn overlapping_rectangular_updates_match_independent_per_cell_flags() -> Result<(), TableError> {
    let mut grid = WorksheetGrid::default();
    let mut expected = [[(true, false, CellDirection::LeftToRight); 17]; 23];
    for i in 0..120_u32 {
        let r = i * 11 % 23;
        let c = i * 13 % 17;
        let rows = r..(r + 1 + i % 7).min(23);
        let columns = c..(c + 1 + i % 11).min(17);
        let direction = [
            CellDirection::RightToLeft,
            CellDirection::TopToBottom,
            CellDirection::LeftToRight,
        ][i as usize % 3];
        grid.set_direction(rows.clone(), columns.clone(), direction)?;
        grid.set_locked(rows.clone(), columns.clone(), i % 3 == 0)?;
        grid.set_wrap(rows.clone(), columns.clone(), i % 2 == 0)?;
        for r in rows {
            for c in columns.clone() {
                expected[r as usize][c as usize] = (i % 3 == 0, i % 2 == 0, direction);
            }
        }
    }
    for (r, row) in expected.iter().enumerate() {
        for (c, &value) in row.iter().enumerate() {
            let (r, c) = (r as u32, c as u32);
            assert_eq!(
                (
                    grid.is_locked(r, c),
                    grid.is_wrapped(r, c),
                    grid.direction(r, c)
                ),
                value
            );
            assert_eq!(
                grid.unlocked()
                    .filter(|(rows, columns)| rows.contains(&r) && columns.contains(&c))
                    .count(),
                usize::from(!value.0)
            );
        }
    }
    Ok(())
}
