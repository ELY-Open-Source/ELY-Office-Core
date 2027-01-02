//! Text that is wider than its cell. As in Excel 16.0.20625 it runs on over empty neighbors, adds
//! columns to a sheet without a print area and goes on after a page break.
//! See bench/office/excel_overflow.ps1.
use std::collections::BTreeMap;
use std::num::NonZeroU16;

use eoc_text::{Fonts, TextStyle};

use super::*;
use crate::format::{Locale, ValueKind};
use crate::grid::{
    CELL_INSET, CellFrame, CellText, Margins, TextFrame, is_empty, shape_cell, shown_value,
    stands_right,
};
use crate::workbook::last_value;

/// What measures a printed sheet: the widths of its columns and the fonts of its texts.
pub struct Ruler<'a> {
    pub metrics: &'a ColumnMetrics,
    pub fonts: &'a mut Fonts,
    pub style: &'a TextStyle,
}

/// Text of a cell that also covers columns of another page.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Overhang {
    pub cell: CellAddress,
    /// Index of the original print area, or zero for automatic bounds.
    pub area: usize,
    /// The covered columns with its own.
    pub columns: Range<u32>,
    /// Whether they show all of the text.
    pub whole: bool,
}

impl Overhang {
    pub(super) fn key(&self) -> (u32, u32, usize) {
        (self.cell.row, self.cell.column, self.area)
    }
}

/// Where a page shows a part of such a text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Passing {
    /// The covered columns of this page.
    pub area: PrintRect,
    /// Left edge of the cell itself, which lies on another page.
    pub x: i64,
    pub width: u64,
}

pub(super) struct Reach<'a, 'r> {
    pub snapshot: &'a Snapshot,
    pub data: &'a Table,
    pub sheet: ObjectId,
    pub locale: Locale,
    pub columns: Axis,
    /// The scale of the pages, as soon as it is known.
    pub printed: Option<NonZeroU16>,
    pub ruler: &'a mut Ruler<'r>,
    /// How far a text runs beyond the first and the last edge of its cell.
    pub beyond: BTreeMap<(u32, u32), Option<[i64; 2]>>,
}

impl Reach<'_, '_> {
    fn size(&self, column: u32) -> i64 {
        (self.columns.edge(column + 1) - self.columns.edge(column)) as i64
    }

    /// Cells of the shown rows of an area that hold a value, with what their results fill.
    fn places(&self, area: &PrintArea, shown: &Axis) -> Vec<(u32, u32)> {
        let (rows, columns) = (area.rows.clone(), area.columns.clone());
        let cells = self.data.cells_in(rows.clone(), columns.clone());
        let mut places: Vec<_> = cells
            .filter(|((r, c), _)| self.data.cell_kind(*r, *c) != CellKind::Blank)
            .map(|(at, _)| at)
            .collect();
        let results = self.snapshot.results_in(self.sheet, rows, columns);
        let filled = results.filter(|(at, _)| self.data.cell(at.row, at.column).is_none());
        places.extend(filled.map(|(at, _)| (at.row, at.column)));
        places.retain(|&(row, _)| shown.edge(row) < shown.edge(row + 1));
        places
    }

    /// A width that the text surely stays below, without shaping it.
    fn limit(&self, (row, column): (u32, u32)) -> i64 {
        const UNKNOWN: i64 = MAX_EMU as i64;
        let cell = self.data.cell(row, column);
        let length = match self.data.cell_kind(row, column) {
            CellKind::Text => cell.map_or(0, |cell| cell.text.len()),
            CellKind::Formula | CellKind::Blank => {
                let table = self.sheet;
                match last_value(self.snapshot, CellAddress { table, row, column }) {
                    Some(CalculatedValue::Text(text)) => text.len(),
                    _ => return 0,
                }
            }
            _ => return 0,
        };
        if cell.is_some_and(|cell| cell.style.is_some())
            || self.data.number_format(row, column).is_some()
        {
            return UNKNOWN;
        }
        let model = self.snapshot.model();
        let grid = self.data.grid();
        let look = grid.and_then(|grid| grid.look(row, column));
        let runs = self.data.rich_text(row, column);
        let own = runs.iter().map(|run| &run.format);
        let fonts = own.chain(look.map(|look| &look.font));
        let size = fonts
            .chain([model.default_format()])
            .filter_map(|font| font.font_size_hundredths_pt)
            .map(|size| i64::from(size.get()) * eoc_model::EMU_PER_PT / 100)
            .fold(self.ruler.style.size_emu, i64::max);
        let indent = look.map_or(0, |look| i64::from(look.alignment.indent_emu));
        // No character is wider than two ems.
        let text = i64::try_from(length).map_or(UNKNOWN, |n| n.saturating_mul(2 * size));
        text.saturating_add(indent + 4 * CELL_INSET).min(UNKNOWN)
    }

