//! Pictures that arrive above the cells of a sheet.
use eoc_model::{
    CellPoint, Drawing, DrawingAnchor, DrawingFollow, DrawingStyle, Picture, Shape, SheetDrawing,
    SheetGraphic,
};

use super::super::*;
use crate::grid::{Axis, DEFAULT_COLUMN_WIDTH, DEFAULT_ROW_HEIGHT};

fn no_room(_: eoc_render::RenderError) -> ModelError {
    ModelError::InvalidLocation
}

/// Pictures that arrive above cells, each measured from the top left of the first cell.
#[derive(Clone, Copy, Default)]
pub struct Arriving<'a> {
    pub pictures: &'a [Drawing],
    /// What the user's language calls a picture. Each one is named by it and a number, and without
    /// a word they have no names.
    pub word: &'a str,
}

/// Lays pictures on a sheet from the cell `corner`.
pub(super) fn lay(table: &mut Table, corner: CellAddress, arriving: Arriving<'_>) -> Result<()> {
    let Arriving { pictures, word } = arriving;
    let grid = table.grid().cloned().unwrap_or_default();
    let axes = [
        Axis::new(table.columns(), &grid.columns, DEFAULT_COLUMN_WIDTH).map_err(no_room)?,
        Axis::new(table.rows(), &grid.rows, DEFAULT_ROW_HEIGHT).map_err(no_room)?,
    ];
    let tracks = [table.columns(), table.rows()];
    let mut drawings = table.drawings().to_vec();
    for drawing in pictures {
        let Shape::Picture(picture) = &drawing.shape else {
            return Err(ModelError::InvalidLocation);
        };
        let offsets = [drawing.left_emu, drawing.top_emu];
        let starts = [corner.column, corner.row];
        let mut place = [(0, 0); 2];
        for side in 0..2 {
            let axis = &axes[side];
            let at = axis.edge(starts[side]).saturating_add_signed(offsets[side]);
            let track = axis.at(at).min(tracks[side] - 1);
            place[side] = (track, at.saturating_sub(axis.edge(track)));
        }
        let [(column, left), (row, top)] = place;
        let size = [drawing.width_emu, drawing.height_emu];
        drawings.push(SheetDrawing {
            name: if word.is_empty() {
                String::new()
            } else {
                format!("{word} {}", drawings.len() + 1)
            },
            alt_text: picture.alt_text.clone(),
            anchor: DrawingAnchor::Cell {
                from: CellPoint {
                    row,
                    column,
                    offset: [left, top],
                },
                size,
            },
            follow: DrawingFollow::default(),
            graphic: SheetGraphic::Shapes {
                extent: size,
                items: vec![(
                    Drawing {
                        left_emu: 0,
                        top_emu: 0,
                        width_emu: size[0],
                        height_emu: size[1],
                        shape: Shape::Picture(Picture {
                            alt_text: String::new(),
                            ..picture.clone()
                        }),
                    },
                    DrawingStyle::default(),
                )],
            },
            theme: None,
            references: Vec::new(),
            untracked: false,
            partial: false,
            visible: true,
            printed: true,
        });
    }
    table.set_drawings(drawings).map_err(error)
}

/// Pastes pictures alone. The cells below them stay as they are.
pub fn paste_pictures(
    doc: &Document,
    expected: Version,
    corner: CellAddress,
    arriving: Arriving<'_>,
) -> Result<Snapshot> {
    let base = doc.checked_snapshot(expected)?;
    let area = CellRange {
        table: corner.table,
        first_row: corner.row,
        first_column: corner.column,
        row_count: 1,
        column_count: 1,
    };
    let mut next = range_table(&base, area)?.clone();
    base.model().check_edit_target(EditTarget::Cell(corner))?;
    lay(&mut next, corner, arriving)?;
    doc.edit(expected, |tx| tx.replace(corner.table, Object::Table(next)))
}
