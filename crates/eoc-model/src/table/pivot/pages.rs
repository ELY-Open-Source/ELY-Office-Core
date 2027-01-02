use super::{PivotLayout, PivotTable};
use crate::CellRange;

impl PivotLayout {
    /// The rows and the columns that the filters of a report fill.
    pub fn page_size(&self) -> (u32, u32) {
        let count = self.pages.len() as u32;
        if count == 0 {
            return (0, 0);
        }
        // Without a limit all filters stand in one column or in one row.
        let limit = match self.page_wrap {
            0 => count,
            wrap => wrap.min(count),
        };
        let others = count.div_ceil(limit);
        if self.pages_across {
            (others, limit)
        } else {
            (limit, others)
        }
    }

    /// The rows above the table. An empty one separates it from the filters, where Excel would otherwise
    /// write a filter over the cell above the report.
    pub fn filter_rows(&self) -> u32 {
        let rows = self.page_size().0;
        rows + u32::from(rows > 0 && !self.close)
    }

    /// The rows of headings and the columns of labels of a layout without a `report`, as Excel 16.0.20625
    /// needs them. Measured with the shapes of crates/eoc-worker/examples/excel_accepts.rs.
    pub fn plain_headings(&self) -> (u32, u32) {
        let (rows, columns) = (self.rows.len() as u32, self.columns.len() as u32);
        let several = !self.tight && self.values.len() > 1;
        // A single value has its name beside the line when there is no other label.
        let beside = !self.tight && rows == 0 && columns > 0 && self.values.len() == 1;
        // Without values and rows the labels of the last column field stand in the only line.
        let named = self.tight || rows > 0 || columns == 0 || !self.values.is_empty();
        (
            columns + u32::from(named) + u32::from(several),
            rows + u32::from(beside),
        )
    }

    /// The row and the column of each filter. Its value stands in the next column.
    pub fn page_places(&self) -> impl Iterator<Item = (u32, u32)> + use<> {
        let (rows, columns) = self.page_size();
        let across = self.pages_across;
        (0..self.pages.len() as u32).map(move |index| {
            let (row, column) = if across {
                (index / columns, index % columns)
            } else {
                (index % rows, index / rows)
            };
            // An empty column separates the filters.
            (row, 3 * column)
        })
    }

    /// The columns from the first filter to the value of the last one.
    pub fn page_width(&self) -> u32 {
        (3 * self.page_size().1).saturating_sub(1)
    }
}

impl PivotTable {
    /// Whether a cell of this worksheet belongs to the report.
    pub fn covers(&self, row: u32, column: u32) -> bool {
        self.areas().into_iter().any(|area| {
            row.wrapping_sub(area.first_row) < area.row_count
                && column.wrapping_sub(area.first_column) < area.column_count
        })
    }

    /// The cells of the filters with the empty row below them, and those of the table. Cells beside
    /// the table and below wider filters do not belong to the report.
    pub fn areas(&self) -> [CellRange; 2] {
        let rows = self.layout.filter_rows().min(self.output.row_count);
        [
            CellRange {
                row_count: rows,
                ..self.output
            },
            CellRange {
                first_row: self.output.first_row + rows,
                row_count: self.output.row_count - rows,
                column_count: self.body_columns,
                ..self.output
            },
        ]
    }
}
