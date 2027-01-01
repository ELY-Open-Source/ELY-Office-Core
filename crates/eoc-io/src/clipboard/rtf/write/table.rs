use std::fmt::Write;

use eoc_model::{
    BorderStyle, CellLayout, ObjectId, PreferredWidth, Table, TableLayout, VerticalAlign,
};

use super::super::super::blocks::{cell_format, story};
use super::{Writer, alignment, escape, line_spacing};
use crate::Result;

/// The width of the text on a page, which a table without widths fills.
const PAGE: u32 = 9_000;
const NARROWEST: u32 = 360;

/// What one table cell of RTF stands for in a row.
struct Part {
    edge: u32,
    column: u32,
    /// The row in which the cell begins. Later rows repeat its definition without content.
    row: u32,
    tall: bool,
}

impl Writer<'_> {
    pub(super) fn table(
        &mut self,
        id: Option<ObjectId>,
        table: &Table,
        depth: usize,
    ) -> Result<()> {
        let none = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&none);
        let edges = edges(table, layout);
        // For each column, the cell that reaches down into it and its last row.
        let mut above: Vec<Option<(u32, u32)>> = vec![None; table.columns() as usize];
        for row in 0..table.rows() {
            let mut parts = Vec::new();
            let mut column = 0;
            while column < table.columns() {
                let place = column as usize;
                let cell = |row| {
                    table
                        .cell(row, column)
                        .map_or((1, 1), |cell| (cell.row_span, cell.column_span))
                };
                let (begin, (rows, columns)) = match above[place].filter(|(_, last)| *last >= row) {
                    Some((begin, _)) => (begin, cell(begin)),
                    None => (row, cell(row)),
                };
                if rows > 1 {
                    above[place] = Some((begin, begin + rows - 1));
                }
                let end = (column + columns.max(1)).min(table.columns());
                parts.push(Part {
                    edge: edges[end as usize - 1],
                    column,
                    row: begin,
                    tall: rows > 1,
                });
                column = end;
            }
            let rule = self.rule(layout, row, &parts)?;
            if depth == 1 {
                self.out.push_str(&rule);
            }
            for part in &parts {
                let look = layout.cells.get(&(part.row, part.column));
                self.cell((id, table), look, (row, part), depth)?;
            }
            if depth == 1 {
                self.out.push_str("\\row\n");
            } else {
                // The definition of an inner row follows its cells.
                self.out.push_str("{\\*\\nesttableprops");
                self.out.push_str(&rule);
                self.out.push_str("\\nestrow}{\\nonesttables\\par}\n");
            }
            self.check()?;
        }
        Ok(())
    }

    fn rule(&mut self, layout: &TableLayout, row: u32, parts: &[Part]) -> Result<String> {
        let mut out = String::from("\\trowd");
        if row < layout.header_rows {
            out.push_str("\\trhdr");
        }
        if let Some(rule) = layout.rows.get(&row) {
            if let Some(height) = rule.height {
                let sign = if rule.exact { "-" } else { "" };
                let _ = write!(out, "\\trrh{sign}{height}");
            }
            if rule.keep_together {
                out.push_str("\\trkeep");
            }
        }
        for part in parts {
            if part.tall {
                out.push_str(if part.row == row {
                    "\\clvmgf"
                } else {
                    "\\clvmrg"
                });
            }
            let plain = CellLayout::default();
            let look = layout.cells.get(&(part.row, part.column)).unwrap_or(&plain);
            out.push_str(match look.vertical {
                VerticalAlign::Top => "\\clvertalt",
                VerticalAlign::Center => "\\clvertalc",
                VerticalAlign::Bottom => "\\clvertalb",
            });
            for (side, border) in ["t", "r", "b", "l"].iter().zip(look.borders) {
                let Some(border) = border else { continue };
                let style = match border.style {
                    BorderStyle::Single => "brdrs",
                    BorderStyle::Dotted => "brdrdot",
                    BorderStyle::Dashed => "brdrdash",
                    BorderStyle::Double => "brdrdb",
                };
                // Eighths of a point to twips.
                let width = (u32::from(border.width_eighth_pt) * 5).div_ceil(2);
                let color = self.color(border.color)?;
                let _ = write!(out, "\\clbrdr{side}\\{style}\\brdrw{width}\\brdrcf{color}");
            }
            if let Some(rgb) = look.fill {
                let _ = write!(out, "\\clcbpat{}", self.color(rgb)?);
            }
            let _ = write!(out, "\\cellx{}", part.edge);
        }
        out.push('\n');
        Ok(out)
    }

    fn cell(
        &mut self,
        (id, table): (Option<ObjectId>, &Table),
        look: Option<&CellLayout>,
        (row, part): (u32, &Part),
        depth: usize,
    ) -> Result<()> {
        let end = if depth == 1 {
            "\\cell\n"
        } else {
            "\\nestcell\n"
        };
        let mut block = format!("\\pard\\plain\\intbl\\itap{depth}");
        if part.row != row {
            self.out.push_str(&block);
            self.out.push_str(end);
            return Ok(());
        }
        let story = story(table, row, part.column);
        if !story.is_empty() {
            return self.blocks(&story, depth, end);
        }
        let cell = table.cell(row, part.column);
        let format = cell_format(self.model, id, table, (row, part.column))?;
        if let Some(look) = look {
            if let Some(value) = look.horizontal {
                block.push_str(alignment(value, false));
            }
            if let Some(line) = look.line {
                line_spacing(line, &mut block);
            }
        }
        block.push_str(&self.characters(&format)?);
        block.push(' ');
        let text = cell.map_or("", |cell| cell.text.as_str());
        let mut nested = look
            .map_or(&[][..], |look| &look.nested[..])
            .iter()
            .peekable();
        let lines: Vec<&str> = text.split('\n').collect();
        for (index, line) in lines.iter().enumerate() {
            while let Some((_, inner)) = nested.next_if(|(at, _)| *at as usize <= index) {
                self.table(None, inner, depth + 1)?;
            }
            self.out.push_str(&block);
            escape(line, &mut self.out);
            if index + 1 < lines.len() || nested.peek().is_some() {
                self.out.push_str("\\par\n");
            }
        }
        if nested.peek().is_some() {
            for (_, inner) in nested {
                self.table(None, inner, depth + 1)?;
            }
            // A cell ends with a paragraph, also behind a table.
            self.out.push_str(&block);
        }
        self.out.push_str(end);
        Ok(())
    }
}

/// The right edge of every column in twips.
fn edges(table: &Table, layout: &TableLayout) -> Vec<u32> {
    let columns = table.columns();
    let preferred = match layout.preferred_width {
        Some(PreferredWidth::Twips(twips)) if twips > 0 => twips,
        _ => PAGE,
    };
    let each = (preferred / columns).max(NARROWEST);
    let widths = (0..columns as usize).map(|column| {
        let width = layout
            .widths
            .get(column)
            .copied()
            .filter(|width| *width > 0);
        width.unwrap_or(each)
    });
    widths
        .scan(0u32, |edge, width| {
            *edge = edge.saturating_add(width);
            Some(*edge)
        })
        .collect()
}
