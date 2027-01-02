use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{
    BorderStyle, Cell, CellBorder, CellDirection, CellLayout, RowLayout, Table, TableLayout,
    VerticalAlign,
};

use super::{MAX_EXPANDED_BYTES, geometry, grid};
use crate::{Conformance, Error, Result, xml};

// Keep the writer within xml::parse's node limit even when the model is sparse.
const MAX_NODES: usize = 2_000_000;

/// Gives the markup of the blocks in one cell.
type Blocks<'c> = &'c mut dyn FnMut((u32, u32)) -> Result<String>;

struct Writer<'c> {
    xml: String,
    nodes: usize,
    class: Conformance,
    blocks: Blocks<'c>,
}

pub(in crate::word) fn encode(
    table: &Table,
    class: Conformance,
    blocks: Blocks<'_>,
) -> Result<String> {
    let mut writer = Writer {
        xml: String::new(),
        nodes: MAX_NODES - 1,
        class,
        blocks,
    };
    writer.table(table)?;
    xml::parse(&writer.xml)?;
    Ok(writer.xml)
}

#[derive(Clone, Copy)]
struct Slot<'a> {
    cell: &'a Cell,
    style: &'a CellLayout,
    first: u32,
    last: u32,
    /// Whether the table has lines of its own.
    ruled: bool,
}

