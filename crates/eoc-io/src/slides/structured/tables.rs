use eoc_model::{
    Cell, CellKind, CellLayout, GridTracks, SheetPrintSettings, SlideRect, Table, TableLayout,
    VerticalAlign, WorksheetGrid,
};
use roxmltree::Node;

use super::{child, number, required, set_attribute};
use crate::slides::{MAX_EMU, text, text_target};
use crate::xml::{self, Edits, escape};
use crate::{Error, MAX_EXPANDED_BYTES, Result};

fn dimensions(rows: u32, columns: u32) -> Result<()> {
    if rows == 0 || columns == 0 {
        return Err(Error::InvalidXml);
    }
    if u64::from(rows) * u64::from(columns) > 1_048_576 {
        return Err(Error::Limit);
    }
    Ok(())
}

fn size(node: Node<'_, '_>, name: &str) -> Result<u64> {
    let value = number(node, name)?;
    if !(1..=MAX_EMU).contains(&value) {
        return Err(Error::Unsupported);
    }
    Ok(value)
}

fn flag(node: Node<'_, '_>, name: &str) -> Result<bool> {
    match node.attribute(name) {
        None | Some("0" | "false") => Ok(false),
        Some("1" | "true") => Ok(true),
        _ => Err(Error::InvalidXml),
    }
}

fn span(node: Node<'_, '_>, name: &str) -> Result<u32> {
    match node.attribute(name) {
        None => Ok(1),
        Some(_) => number(node, name),
    }
}

#[derive(Clone, Copy)]
struct Span {
    row: u32,
    col: u32,
    bottom: u32,
    right: u32,
}

impl Span {
    fn start(row: u32, col: u32, h: u32, w: u32) -> Result<Self> {
        let bottom = row.checked_add(h).ok_or(Error::InvalidXml)?;
        let right = col.checked_add(w).ok_or(Error::InvalidXml)?;
        if row == bottom || col == right {
            return Err(Error::InvalidXml);
        }
        Ok(Self {
            row,
            col,
            bottom,
            right,
        })
    }

