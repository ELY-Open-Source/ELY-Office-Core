use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    BorderLine, Cell, CellBorders, CellFill, CellLook, GradientStop, LineStyle, Table, TableError,
    WorksheetGrid,
};

const ROWS: u32 = 1_048_576;
const COLUMNS: u32 = 16_384;

fn fill(n: u8) -> CellLook {
    CellLook {
        fill: Some(CellFill::Solid([n, 0, 0])),
        ..CellLook::default()
    }
}

fn line(width: u32, style: LineStyle, n: u8) -> Option<BorderLine> {
    Some(BorderLine {
        width_emu: width,
        style,
        rgb: [n; 3],
    })
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.0 >> 33) % u64::from(limit)) as u32
    }

    fn span(&mut self, limit: u32) -> Range<u32> {
        let start = self.below(limit);
        start..start + 1 + self.below(limit - start)
    }
}

#[test]
fn overlapping_edits_match_a_dense_grid_after_every_step() -> Result<(), TableError> {
    const SIZE: usize = 12;
    let mut random = Random(7);
    let mut grid = WorksheetGrid::default();
    let mut dense = vec![CellLook::default(); SIZE * SIZE];
    for step in 0..400 {
        let (rows, columns) = (random.span(SIZE as u32), random.span(SIZE as u32));
        let color = random.below(4) as u8;
        let targets = || {
            let columns = columns.clone();
            rows.clone()
                .flat_map(move |r| columns.clone().map(move |c| r as usize * SIZE + c as usize))
        };
        if step % 3 == 0 {
            let look = (color != 0).then(|| Arc::new(fill(color)));
            grid.set_look(rows.clone(), columns.clone(), look)?;
            for i in targets() {
                dense[i] = if color == 0 {
                    CellLook::default()
                } else {
                    fill(color)
                };
            }
        } else {
            let left = (color != 0)
                .then(|| line(9525, LineStyle::Solid, color))
                .flatten();
            grid.update_look(rows.clone(), columns.clone(), |look| {
                look.borders.left = left;
            })?;
            for i in targets() {
                dense[i].borders.left = left;
            }
        }
        for (i, expected) in dense.iter().enumerate() {
            let at = ((i / SIZE) as u32, (i % SIZE) as u32);
            let found = grid.look(at.0, at.1).cloned().unwrap_or_default();
            assert_eq!(&found, expected, "step {step} at {at:?}");
        }
        let parts = grid.looks_in(2..9, 3..11);
        let cells: usize = parts.iter().map(|(r, c, _)| r.len() * c.len()).sum();
        assert_eq!(cells, 7 * 8);
        for (r, c, look) in parts {
            for (y, x) in r.flat_map(|y| c.clone().map(move |x| (y, x))) {
                assert_eq!(grid.look(y, x), look);
            }
        }
    }
    Ok(())
}

#[test]
fn one_cell_leaves_the_record_that_a_whole_column_shares() -> Result<(), TableError> {
    let mut grid = WorksheetGrid::default();
    let shared = Arc::new(fill(9));
    grid.set_look(0..ROWS, 3..4, Some(shared.clone()))?;
    grid.set_look(5..6, 8..9, Some(shared.clone()))?;
    assert_eq!(Arc::strong_count(&shared), 3);
    grid.update_look(70..71, 3..4, |look| {
        look.borders.top = line(12_700, LineStyle::Double, 1);
    })?;
    let own = grid.look(70, 3).unwrap();
    assert_eq!(own.fill, shared.fill);
    assert_ne!(own.borders, CellBorders::default());
    for (r, c) in [(69, 3), (71, 3), (ROWS - 1, 3), (5, 8)] {
        assert!(std::ptr::eq(grid.look(r, c).unwrap(), &*shared));
    }
    assert_eq!(grid.looks().count(), 4);
    grid.update_look(70..71, 3..4, |look| look.borders = CellBorders::default())?;
    assert_eq!(grid.looks().count(), 2);
    grid.update_look(0..ROWS, 0..COLUMNS, |look| look.fill = None)?;
    assert_eq!(grid, WorksheetGrid::default());
    Ok(())
}

#[test]
fn a_tall_range_with_many_records_changes_in_one_pass() -> Result<(), TableError> {
    let mut grid = WorksheetGrid::default();
    for r in 0..100_000 {
        grid.set_look(r..r + 1, 0..1, Some(Arc::new(fill((r % 2) as u8 + 1))))?;
    }
    grid.update_look(0..ROWS, 0..1, |look| {
        look.borders.left = line(9525, LineStyle::Solid, 0);
    })?;
    assert_eq!(grid.looks().count(), 100_001);
    assert_eq!(grid.look(99_999, 0).unwrap().fill, fill(2).fill);
    assert_eq!(grid.look(ROWS - 1, 0).unwrap().fill, None);
    Ok(())
}

