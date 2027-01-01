use std::collections::BTreeMap;

use eoc_model::{
    Alignment, BorderStyle, Cell, CellDirection, CellLayout, Format, LineSpacing, RowLayout, Table,
    TableLayout, VerticalAlign,
};

use super::{MAX_DEPTH, MAX_EXPANDED_BYTES, geometry, grid};
use crate::{Conformance, Error, Result, word, xml};

// Keep the writer within xml::parse's node limit even when the model is sparse.
const MAX_NODES: usize = 2_000_000;

struct Writer {
    xml: String,
    nodes: usize,
    class: Conformance,
}

pub(super) fn encode(table: &Table, class: Conformance) -> Result<String> {
    let mut writer = Writer {
        xml: String::new(),
        nodes: MAX_NODES - 1,
        class,
    };
    writer.table(table, 1)?;
    xml::parse(&writer.xml)?;
    Ok(writer.xml)
}

#[derive(Clone, Copy)]
struct Slot<'a> {
    cell: &'a Cell,
    style: &'a CellLayout,
    first: u32,
    last: u32,
}

pub(super) fn spacing(w: &str, line: LineSpacing) -> String {
    let (value, rule) = match line {
        LineSpacing::Auto(n) => (n, "auto"),
        LineSpacing::AtLeast(n) => (n, "atLeast"),
        LineSpacing::Exact(n) => (n, "exact"),
    };
    format!(r#"<w:spacing xmlns:w="{w}" w:line="{value}" w:lineRule="{rule}"/>"#)
}

impl Writer {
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

    fn table(&mut self, table: &Table, depth: u8) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::Limit);
        }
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
            let mut column = 0;
            while column < table.columns() {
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
                        }
                    }
                };
                if row < slot.last {
                    active.insert(column, slot);
                }
                let end = column + slot.cell.column_span;
                self.cell(slot, row, depth)?;
                column = end;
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
        if let Some(preferred) = layout.preferred_width {
            self.add(&geometry::render_width(w, "tblW", preferred))?;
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

    fn cell(&mut self, slot: Slot<'_>, row: u32, depth: u8) -> Result<()> {
        let span = slot.cell.column_span;
        let style = slot.style;
        self.add("<w:tc>")?;
        if style.preferred_width.is_some()
            || style.margins.iter().any(Option::is_some)
            || span > 1
            || slot.first != slot.last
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
            self.content(style, &slot.cell.text, depth)?;
        } else {
            self.add("<w:p/>")?;
        }
        self.add("</w:tc>")
    }

    fn decoration(&mut self, slot: Slot<'_>, row: u32) -> Result<()> {
        let style = slot.style;
        let mut open = false;
        for (i, tag) in [(0, "top"), (3, "start"), (2, "bottom"), (1, "end")] {
            let Some(edge) = style.borders[i] else {
                continue;
            };
            if (i == 0 && row != slot.first) || (i == 2 && row != slot.last) {
                continue;
            }
            if !open {
                self.add("<w:tcBorders>")?;
                open = true;
            }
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
            self.add(&format!(
                r#"<w:{tag} w:val="{kind}" w:sz="{size}" w:color="{r:02X}{g:02X}{b:02X}"/>"#
            ))?;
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

    fn content(&mut self, style: &CellLayout, text: &str, depth: u8) -> Result<()> {
        let mut nested = style.nested.iter().peekable();
        let mut count = 0;
        let format = if style.format == Format::default() {
            String::new()
        } else {
            let w = self.class.word();
            let source = format!(r#"<w:rPr xmlns:w="{w}"/>"#);
            let root = xml::parse(&source)?;
            let properties =
                word::properties::render_format(root.root_element(), w, &style.format)?;
            let raw = format!(r#"<w:rPr xmlns:w="{w}">{properties}</w:rPr>"#);
            if word::properties::read_format(xml::parse(&raw)?.root_element(), w)? != style.format {
                return Err(Error::Unrepresentable);
            }
            raw
        };
        for line in text.split('\n') {
            while let Some((_, child)) = nested.next_if(|(at, _)| *at == count) {
                self.table(child, depth + 1)?;
            }
            count += 1;
            if line.len() > MAX_EXPANDED_BYTES - self.xml.len() {
                return Err(Error::Limit);
            }
            let rtl = style.direction == CellDirection::RightToLeft;
            let flowed = rtl || style.horizontal.is_some() || style.line.is_some();
            if !flowed && format.is_empty() {
                self.add(&word::new_paragraph("w:", line)?)?;
                continue;
            }
            self.add("<w:p>")?;
            if flowed {
                self.add("<w:pPr>")?;
            }
            if rtl {
                self.add("<w:bidi/>")?;
            }
            if let Some(line) = style.line {
                self.add(&spacing(self.class.word(), line))?;
            }
            if let Some(align) = style.horizontal {
                let name = match align {
                    Alignment::Start => "start",
                    Alignment::Center => "center",
                    Alignment::End => "end",
                    Alignment::Justify => "both",
                    Alignment::Distribute => "distribute",
                };
                self.add(&format!(r#"<w:jc w:val="{name}"/>"#))?;
            }
            if flowed {
                self.add("</w:pPr>")?;
            }
            if !line.is_empty() || !format.is_empty() {
                self.add("<w:r>")?;
                self.add(&format)?;
                self.add(&word::content("w:", line)?)?;
                self.add("</w:r>")?;
            }
            self.add("</w:p>")?;
        }
        for (position, child) in nested {
            if *position != count {
                return Err(Error::Unrepresentable);
            }
            self.table(child, depth + 1)?;
        }
        Ok(())
    }
}
