//! Where Word puts a table and the lines around its cells.
use std::ops::Range;

use eoc_model::{
    Alignment, BorderStyle, CellBorder, CellLayout, EMU_PER_PT, EMU_PER_TWIP, Table, TableLayout,
    WordSettings,
};

use super::{Pager, Result, emu, plus};

/// The narrowest room for text that Word leaves in a cell, in twips.
pub(super) const NARROWEST: u32 = 20;

pub(super) fn pen(line: CellBorder) -> i64 {
    (i64::from(line.width_eighth_pt) * EMU_PER_PT + 4) / 8
}

/// Width of a line between cells, with the gap of a double one.
pub(super) fn thickness(line: CellBorder) -> i64 {
    match line.style {
        BorderStyle::Double => 3 * pen(line),
        BorderStyle::Single | BorderStyle::Dashed | BorderStyle::Dotted => pen(line),
    }
}

/// Inner margins of a cell in Word. Half of a line that is thicker than the margin takes its place.
pub(super) fn margins(
    layout: &TableLayout,
    settings: &WordSettings,
    (row, column): (u32, u32),
) -> [u32; 4] {
    let mut margins = layout.word_cell_margins(settings, row, column);
    if let Some(cell) = layout.cells.get(&(row, column)) {
        for side in [1, 3] {
            let half = cell.borders[side].map_or(0, |line| thickness(line) / 2);
            margins[side] = margins[side].max(((half + EMU_PER_TWIP - 1) / EMU_PER_TWIP) as u32);
        }
    }
    margins
}

/// Height of the line above each row, and of the one below the table.
pub(super) fn gaps(table: &Table, layout: &TableLayout) -> Vec<i64> {
    let mut gaps = vec![0; table.rows() as usize + 1];
    for (&(row, column), cell) in &layout.cells {
        let end = row + table.cell(row, column).map_or(1, |cell| cell.row_span);
        for (at, line) in [(row, cell.borders[0]), (end, cell.borders[2])] {
            let gap = &mut gaps[at as usize];
            *gap = (*gap).max(line.map_or(0, thickness));
        }
    }
    gaps
}

/// The lines that close a cell where a page ends and open it where the next one begins. A line of
/// the cell itself stays, otherwise the outer line of the table takes the place of an inner one.
pub(super) fn ends(
    layout: &TableLayout,
    cell: &CellLayout,
    (row, end, rows): (usize, usize, usize),
) -> [Option<CellBorder>; 2] {
    let [top, bottom, inside] = layout.lines;
    let [above, _, below, _] = cell.borders;
    [
        if row > 0 && above == inside {
            top
        } else {
            above
        },
        if end < rows && below == inside {
            bottom
        } else {
            below
        },
    ]
}

/// The cells at both ends of the first row, which decide the place of the whole table.
struct Ends {
    /// Half of the lines at the left and right edge.
    lines: [i64; 2],
    /// From the left and right edge to the text, for documents that line up the text.
    texts: Option<[i64; 2]>,
}

impl Pager<'_> {
    pub(super) fn words(&self) -> bool {
        self.model.has_word_settings()
    }

    fn ends(&self, table: &Table, layout: &TableLayout) -> Ends {
        let columns = table.cell_columns(0);
        let last = (columns.start..columns.end)
            .rev()
            .find(|&column| table.is_anchor(0, column))
            .unwrap_or(columns.start);
        let line = |column, side: usize| {
            let cell = layout.cells.get(&(0, column));
            cell.and_then(|cell| cell.borders[side])
                .map_or(0, |line| thickness(line) / 2)
        };
        let text = |column, side: usize| {
            emu(margins(layout, self.model.word_settings(), (0, column))[side])
        };
        let old = self.words() && self.model.word_settings().mode() < 15;
        Ends {
            lines: [line(columns.start, 3), line(last, 1)],
            texts: old.then(|| [text(columns.start, 3), text(last, 1)]),
        }
    }

    /// Half of the lines at both edges of a table in a cell.
    pub(super) fn edge_lines(&self, table: &Table) -> i64 {
        let blank = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&blank);
        if !self.words() {
            return 0;
        }
        self.ends(table, layout).lines.iter().sum()
    }

    fn table_indent(&self, layout: Option<&TableLayout>) -> Option<i32> {
        let own = layout.and_then(|layout| layout.indent);
        own.or(self.model.word_settings().table_indent)
    }

    /// The width that percentages of a table in the body refer to, in twips.
    pub(super) fn table_basis(&self, table: &Table, body: u32) -> u32 {
        let blank = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&blank);
        if !self.words() {
            return body;
        }
        let ends = self.ends(table, layout);
        let more = match ends.texts {
            Some([left, right]) => left + right,
            None => -ends.lines[0] - ends.lines[1],
        };
        u32::try_from(i64::from(body) + more / EMU_PER_TWIP).unwrap_or(body)
    }

    /// The widest that a table in the body grows by itself, in twips. Its end stays where that of a
    /// table without an indent is.
    pub(super) fn table_room(&self, table: &Table, column: u32) -> u32 {
        let indent = self.table_indent(table.document_layout());
        if !self.words() {
            return column;
        }
        let room = i64::from(self.table_basis(table, column)) - i64::from(indent.unwrap_or(0));
        u32::try_from(room.max(1)).unwrap_or(column)
    }

    /// The left edge of a table between two positions, also where the table is wider.
    pub(super) fn table_left(
        &self,
        table: &Table,
        width: i64,
        place: Range<i64>,
        nested: bool,
    ) -> Result<i64> {
        let blank = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&blank);
        let spare = place.end - place.start - width;
        let indent = self
            .table_indent(Some(layout))
            .map(|n| i64::from(n) * EMU_PER_TWIP);
        let offset = match layout.alignment {
            Some(Alignment::Center) => spare / 2,
            alignment if !self.words() => match alignment {
                Some(Alignment::End) => spare,
                _ => indent.unwrap_or(0),
            },
            alignment => {
                let Ends { lines, texts } = self.ends(table, layout);
                let end = alignment == Some(Alignment::End);
                match texts {
                    Some([text, _]) if end && !nested => plus(spare, text)?,
                    Some(_) if end => spare,
                    None if end => spare - lines[1],
                    // Without any indent not even the style of the table moves it.
                    Some([text, _]) if !nested => indent.map_or(0, |indent| indent - text),
                    _ => indent.unwrap_or(0) + lines[0],
                }
            }
        };
        if layout.right_to_left {
            return Ok(place.end - offset - width);
        }
        plus(place.start, offset)
    }
}