impl Writer<'_> {
    fn add(&mut self, fragment: &str) -> Result<()> {
        if fragment.len() > MAX_EXPANDED_BYTES - self.xml.len() {
            return Err(Error::Limit);
        }
        let count = fragment
            .split('<')
            .skip(1)
            .filter(|s| !s.starts_with('/'))
            .count();
        self.nodes = self
            .nodes
            .checked_sub(count + fragment.matches("<w:t ").count())
            .ok_or(Error::Limit)?;
        self.xml
            .try_reserve(fragment.len())
            .map_err(|_| Error::Limit)?;
        self.xml.push_str(fragment);
        Ok(())
    }

    fn table(&mut self, table: &Table) -> Result<()> {
        let mut physical = u64::from(table.rows()) * u64::from(table.columns());
        for (_, cell) in table.cells() {
            if cell.style.is_some() {
                return Err(Error::Unrepresentable);
            }
            physical = physical
                .checked_sub(u64::from(cell.column_span - 1) * u64::from(cell.row_span))
                .ok_or(Error::Unrepresentable)?;
        }
        let available = self
            .nodes
            .saturating_sub(table.columns() as usize)
            .saturating_sub(table.rows() as usize);
        if physical > (available / 2) as u64 {
            return Err(Error::Limit);
        }
        let defaults = TableLayout::default();
        let layout = table.document_layout().unwrap_or(&defaults);
        self.grid(layout, table.columns())?;
        let empty = Cell::default();
        let plain = CellLayout::default();
        let mut active = BTreeMap::<u32, Slot<'_>>::new();
        for row in 0..table.rows() {
            self.row(layout, row)?;
            let Range {
                start: mut column,
                end,
            } = table.cell_columns(row);
            while column < end {
                let slot = match active.remove(&column) {
                    Some(slot) => slot,
                    None => {
                        let cell = table.cell(row, column).unwrap_or(&empty);
                        let style = layout.cells.get(&(row, column)).unwrap_or(&plain);
                        Slot {
                            cell,
                            style,
                            first: row,
                            last: row + (cell.row_span - 1),
                            ruled: layout.lines != [None; 3],
                        }
                    }
                };
                if row < slot.last {
                    active.insert(column, slot);
                }
                self.cell(slot, (row, column))?;
                column += slot.cell.column_span;
            }
            self.add("</w:tr>")?;
        }
        self.add("</w:tbl>")
    }

    fn grid(&mut self, layout: &TableLayout, columns: u32) -> Result<()> {
        let w = self.class.word();
        let algorithm = if layout.fixed { "fixed" } else { "autofit" };
        self.add(&format!(r#"<w:tbl xmlns:w="{w}"><w:tblPr>"#))?;
        if let Some(floating) = layout.floating {
            self.add(&geometry::render_position(w, floating)?)?;
            if !floating.allow_overlap {
                self.add(&geometry::render_overlap(w, false))?;
            }
        }
        if layout.right_to_left {
            self.add("<w:bidiVisual/>")?;
        }
        if let Some(preferred) = layout.preferred_width {
            self.add(&geometry::render_width(w, "tblW", preferred))?;
        }
        if let Some(alignment) = layout.alignment {
            self.add(&geometry::render_alignment(w, alignment)?)?;
        }
        if let Some(indent) = layout.indent {
            self.add(&geometry::render_indent(w, indent))?;
        }
        if layout.lines != [None; 3] {
            self.add("<w:tblBorders>")?;
            for (tag, line) in ["top", "bottom", "insideH"].into_iter().zip(layout.lines) {
                if let Some(line) = line {
                    self.add(&border(tag, line)?)?;
                }
            }
            self.add("</w:tblBorders>")?;
        }
        self.add(&format!(r#"<w:tblLayout w:type="{algorithm}"/>"#))?;
        if let Some(value) = geometry::render_margins(w, "tblCellMar", layout.margins) {
            self.add(&value)?;
        }
        self.add("</w:tblPr>")?;
        self.add(&grid::render(&layout.widths, columns, w)?)
    }

    fn row(&mut self, layout: &TableLayout, index: u32) -> Result<()> {
        self.add("<w:tr>")?;
        let row = layout.rows.get(&index).copied().unwrap_or_default();
        if index < layout.header_rows || row != RowLayout::default() {
            self.add("<w:trPr>")?;
            for (side, count) in [("Before", row.before), ("After", row.after)] {
                if count > 0 {
                    self.add(&format!(r#"<w:grid{side} w:val="{count}"/>"#))?;
                }
            }
            for (name, width) in ["wBefore", "wAfter"].into_iter().zip(row.gaps) {
                if let Some(width) = width {
                    self.add(&geometry::render_width(self.class.word(), name, width))?;
                }
            }
            if row.keep_together {
                self.add("<w:cantSplit/>")?;
            }
            if let Some(height) = row.height {
                let rule = if row.exact { "exact" } else { "atLeast" };
                self.add(&format!(
                    r#"<w:trHeight w:val="{height}" w:hRule="{rule}"/>"#
                ))?;
            }
            if index < layout.header_rows {
                self.add("<w:tblHeader/>")?;
            }
            self.add("</w:trPr>")?;
        }
        Ok(())
    }

    fn cell(&mut self, slot: Slot<'_>, (row, column): (u32, u32)) -> Result<()> {
        let span = slot.cell.column_span;
        let style = slot.style;
        self.add("<w:tc>")?;
        if style.preferred_width.is_some()
            || style.margins.iter().any(Option::is_some)
            || span > 1
            || slot.first != slot.last
            || slot.ruled
            || style.borders.iter().any(Option::is_some)
            || style.fill.is_some()
            || style.vertical != VerticalAlign::Top
            || matches!(
                style.direction,
                CellDirection::TopToBottom | CellDirection::BottomToTop
            )
        {
            self.add("<w:tcPr>")?;
            if let Some(width) = style.preferred_width {
                self.add(&geometry::render_width(self.class.word(), "tcW", width))?;
            }
            if span > 1 {
                self.add(&format!(r#"<w:gridSpan w:val="{span}"/>"#))?;
            }
            if row > slot.first {
                self.add(r#"<w:vMerge w:val="continue"/>"#)?;
            } else if slot.last > slot.first {
                self.add(r#"<w:vMerge w:val="restart"/>"#)?;
            }
            self.decoration(slot, row)?;
            self.add("</w:tcPr>")?;
        }
        if row == slot.first {
            // Nothing in a table without a style can hold what one gives to the text of a cell.
            if style.story.is_empty() || super::update::styled(style) {
                return Err(Error::Unrepresentable);
            }
            let blocks = (self.blocks)((row, column))?;
            self.add(&blocks)?;
        } else {
            self.add("<w:p/>")?;
        }
        self.add("</w:tc>")
    }

    fn decoration(&mut self, slot: Slot<'_>, row: u32) -> Result<()> {
        let style = slot.style;
        let mut open = false;
        for (i, tag) in [(0, "top"), (3, "start"), (2, "bottom"), (1, "end")] {
            if (i == 0 && row != slot.first) || (i == 2 && row != slot.last) {
                continue;
            }
            let line = match style.borders[i] {
                Some(edge) => border(tag, edge)?,
                // The lines of the table itself would show here.
                None if i % 2 == 0 && slot.ruled => format!(r#"<w:{tag} w:val="nil"/>"#),
                None => continue,
            };
            if !open {
                self.add("<w:tcBorders>")?;
                open = true;
            }
            self.add(&line)?;
        }
        if open {
            self.add("</w:tcBorders>")?;
        }
        if let Some([r, g, b]) = style.fill {
            self.add(&format!(
                r#"<w:shd w:val="clear" w:fill="{r:02X}{g:02X}{b:02X}"/>"#
            ))?;
        }
        if let Some(value) = geometry::render_margins(self.class.word(), "tcMar", style.margins) {
            self.add(&value)?;
        }
        let direction = match (self.class, style.direction) {
            (Conformance::Strict, CellDirection::TopToBottom) => Some("rl"),
            (Conformance::Strict, CellDirection::BottomToTop) => Some("lr"),
            (Conformance::Transitional, CellDirection::TopToBottom) => Some("tbRl"),
            (Conformance::Transitional, CellDirection::BottomToTop) => Some("btLr"),
            _ => None,
        };
        if let Some(value) = direction {
            self.add(&format!(r#"<w:textDirection w:val="{value}"/>"#))?;
        }
        match style.vertical {
            VerticalAlign::Center => self.add(r#"<w:vAlign w:val="center"/>"#),
            VerticalAlign::Bottom => self.add(r#"<w:vAlign w:val="bottom"/>"#),
            VerticalAlign::Top => Ok(()),
        }
    }
}

fn border(tag: &str, edge: CellBorder) -> Result<String> {
    let kind = match edge.style {
        BorderStyle::Single => "single",
        BorderStyle::Double => "double",
        BorderStyle::Dotted => "dotted",
        BorderStyle::Dashed => "dashed",
    };
    let [r, g, b] = edge.color;
    let size = edge.width_eighth_pt;
    if !(2..=96).contains(&size) {
        return Err(Error::Unrepresentable);
    }
    Ok(format!(
        r#"<w:{tag} w:val="{kind}" w:sz="{size}" w:color="{r:02X}{g:02X}{b:02X}"/>"#
    ))
}