    fn beyond(&mut self, at: (u32, u32)) -> Result<Option<[i64; 2]>, RenderError> {
        if let Some(known) = self.beyond.get(&at) {
            return Ok(*known);
        }
        eoc_model::tasks::checkpoint()?;
        let measured = self.measure(at)?;
        self.beyond.insert(at, measured);
        Ok(measured)
    }

    /// The shaped text of a cell with its frame. None for any other value.
    fn shape(
        &mut self,
        (row, column): (u32, u32),
        wrap: bool,
    ) -> Result<Option<(TextFrame, CellText)>, RenderError> {
        let address = CellAddress {
            table: self.sheet,
            row,
            column,
        };
        let (data, grid) = (self.data, self.data.grid());
        let model = self.snapshot.model();
        let system = model.calculation_settings().date_system;
        // A format without a rendering leaves the text to the painter, which names it.
        let Ok(value) = shown_value(self.snapshot, data, address, self.locale, system) else {
            return Ok(None);
        };
        let alignment = grid
            .and_then(|grid| grid.look(row, column))
            .map(|look| look.alignment)
            .unwrap_or_default();
        let mut text = TextFrame {
            size: [self.size(column), 0],
            direction: grid.and_then(|grid| grid.stated_direction(row, column)),
            kind: value.kind,
            right: stands_right(&value.text),
            alignment,
            lead: 0,
            margins: Margins::plain(&alignment),
            line: None,
        };
        if value.kind != ValueKind::Text || text.size[0] == 0 || !wrap && !text.overflows() {
            return Ok(None);
        }
        let frame = CellFrame {
            address,
            conditional: None,
            wrap,
            text,
            // Rows take the height that their lines need on the screen, whatever the page is.
            printed: self.printed.filter(|_| !wrap),
        };
        let fonts = &mut *self.ruler.fonts;
        let shaped = shape_cell(model, &frame, value, fonts, self.ruler.style)?;
        Ok(shaped.map(|shaped| {
            text.margins = shaped.margins;
            (text, shaped)
        }))
    }

    /// The lines of a wrapped text in its column.
    pub fn lines(&mut self, at: (u32, u32)) -> Result<u32, RenderError> {
        let typed = typed_lines(self.data, at.0, at.1);
        if typed == 1 && self.limit(at) < self.size(at.1) {
            return Ok(1);
        }
        eoc_model::tasks::checkpoint()?;
        let shaped = self.shape(at, true)?;
        Ok(shaped.map_or(typed, |(_, text)| text.layout.lines.len() as u32))
    }

    fn measure(&mut self, at: (u32, u32)) -> Result<Option<[i64; 2]>, RenderError> {
        let (row, column) = at;
        let grid = self.data.grid();
        let single = self
            .data
            .cell(row, column)
            .is_none_or(|cell| cell.row_span == 1 && cell.column_span == 1);
        if !single || grid.is_some_and(|grid| grid.is_wrapped(row, column)) {
            return Ok(None);
        }
        let Some((text, shaped)) = self.shape(at, false)? else {
            return Ok(None);
        };
        let size = text.size[0];
        let advances = shaped.layout.lines.iter().map(|line| line.advance);
        let advance = advances.max().unwrap_or(0);
        // The wider margin has one point more, which does not count here.
        let over = advance - text.room() - text.margins.left.max(text.margins.right);
        let [left, right] = match text.leftward() {
            Some(false) => [0, over],
            Some(true) => [over, 0],
            None => [(advance - size) / 2; 2],
        };
        let sides = if grid.is_some_and(|grid| grid.rtl) {
            [right, left]
        } else {
            [left, right]
        };
        Ok(sides.iter().any(|side| *side > 0).then_some(sides))
    }

    fn covered(
        &mut self,
        (row, column): (u32, u32),
        bounds: &Range<u32>,
    ) -> Result<Option<(Range<u32>, bool)>, RenderError> {
        let Some([before, after]) = self.beyond((row, column))? else {
            return Ok(None);
        };
        let free = |column: u32| {
            let table = self.sheet;
            bounds.contains(&column)
                && is_empty(self.snapshot, self.data, CellAddress { table, row, column })
        };
        let (mut first, mut last, mut whole) = (column, column, true);
        let mut rest = before;
        while rest > 0 {
            let next = first.checked_sub(1).filter(|&next| free(next));
            let Some(next) = next else {
                whole = false;
                break;
            };
            first = next;
            rest -= self.size(next);
        }
        rest = after;
        while rest > 0 {
            if !free(last + 1) {
                whole = false;
                break;
            }
            last += 1;
            rest -= self.size(last);
        }
        Ok(Some((first..last + 1, whole)))
    }