#[test]
fn invalid_looks_are_refused_without_changing_the_grid() -> Result<(), TableError> {
    let mut grid = WorksheetGrid::default();
    grid.set_look(0..2, 0..2, Some(Arc::new(fill(1))))?;
    let before = grid.clone();
    let stop = |offset| GradientStop {
        offset,
        rgb: [0; 3],
    };
    let mut wide = fill(1);
    wide.borders.down = line(0, LineStyle::Solid, 0);
    let mut turned = fill(1);
    turned.alignment.rotation = 90;
    for look in [
        CellLook {
            fill: Some(CellFill::Linear {
                angle: 0,
                stops: vec![stop(9), stop(8)],
            }),
            ..CellLook::default()
        },
        CellLook {
            fill: Some(CellFill::Path {
                inner: [60_000, 0, 50_000, 0],
                stops: vec![stop(0)],
            }),
            ..CellLook::default()
        },
        wide,
        turned,
    ] {
        assert_eq!(
            grid.set_look(0..1, 0..1, Some(Arc::new(look.clone()))),
            Err(TableError::InvalidLayout)
        );
        assert_eq!(
            grid.update_look(0..5, 0..5, |old| *old = look.clone()),
            Err(TableError::InvalidLayout)
        );
        assert_eq!(grid, before);
    }
    Ok(())
}

#[test]
fn the_wider_line_wins_then_the_style_then_the_left_or_upper_cell() {
    use LineStyle::*;
    let thin = line(9525, Solid, 1);
    assert_eq!(BorderLine::resolve(None, None), None);
    assert_eq!(BorderLine::resolve(thin, None), thin);
    assert_eq!(BorderLine::resolve(None, thin), thin);
    let wide = line(19_050, Dotted, 2);
    assert_eq!(BorderLine::resolve(thin, wide), wide);
    assert_eq!(BorderLine::resolve(wide, thin), wide);
    let double = line(9525, Double, 3);
    assert_eq!(BorderLine::resolve(thin, double), double);
    assert_eq!(BorderLine::resolve(double, thin), double);
    let other = line(9525, Solid, 4);
    assert_eq!(BorderLine::resolve(thin, other), thin);
    assert_eq!(BorderLine::resolve(other, thin), other);
}

#[test]
fn merged_outlines_move_between_the_anchor_and_the_outer_cells() -> Result<(), TableError> {
    let mut table = Table::new(ROWS, COLUMNS)?;
    let cell = Cell {
        row_span: 3,
        column_span: 4,
        ..Cell::default()
    };
    table.set(2, 1, cell.clone())?;
    table.set(10, 1, cell)?;
    let borders = CellBorders {
        left: line(9525, LineStyle::Solid, 1),
        top: line(9525, LineStyle::Solid, 2),
        right: line(9525, LineStyle::Solid, 3),
        bottom: line(9525, LineStyle::Solid, 4),
        down: line(9525, LineStyle::Solid, 5),
        up: None,
    };
    let grid = table.grid_mut();
    grid.anchor_borders = true;
    grid.set_look(2..3, 1..2, Some(Arc::new(CellLook { borders, ..fill(8) })))?;
    let (edges, uneven) = table.with_anchor_borders(false)?;
    assert!(uneven.is_empty() && !edges.anchor_borders);
    let side = |r, c| edges.look(r, c).map(|l| l.borders).unwrap_or_default();
    assert_eq!(
        side(2, 1),
        CellBorders {
            right: None,
            bottom: None,
            ..borders
        }
    );
    assert_eq!(edges.look(2, 1).unwrap().fill, fill(8).fill);
    assert_eq!(side(3, 2), CellBorders::default());
    assert_eq!((side(3, 4).right, side(3, 4).left), (borders.right, None));
    assert_eq!(
        (side(4, 4).right, side(4, 4).bottom),
        (borders.right, borders.bottom)
    );
    assert_eq!(edges.look(10, 1), None);
    let original = table.grid().unwrap().look(2, 1).cloned();
    *table.grid_mut() = edges;
    let (anchored, uneven) = table.with_anchor_borders(true)?;
    assert!(uneven.is_empty());
    assert_eq!(anchored.look(2, 1).cloned(), original);
    table
        .grid_mut()
        .update_look(3..4, 4..5, |look| look.borders.right = None)?;
    assert_eq!(table.with_anchor_borders(true)?.1, [(2, 1)]);
    Ok(())
}

#[test]
fn inserted_and_deleted_tracks_carry_the_looks() -> Result<(), TableError> {
    let mut table = Table::new(20, 20)?;
    table
        .grid_mut()
        .set_look(4..8, 2..5, Some(Arc::new(fill(3))))?;
    table.insert_rows(5, 2)?;
    let grid = table.grid().unwrap();
    assert!((4..10).all(|r| grid.look(r, 3).is_some()));
    assert!(grid.look(10, 3).is_none() && grid.look(3, 3).is_none());
    table.delete_columns(0, 3)?;
    let grid = table.grid().unwrap();
    assert!(grid.look(4, 0).is_some() && grid.look(4, 1).is_some());
    assert!(grid.look(4, 2).is_none());
    Ok(())
}
