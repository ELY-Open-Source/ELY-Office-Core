use crate::{CellPoint, WORKSHEET_COLUMNS, WORKSHEET_ROWS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CellNote {
    pub visible: bool,
    pub place: Option<NoteBox>,
}

/// The corners of the box of a note, counted from the cell of the note so that it moves along.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoteBox {
    /// Rows and columns from the cell to the first corner.
    from: [i32; 2],
    /// Rows and columns from the first corner to the second.
    extent: [u32; 2],
    offsets: [[u64; 2]; 2],
}

impl NoteBox {
    /// None when the corners do not span a box on a worksheet.
    pub fn new((row, column): (u32, u32), [from, to]: [CellPoint; 2]) -> Option<Self> {
        if row.max(from.row).max(to.row) >= WORKSHEET_ROWS
            || column.max(from.column).max(to.column) >= WORKSHEET_COLUMNS
        {
            return None;
        }
        Some(Self {
            from: [
                from.row as i32 - row as i32,
                from.column as i32 - column as i32,
            ],
            extent: [
                to.row.checked_sub(from.row)?,
                to.column.checked_sub(from.column)?,
            ],
            offsets: [from.offset, to.offset],
        })
    }

    /// The corners for a note in this cell. A box that would leave the worksheet stops at its edge.
    pub fn at(&self, (row, column): (u32, u32)) -> [CellPoint; 2] {
        let start = |index: usize, cell: u32, limit: u32| {
            let last = limit - 1 - self.extent[index];
            cell.saturating_add_signed(self.from[index]).min(last)
        };
        let row = start(0, row, WORKSHEET_ROWS);
        let column = start(1, column, WORKSHEET_COLUMNS);
        let point = |row, column, offset| CellPoint {
            row,
            column,
            offset,
        };
        [
            point(row, column, self.offsets[0]),
            point(
                row + self.extent[0],
                column + self.extent[1],
                self.offsets[1],
            ),
        ]
    }
}
