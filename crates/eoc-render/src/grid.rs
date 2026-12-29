use eoc_model::Table;

use crate::{MAX_EMU, Point, Rect, RenderError};

#[derive(Debug)]
pub struct Grid {
    rows: Vec<u64>,
    columns: Vec<u64>,
    merges: Vec<Merge>,
}

#[derive(Debug)]
struct Merge {
    anchor: (u32, u32),
    row_end: u32,
    column_end: u32,
    max_row_end: u32,
}

fn edges(sizes: &[u64]) -> Result<Vec<u64>, RenderError> {
    let mut edges = Vec::new();
    edges
        .try_reserve_exact(sizes.len() + 1)
        .map_err(|_| RenderError::ResourceLimit)?;
    let mut offset = 0_u64;
    edges.push(offset);
    for &size in sizes {
        offset = offset
            .checked_add(size)
            .filter(|&end| end <= MAX_EMU)
            .ok_or(RenderError::InvalidGeometry)?;
        edges.push(offset);
    }
    Ok(edges)
}

fn locate(edges: &[u64], coordinate: f64) -> Option<u32> {
    if !coordinate.is_finite() || coordinate < 0.0 {
        return None;
    }
    let ends = &edges[1..];
    let index = ends.partition_point(|&end| end as f64 <= coordinate);
    (index < ends.len()).then_some(index as u32)
}

impl Grid {
    pub fn new(
        table: &Table,
        row_heights_emu: &[u64],
        column_widths_emu: &[u64],
    ) -> Result<Self, RenderError> {
        if row_heights_emu.len() != table.rows() as usize
            || column_widths_emu.len() != table.columns() as usize
        {
            return Err(RenderError::InvalidGrid);
        }
        let rows = edges(row_heights_emu)?;
        let columns = edges(column_widths_emu)?;
        let mut merges = Vec::new();
        let mut max_row_end = 0;
        for (anchor, cell) in table.cells() {
            if cell.row_span == 1 && cell.column_span == 1 {
                continue;
            }
            let row_end = anchor.0 + cell.row_span;
            max_row_end = max_row_end.max(row_end);
            merges
                .try_reserve(1)
                .map_err(|_| RenderError::ResourceLimit)?;
            merges.push(Merge {
                anchor,
                row_end,
                column_end: anchor.1 + cell.column_span,
                max_row_end,
            });
        }
        Ok(Self {
            rows,
            columns,
            merges,
        })
    }

    fn merged(&self, row: u32, column: u32) -> Option<&Merge> {
        // Table yields row-major anchors. Prefix maxima skip merges ending above this row.
        let end = self.merges.partition_point(|m| m.anchor <= (row, column));
        self.merges[..end]
            .iter()
            .rev()
            .take_while(|m| row < m.max_row_end)
            .find(|m| row < m.row_end && (m.anchor.1..m.column_end).contains(&column))
    }

    pub fn hit(&self, point: Point) -> Option<(u32, u32)> {
        let row = locate(&self.rows, point.y)?;
        let column = locate(&self.columns, point.x)?;
        Some(self.merged(row, column).map_or((row, column), |m| m.anchor))
    }

    pub fn bounds(&self, row: u32, column: u32) -> Result<Option<Rect>, RenderError> {
        if row as usize >= self.rows.len() - 1 || column as usize >= self.columns.len() - 1 {
            return Err(RenderError::InvalidGrid);
        }
        let ((top, left), bottom, right) = match self.merged(row, column) {
            Some(m) => (m.anchor, m.row_end, m.column_end),
            None => ((row, column), row + 1, column + 1),
        };
        let top = self.rows[top as usize];
        let bottom = self.rows[bottom as usize];
        let left = self.columns[left as usize];
        let right = self.columns[right as usize];
        Ok((top < bottom && left < right).then_some(Rect {
            left: left as f64,
            top: top as f64,
            right: right as f64,
            bottom: bottom as f64,
        }))
    }
}
