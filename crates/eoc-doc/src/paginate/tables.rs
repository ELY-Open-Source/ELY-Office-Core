use std::collections::{BTreeMap, VecDeque};
use std::ops::Range;

use super::runs::Measured;
use eoc_model::{
    Alignment, BorderStyle, CellAddress, CellBorder, CellDirection, CellLayout, EMU_PER_PT,
    EMU_PER_TWIP, EditTarget, ObjectId, Table, TableLayout, VerticalAlign,
};

use super::{Pager, PaginationError, PrintedRect, Result, emu, runs::Content};
use crate::text_intervals;

struct CellBox {
    columns: Range<usize>,
    end: usize,
    style: CellLayout,
    content: Content,
    lines: VecDeque<Measured>,
    height: i64,
}

struct Grid {
    x: Vec<i64>,
    y: Vec<i64>,
    rows: Vec<Vec<CellBox>>,
    header: usize,
}

impl Grid {
    fn group_end(&self, start: usize) -> usize {
        let mut end = (start + 1).max(self.header + 1).min(self.rows.len());
        let mut row = start;
        while row < end {
            for cell in &self.rows[row] {
                end = end.max(cell.end);
            }
            row += 1;
        }
        end
    }
}

type Edge = (bool, usize, usize);

fn border(edges: &mut BTreeMap<Edge, CellBorder>, key: Edge, value: Option<CellBorder>) {
    if let Some(winner) = CellBorder::resolve(edges.get(&key).copied(), value) {
        edges.insert(key, winner);
    }
}