    fn check(self, node: Node<'_, '_>, row: u32, col: u32) -> Result<()> {
        let row_span = span(node, "rowSpan")?;
        let col_span = span(node, "gridSpan")?;
        if flag(node, "vMerge")? != (row > self.row)
            || flag(node, "hMerge")? != (col > self.col)
            || (row_span != 1 && (self.row != row || row_span != self.bottom - self.row))
            || (col_span != 1 && (self.col != col || col_span != self.right - self.col))
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    fn attributes(self, row: u32, col: u32) -> String {
        let mut attrs = String::new();
        if self.row < row {
            attrs.push_str(r#" vMerge="1""#);
        } else if self.bottom - row > 1 {
            attrs.push_str(&format!(r#" rowSpan="{}""#, self.bottom - row));
        }
        if self.col < col {
            attrs.push_str(r#" hMerge="1""#);
        } else if self.right - col > 1 {
            attrs.push_str(&format!(r#" gridSpan="{}""#, self.right - col));
        }
        attrs
    }
}

fn properties(props: Node<'_, '_>, a: &str) -> Result<CellLayout> {
    let vertical = match props.attribute("anchor") {
        Some("ctr") => VerticalAlign::Center,
        Some("b") => VerticalAlign::Bottom,
        _ => VerticalAlign::Top,
    };
    let mut fill = None;
    if let Some(solid) = child(props, a, "solidFill")?
        && let Some(rgb) = child(solid, a, "srgbClr")?
        && !rgb.children().any(|n| n.is_element())
    {
        let value = rgb.attribute("val").ok_or(Error::InvalidXml)?;
        if value.len() != 6 || !value.is_ascii() {
            return Err(Error::InvalidXml);
        }
        let [_, r, g, b] = u32::from_str_radix(value, 16)
            .map_err(|_| Error::InvalidXml)?
            .to_be_bytes();
        fill = Some([r, g, b]);
    }
    Ok(CellLayout {
        vertical,
        fill,
        ..CellLayout::default()
    })
}

pub(super) fn read(node: Node<'_, '_>, a: &str, remaining: &mut usize) -> Result<Table> {
    let grid = required(node, a, "tblGrid")?;
    let columns = || xml::children(grid).filter(|c| c.has_tag_name((a, "gridCol")));
    let rows = || xml::children(node).filter(|c| c.has_tag_name((a, "tr")));
    let width = u32::try_from(columns().count()).map_err(|_| Error::Limit)?;
    let height = u32::try_from(rows().count()).map_err(|_| Error::Limit)?;
    dimensions(height, width)?;
    *remaining = remaining
        .checked_sub(height as usize * width as usize * std::mem::size_of::<Cell>())
        .ok_or(Error::Limit)?;
    let mut table = Table::new(height, width)?;
    let mut layout = TableLayout::default();
    for (col, column) in (0..width).zip(columns()) {
        table
            .grid_mut()
            .columns
            .set_size(col..col + 1, Some(size(column, "w")?))?;
    }
    let mut active = vec![None::<Span>; width as usize];
    let mut merged = Vec::new();
    for (row, line) in (0..height).zip(rows()) {
        table
            .grid_mut()
            .rows
            .set_size(row..row + 1, Some(size(line, "h")?))?;
        let mut cells = xml::children(line).filter(|c| c.has_tag_name((a, "tc")));
        for col in 0..width {
            let node = cells.next().ok_or(Error::Unsupported)?;
            let value = child(node, a, "txBody")?
                .map(|body| text(body, a))
                .transpose()?
                .unwrap_or_default();
            *remaining = remaining.checked_sub(value.len()).ok_or(Error::Limit)?;
            if let Some(area) = active[col as usize].filter(|s| s.bottom > row) {
                area.check(node, row, col)?;
                if !value.is_empty() {
                    return Err(Error::Unsupported);
                }
                continue;
            }
            let h = span(node, "rowSpan")?;
            let w = span(node, "gridSpan")?;
            let area = Span::start(row, col, h, w)?;
            if area.bottom > height || area.right > width {
                return Err(Error::InvalidXml);
            }
            area.check(node, row, col)?;
            if let Some(props) = child(node, a, "tcPr")? {
                let props = properties(props, a)?;
                if props != CellLayout::default() {
                    layout.cells.insert((row, col), props);
                }
            }
            let cell = Cell {
                text: value,
                row_span: h,
                column_span: w,
                style: None,
            };
            if h > 1 || w > 1 {
                let tracks = &mut active[col as usize..area.right as usize];
                if tracks.iter().flatten().any(|s| s.bottom > row) {
                    return Err(Error::InvalidXml);
                }
                tracks.fill(Some(area));
                merged.push((row, col, cell));
            } else if !cell.text.is_empty() {
                table.set(row, col, cell)?;
            }
        }
        if cells.next().is_some() {
            return Err(Error::Unsupported);
        }
    }
    // Insert merged anchors in reverse order to avoid rescanning earlier merges for each plain cell.
    for (row, col, cell) in merged.into_iter().rev() {
        table.set(row, col, cell)?;
    }
    table.set_document_layout(layout)?;
    Ok(table)
}

fn validate(table: &Table) -> Result<()> {
    dimensions(table.rows(), table.columns())?;
    if !table.annotations().is_empty()
        || !table.filters().is_empty()
        || !table.structured_tables().is_empty()
        || !table.pivots().is_empty()
        || !table.formula_regions().is_empty()
        || table.number_formats().next().is_some()
        || table.print_settings() != &SheetPrintSettings::default()
        || table.cells().any(|((r, c), cell)| {
            cell.style.is_some()
                || !matches!(table.cell_kind(r, c), CellKind::Blank | CellKind::Text)
        })
    {
        return Err(Error::Unrepresentable);
    }
    if let Some(grid) = table.grid() {
        let mut expected = WorksheetGrid::default();
        expected.rows = grid.rows.clone();
        expected.columns = grid.columns.clone();
        if grid != &expected
            || [&grid.rows, &grid.columns].iter().any(|track| {
                track.hidden().next().is_some()
                    || track.filtered().next().is_some()
                    || track.groups().next().is_some()
            })
        {
            return Err(Error::Unrepresentable);
        }
    }
    if let Some(layout) = table.document_layout() {
        let layout_ok = layout
            == &TableLayout {
                cells: layout.cells.clone(),
                ..TableLayout::default()
            };
        if !layout_ok
            || layout.cells.values().any(|cell| {
                cell != &CellLayout {
                    vertical: cell.vertical,
                    fill: cell.fill,
                    ..CellLayout::default()
                }
            })
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn track(grid: Option<&GridTracks>, i: u32, count: u32, extent: u64) -> Result<u64> {
    let count = u64::from(count);
    let value = grid
        .and_then(|tracks| tracks.size(i))
        .unwrap_or_else(|| extent / count + u64::from(u64::from(i) < extent % count));
    if !(1..=MAX_EMU).contains(&value) {
        return Err(Error::Unrepresentable);
    }
    Ok(value)
}

fn cell_layout(table: &Table, row: u32, col: u32) -> Option<&CellLayout> {
    table.document_layout()?.cells.get(&(row, col))
}

fn props_xml(layout: Option<&CellLayout>) -> String {
    let Some(layout) = layout else {
        return "<a:tcPr/>".into();
    };
    let anchor = match layout.vertical {
        VerticalAlign::Center => "ctr",
        VerticalAlign::Bottom => "b",
        VerticalAlign::Top => "t",
    };
    let fill = layout
        .fill
        .map(|[r, g, b]| {
            format!(r#"<a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:solidFill>"#)
        })
        .unwrap_or_default();
    format!(r#"<a:tcPr anchor="{anchor}">{fill}</a:tcPr>"#)
}

fn body_xml(text: &str, a: &str) -> Result<String> {
    let mut xml = format!(r#"<a:txBody xmlns:a="{a}"><a:bodyPr/><a:lstStyle/>"#);
    for line in text.split('\n') {
        if line.is_empty() {
            xml.push_str("<a:p/>");
        } else {
            xml.push_str("<a:p><a:r><a:t>");
            xml.push_str(&escape(line)?);
            xml.push_str("</a:t></a:r></a:p>");
        }
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    xml.push_str("</a:txBody>");
    Ok(xml)
}

pub(super) fn create(table: &Table, rect: SlideRect, a: &str) -> Result<String> {
    validate(table)?;
    let rows = table.rows();
    let cols = table.columns();
    let mut xml = format!(r#"<a:tbl xmlns:a="{a}"><a:tblPr/><a:tblGrid>"#);
    for c in 0..cols {
        let w = track(table.grid().map(|g| &g.columns), c, cols, rect.width_emu)?;
        xml.push_str(&format!(r#"<a:gridCol w="{w}"/>"#));
    }
    xml.push_str("</a:tblGrid>");
    let mut active = vec![None::<Span>; cols as usize];
    for row in 0..rows {
        let h = track(table.grid().map(|g| &g.rows), row, rows, rect.height_emu)?;
        xml.push_str(&format!(r#"<a:tr h="{h}">"#));
        for col in 0..cols {
            let cell = table.cell(row, col);
            if let Some(cell) = cell
                && (cell.row_span > 1 || cell.column_span > 1)
            {
                let area = Span::start(row, col, cell.row_span, cell.column_span)?;
                active[col as usize..area.right as usize].fill(Some(area));
            }
            let attrs = active[col as usize]
                .filter(|s| s.bottom > row)
                .map(|area| area.attributes(row, col))
                .unwrap_or_default();
            let body = body_xml(cell.map_or("", |c| c.text.as_str()), a)?;
            let props = props_xml(cell_layout(table, row, col));
            if xml.len() + attrs.len() + body.len() + props.len() + 32 > MAX_EXPANDED_BYTES {
                return Err(Error::Limit);
            }
            xml.push_str(&format!("<a:tc{attrs}>{body}{props}</a:tc>"));
        }
        xml.push_str("</a:tr>");
    }
    xml.push_str("</a:tbl>");
    Ok(xml)
}

fn original<'a>(node: Node<'a, '_>) -> &'a str {
    &node.document().input_text()[node.range()]
}

fn update_text(cell: Node<'_, '_>, a: &str, value: &str, edits: &mut Edits) -> Result<()> {
    let Some(body) = child(cell, a, "txBody")? else {
        let body = body_xml(value, a)?;
        if let Some(first) = cell.first_element_child() {
            let at = first.range().start;
            edits.replace(at..at, body);
        } else {
            edits.append(cell, body)?;
        }
        return Ok(());
    };
    if !value.contains('\n')
        && let Ok((paragraph, target)) = text_target(body, a)
    {
        let value = escape(value)?;
        if let Some(target) = target {
            edits.set_inner(target, value)?;
        } else {
            let run = format!(r#"<a:r xmlns:a="{a}"><a:t>{value}</a:t></a:r>"#);
            if let Some(end) = child(paragraph, a, "endParaRPr")? {
                let at = end.range().start;
                edits.replace(at..at, run);
            } else {
                edits.append(paragraph, run)?;
            }
        }
    } else if original(body) == body_xml(&text(body, a)?, a)? {
        edits.replace(body.range(), body_xml(value, a)?);
    } else {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(super) fn update(
    node: Node<'_, '_>,
    a: &str,
    old: &Table,
    new: &Table,
    rect: SlideRect,
    edits: &mut Edits,
) -> Result<()> {
    validate(new)?;
    let spans = |((r, c), cell): ((u32, u32), &Cell)| (r, c, cell.row_span, cell.column_span);
    if old.rows() != new.rows()
        || old.columns() != new.columns()
        || old.document_layout() != new.document_layout()
        || !old
            .merged_cells()
            .map(spans)
            .eq(new.merged_cells().map(spans))
    {
        if original(node) != create(old, rect, a)? {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), create(new, rect, a)?);
        return Ok(());
    }
    let grid = required(node, a, "tblGrid")?;
    for (col, node) in
        (0..new.columns()).zip(xml::children(grid).filter(|n| n.has_tag_name((a, "gridCol"))))
    {
        let w = track(
            new.grid().map(|g| &g.columns),
            col,
            new.columns(),
            rect.width_emu,
        )?;
        if size(node, "w")? != w {
            set_attribute(node, "w", &w.to_string(), edits)?;
        }
    }
    for (row, line) in
        (0..new.rows()).zip(xml::children(node).filter(|n| n.has_tag_name((a, "tr"))))
    {
        let h = track(
            new.grid().map(|g| &g.rows),
            row,
            new.rows(),
            rect.height_emu,
        )?;
        if size(line, "h")? != h {
            set_attribute(line, "h", &h.to_string(), edits)?;
        }
        for (col, cell) in
            (0..new.columns()).zip(xml::children(line).filter(|n| n.has_tag_name((a, "tc"))))
        {
            let before = old.cell(row, col).map_or("", |c| c.text.as_str());
            let after = new.cell(row, col).map_or("", |c| c.text.as_str());
            if before != after {
                update_text(cell, a, after, edits)?;
            }
        }
    }
    Ok(())
}