    /// The end of the columns that all texts of an area reach.
    pub fn end(&mut self, area: &PrintArea, rows: &Axis) -> Result<u32, RenderError> {
        let edge = self.columns.edge(area.columns.end) as i64;
        let bounds = 0..self.data.columns();
        let mut end = area.columns.end;
        for at in self.places(area, rows) {
            if self.columns.edge(at.1) as i64 + self.limit(at) > edge
                && let Some((columns, _)) = self.covered(at, &bounds)?
            {
                end = end.max(columns.end);
            }
        }
        Ok(end)
    }

    /// The texts of an area that go on after the columns of their page.
    pub fn across(
        &mut self,
        index: usize,
        area: &PrintArea,
        (pages, rows): (&[PrintPage], &Axis),
    ) -> Result<Vec<Overhang>, RenderError> {
        let own = pages.iter().filter(|page| page.area == index);
        let mut bodies: Vec<_> = own.map(|page| page.columns.clone()).collect();
        bodies.sort_unstable_by_key(|columns| columns.start);
        bodies.dedup();
        let mut found = Vec::new();
        if bodies.len() < 2 {
            return Ok(found);
        }
        for at in self.places(area, rows) {
            let next = bodies.partition_point(|columns| columns.start <= at.1);
            let Some(body) = next.checked_sub(1).map(|index| &bodies[index]) else {
                continue;
            };
            let limit = self.limit(at);
            let [start, end] = [body.start, body.end].map(|v| self.columns.edge(v) as i64);
            let [left, right] = [at.1, at.1 + 1].map(|v| self.columns.edge(v) as i64);
            if right - limit >= start && left + limit <= end {
                continue;
            }
            if let Some((columns, whole)) = self.covered(at, &area.columns)?
                && (columns.start < body.start || columns.end > body.end)
            {
                found.push(Overhang {
                    cell: CellAddress {
                        table: self.sheet,
                        row: at.0,
                        column: at.1,
                    },
                    area: index,
                    columns,
                    whole,
                });
            }
        }
        Ok(found)
    }
}

impl PrintPlan {
    /// The scale of a page whose letters take the widths of Excel's printer. None where the rows and
    /// columns are plain lengths.
    pub fn printed(&self, page: usize) -> Option<NonZeroU16> {
        let percent = self.pages.get(page)?.percent;
        NonZeroU16::new(percent).filter(|_| self.lines.is_some())
    }

    /// Ordered by row and column. Only texts that continue on another page are listed.
    pub fn overhangs(&self) -> &[Overhang] {
        &self.overhangs
    }

    /// The text of a cell of this page, if it continues on another one.
    pub fn overhang(&self, page: usize, at: CellAddress) -> Option<&Overhang> {
        let area = self.pages.get(page)?.area;
        let key = (at.row, at.column, area);
        let found = self.overhangs.binary_search_by_key(&key, Overhang::key);
        found.ok().map(|index| &self.overhangs[index])
    }

    /// The parts of a text of another page, one for each time that this page shows its row.
    pub fn passing(&self, index: usize, text: &Overhang) -> Vec<Passing> {
        let Some(page) = self.pages.get(index).filter(|page| page.area == text.area) else {
            return Vec::new();
        };
        let CellAddress { row, column, .. } = text.cell;
        let titled = page
            .repeat_columns
            .as_ref()
            .is_some_and(|title| title.contains(&column));
        let first = text.columns.start.max(page.columns.start);
        let end = text.columns.end.min(page.columns.end);
        if titled || page.columns.contains(&column) || first >= end {
            return Vec::new();
        }
        let scaled = |emu: i64| (emu * i64::from(page.percent)).div_euclid(100);
        let edge = |column| self.columns.edge(column) as i64;
        let width = scaled(edge(column + 1) - edge(column));
        let rows = page.repeat_rows.iter().chain([&page.rows]);
        rows.filter(|rows| rows.contains(&row))
            .filter_map(|_| {
                let area = self.rect(index, row..row + 1, first..end)?;
                let distance = scaled(edge(first) - edge(column));
                let x = if self.rtl {
                    (area.x + area.width) as i64 + distance - width
                } else {
                    area.x as i64 - distance
                };
                Some(Passing {
                    area,
                    x,
                    width: width as u64,
                })
            })
            .collect()
    }
}