impl Pager<'_> {
    fn grid(&mut self, id: ObjectId, table: &Table) -> Result<Grid> {
        let available = self.horizontal();
        let width = (available.end - available.start) / EMU_PER_TWIP;
        let count = u64::from(table.rows()) * u64::from(table.columns());
        if count > (self.budget / size_of::<CellBox>()) as u64 {
            return Err(PaginationError::ResourceLimit);
        }
        let widths = table.column_widths(width as u32, &BTreeMap::new())?;
        let mut x = vec![0];
        let mut total = 0;
        for w in widths {
            total += emu(w);
            if total > available.end - available.start {
                return Err(PaginationError::Overflow(id));
            }
            x.push(total);
        }
        let empty = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&empty);
        let header = layout.header_rows as usize;
        let mut heights = Vec::new();
        let mut rows = Vec::new();
        let mut covered = vec![0; table.columns() as usize];
        for row in 0..table.rows() {
            let properties = layout.rows.get(&row).copied().unwrap_or_default();
            let mut height = properties.height.map(emu).unwrap_or(1);
            let mut cells = Vec::new();
            for column in 0..table.columns() {
                let start = column as usize;
                if covered[start] > row {
                    continue;
                }
                let cell = table.cell(row, column);
                let end = (row + cell.map_or(1, |c| c.row_span)) as usize;
                if row < layout.header_rows && end > header {
                    return Err(PaginationError::Unsupported(id));
                }
                let stop = start + cell.map_or(1, |c| c.column_span) as usize;
                covered[start..stop].fill(end as u32);
                let style = layout
                    .cells
                    .get(&(row, column))
                    .cloned()
                    .unwrap_or_default();
                if !style.nested.is_empty()
                    || matches!(
                        style.direction,
                        CellDirection::TopToBottom | CellDirection::BottomToTop
                    )
                {
                    return Err(PaginationError::Unsupported(id));
                }
                let target = EditTarget::Cell(CellAddress {
                    table: id,
                    row,
                    column,
                });
                let value = cell.map_or("", |c| c.text.as_str());
                self.charge(value.len() + size_of::<CellBox>())?;
                let mut content = Content::plain(id, value);
                content.rtl = (style.direction == CellDirection::RightToLeft).then_some(true);
                if !value.is_empty() {
                    content.styled(
                        &self.options.default_style,
                        self.model.layout_formats(target)?,
                    );
                }
                self.character_grid(&mut content, &self.section)?;
                let pitch = if self
                    .model
                    .word_settings()
                    .enabled("adjustLineHeightInTable")
                {
                    super::spacing::line_pitch(&self.section)
                } else {
                    None
                };
                let align = style.horizontal.unwrap_or(Alignment::Start);
                let (lines, required) =
                    self.fixed_lines(&content, x[stop] - x[start], align, pitch)?;
                if end == row as usize + 1 {
                    if properties.exact && required > height {
                        return Err(PaginationError::Overflow(id));
                    }
                    height = height.max(required);
                }
                cells.push(CellBox {
                    columns: start..stop,
                    end,
                    style,
                    content,
                    lines,
                    height: required,
                });
            }
            heights.push(height);
            rows.push(cells);
        }
        for (start, row) in rows.iter().enumerate() {
            for cell in row {
                let present: i64 = heights[start..cell.end].iter().sum();
                if present < cell.height {
                    let Some(index) = (start..cell.end)
                        .rev()
                        .find(|&i| !layout.rows.get(&(i as u32)).is_some_and(|r| r.exact))
                    else {
                        return Err(PaginationError::Overflow(id));
                    };
                    heights[index] += cell.height - present;
                }
            }
        }
        let mut y = vec![0_i64];
        for h in heights {
            y.push(
                y[y.len() - 1]
                    .checked_add(h)
                    .ok_or(PaginationError::ResourceLimit)?,
            );
        }
        Ok(Grid { x, y, rows, header })
    }

    fn edge(
        &mut self,
        id: ObjectId,
        line: CellBorder,
        horizontal: bool,
        x: i64,
        y: i64,
        length: i64,
    ) -> Result<()> {
        let thickness = (i64::from(line.width_eighth_pt) * EMU_PER_PT + 4) / 8;
        let (dash, gap) = match line.style {
            BorderStyle::Single | BorderStyle::Double => (length, 0),
            BorderStyle::Dashed => (thickness * 3, thickness * 2),
            BorderStyle::Dotted => (thickness, thickness),
        };
        let layers = if line.style == BorderStyle::Double {
            2
        } else {
            1
        };
        for layer in 0..layers {
            let offset = layer * 2 * thickness;
            let mut at = 0;
            while at < length {
                let n = dash.min(length - at);
                let (dx, dy, width, height) = if horizontal {
                    (at, offset, n, thickness)
                } else {
                    (offset, at, thickness, n)
                };
                if x + dx + width > self.page().width || y + dy + height > self.page().height {
                    return Err(PaginationError::Overflow(id));
                }
                self.rect(
                    self.pages.len() - 1,
                    PrintedRect {
                        x: x + dx,
                        y: y + dy,
                        width,
                        height,
                        color: line.color,
                    },
                )?;
                at += dash + gap;
            }
        }
        Ok(())
    }

    fn rows(&mut self, id: ObjectId, grid: &Grid, rows: Range<usize>, header: usize) -> Result<()> {
        let x = self.horizontal().start;
        let top = self.y;
        let y = top + grid.y[header] - grid.y[rows.start];
        let offset = |row| if row < header { top } else { y };
        let page = self.pages.len() - 1;
        let mut edges = BTreeMap::new();
        for row in (0..header).chain(rows.clone()) {
            for cell in &grid.rows[row] {
                let left = x + grid.x[cell.columns.start];
                let right = x + grid.x[cell.columns.end];
                let top = offset(row) + grid.y[row];
                let bottom = offset(row) + grid.y[cell.end];
                if let Some(color) = cell.style.fill {
                    self.rect(
                        page,
                        PrintedRect {
                            x: left,
                            y: top,
                            width: right - left,
                            height: bottom - top,
                            color,
                        },
                    )?;
                }
                let [upper, end, lower, start] = cell.style.borders;
                let last = if cell.end == header {
                    rows.start
                } else {
                    cell.end
                };
                for column in cell.columns.clone() {
                    border(&mut edges, (true, row, column), upper);
                    border(&mut edges, (true, last, column), lower);
                }
                for r in row..cell.end {
                    border(&mut edges, (false, r, cell.columns.start), start);
                    border(&mut edges, (false, r, cell.columns.end), end);
                }
                let spare = bottom - top - cell.height;
                let mut at = top
                    + match cell.style.vertical {
                        VerticalAlign::Top => 0,
                        VerticalAlign::Center => spare / 2,
                        VerticalAlign::Bottom => spare,
                    };
                let align = cell.style.horizontal.unwrap_or(Alignment::Start);
                for line in &cell.lines {
                    self.emit(page, &cell.content, line.clone(), left..right, at, align)?;
                    at += line.line.thickness;
                }
            }
        }
        for ((horizontal, row, column), line) in edges {
            let length = if horizontal {
                grid.x[column + 1] - grid.x[column]
            } else {
                grid.y[row + 1] - grid.y[row]
            };
            self.edge(
                id,
                line,
                horizontal,
                x + grid.x[column],
                offset(row) + grid.y[row],
                length,
            )?;
        }
        self.y = y + grid.y[rows.end];
        Ok(())
    }

    pub(super) fn table(&mut self, id: ObjectId, table: &Table) -> Result<()> {
        let grid = self.grid(id, table)?;
        let width = grid.x[grid.x.len() - 1];
        let mut start = 0;
        let mut scans = 0;
        while start < grid.rows.len() {
            let mut end = grid.group_end(start);
            let h = grid.y[end] - grid.y[start];
            let mut header = 0;
            loop {
                let needed = h + grid.y[header];
                let body = self.vertical();
                if needed > body.end - body.start {
                    return Err(PaginationError::Overflow(id));
                }
                if self.y + needed > body.end {
                    self.next_column()?;
                    if start > 0 {
                        header = grid.header;
                    }
                    continue;
                }
                let column = self.horizontal();
                if width > column.end - column.start {
                    return Err(PaginationError::Overflow(id));
                }
                let mut fits = |height| -> Result<bool> {
                    scans += self.pictures.len();
                    if scans > 1_048_576 {
                        return Err(PaginationError::ResourceLimit);
                    }
                    Ok(self.pictures.is_empty()
                        || text_intervals(
                            column.start..column.start + width,
                            self.y..self.y + height,
                            &self.pictures,
                        )?
                        .iter()
                        .any(|x| x.end - x.start == width))
                };
                if !fits(needed)? {
                    self.y += needed;
                    continue;
                }
                // Resolve every shared edge once, after all adjacent cell fills on this column.
                while end < grid.rows.len() {
                    let next = grid.group_end(end);
                    let height = grid.y[next] - grid.y[start] + grid.y[header];
                    if self.y + height > body.end || !fits(height)? {
                        break;
                    }
                    end = next;
                }
                break;
            }
            self.rows(id, &grid, start..end, header)?;
            start = end;
        }
        Ok(())
    }
}
