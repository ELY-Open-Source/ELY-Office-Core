use eoc_model::{
    BorderStyle, Cell, CellBorder, CellDirection, CellKind, CellLayout, EMU_PER_PT, EMU_PER_TWIP,
    GridTracks, SheetPrintSettings, SlideRect, Table, TableLayout, VerticalAlign, WorksheetGrid,
};
use roxmltree::Node;
use std::collections::BTreeMap;

use super::{child, number, required, set_attribute};
use crate::opc::picture::measure;
use crate::slides::{MAX_EMU, design, text, text_target};
use crate::xml::{self, Edits, escape};
use crate::{Conformance, Error, MAX_EXPANDED_BYTES, Result};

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

/// Structure and text. The look of the cells comes with the design of the slide.
pub(super) fn read(node: Node<'_, '_>, a: &str, remaining: &mut usize) -> Result<Table> {
    let grid = required(node, a, "tblGrid")?;
    let columns = || xml::children(grid).filter(|c| c.has_tag_name((a, "gridCol")));
    let rows = || xml::children(node).filter(|c| c.has_tag_name((a, "tr")));
    let width = u32::try_from(columns().count()).map_err(|_| Error::Limit)?;
    let height = u32::try_from(rows().count()).map_err(|_| Error::Limit)?;
    dimensions(height, width)?;
    *remaining = remaining
        .checked_sub(
            height as usize * width as usize * (size_of::<Cell>() + size_of::<CellLayout>()),
        )
        .ok_or(Error::Limit)?;
    let mut table = Table::new(height, width)?;
    let props = child(node, a, "tblPr")?;
    if let Some(props) = props
        && flag(props, "rtl")?
    {
        table.grid_mut().rtl = true;
    }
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
        expected.rtl = grid.rtl;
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
                ground: layout.ground.clone(),
                ..TableLayout::default()
            };
        if !layout_ok || layout.cells.values().any(|cell| !writable(cell)) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

/// Whether a cell of a slide can state all of this. Its text takes the slide's own settings where
/// the cell states none.
fn writable(cell: &CellLayout) -> bool {
    cell == &CellLayout {
        margins: cell.margins,
        format: cell.format.clone(),
        horizontal: cell.horizontal,
        line: cell.line,
        flow: cell.flow.clone(),
        vertical: cell.vertical,
        direction: cell.direction,
        fill: cell.fill,
        transparency: cell.transparency,
        borders: cell.borders,
        runs: cell.runs.clone(),
        ..CellLayout::default()
    } && cell.direction != CellDirection::RightToLeft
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

/// The size that PowerPoint gives a table. It goes by the columns and rows and not by the frame.
pub(in crate::slides) fn extent(table: &Table) -> Option<[u64; 2]> {
    let grid = table.grid()?;
    let sum = |tracks: &GridTracks, count| {
        (0..count).try_fold(0_u64, |sum, i| sum.checked_add(tracks.size(i)?))
    };
    Some([
        sum(&grid.columns, table.columns())?,
        sum(&grid.rows, table.rows())?,
    ])
}

/// Columns and rows for a table of this size.
fn resized(table: &Table, rect: SlideRect) -> Result<Option<Table>> {
    let size = [rect.width_emu, rect.height_emu];
    let Some(old) = extent(table).filter(|old| *old != size) else {
        return Ok(None);
    };
    let mut table = table.clone();
    let counts = [table.columns(), table.rows()];
    let grid = table.grid_mut();
    for ((tracks, count), (new, old)) in [&mut grid.columns, &mut grid.rows]
        .into_iter()
        .zip(counts)
        .zip(size.into_iter().zip(old))
    {
        let place = |sum: u64| {
            ((u128::from(sum) * u128::from(new) + u128::from(old / 2)) / u128::from(old)) as u64
        };
        let mut sum = 0;
        for i in 0..count {
            let next = sum + tracks.size(i).unwrap_or(0);
            tracks.set_size(i..i + 1, Some(place(next) - place(sum)))?;
            sum = next;
        }
    }
    Ok(Some(table))
}

fn cell_layout(table: &Table, row: u32, col: u32) -> Option<&CellLayout> {
    table.document_layout()?.cells.get(&(row, col))
}

const SIDES: [&str; 4] = ["lnL", "lnR", "lnT", "lnB"];

fn line_xml(name: &str, line: Option<CellBorder>) -> String {
    let Some(line) = line else {
        return String::new();
    };
    let width = i64::from(line.width_eighth_pt) * EMU_PER_PT / 8;
    let [r, g, b] = line.color;
    let (compound, dash) = match line.style {
        BorderStyle::Single => ("sng", ""),
        BorderStyle::Double => ("dbl", ""),
        BorderStyle::Dotted => ("sng", r#"<a:prstDash val="sysDot"/>"#),
        BorderStyle::Dashed => ("sng", r#"<a:prstDash val="dash"/>"#),
    };
    format!(
        r#"<a:{name} w="{width}" cmpd="{compound}"><a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}"/></a:solidFill>{dash}</a:{name}>"#
    )
}

/// `borders` in the order left, right, top and bottom as the file counts them.
fn props_xml(
    layout: Option<&CellLayout>,
    borders: [Option<CellBorder>; 4],
    class: Conformance,
) -> String {
    let blank = CellLayout::default();
    let layout = layout.unwrap_or(&blank);
    let mut attributes = String::new();
    for (name, margin) in ["marT", "marR", "marB", "marL"].iter().zip(layout.margins) {
        if let Some(twips) = margin {
            let emu = i64::from(twips) * EMU_PER_TWIP;
            attributes.push_str(&format!(r#" {name}="{emu}""#));
        }
    }
    match layout.direction {
        CellDirection::TopToBottom => attributes.push_str(r#" vert="vert""#),
        CellDirection::BottomToTop => attributes.push_str(r#" vert="vert270""#),
        CellDirection::LeftToRight | CellDirection::RightToLeft => {}
    }
    match layout.vertical {
        VerticalAlign::Center => attributes.push_str(r#" anchor="ctr""#),
        VerticalAlign::Bottom => attributes.push_str(r#" anchor="b""#),
        VerticalAlign::Top => {}
    }
    let mut inner: String = SIDES
        .iter()
        .zip(borders)
        .map(|(name, line)| line_xml(name, line))
        .collect();
    if let Some([r, g, b]) = layout.fill {
        let clear = u32::from(layout.transparency);
        let alpha = if clear == 0 {
            String::new()
        } else {
            let share = measure(class, ((255 - clear) * 100_000 + 127) / 255);
            format!(r#"<a:alpha val="{share}"/>"#)
        };
        inner.push_str(&format!(
            r#"<a:solidFill><a:srgbClr val="{r:02X}{g:02X}{b:02X}">{alpha}</a:srgbClr></a:solidFill>"#
        ));
    }
    if attributes.is_empty() && inner.is_empty() {
        "<a:tcPr/>".into()
    } else {
        format!("<a:tcPr{attributes}>{inner}</a:tcPr>")
    }
}

/// The area of every place that a merged cell covers: its first row and column and their ends.
type Merged = BTreeMap<(u32, u32), [u32; 4]>;

fn merged(table: &Table) -> Merged {
    let mut places = BTreeMap::new();
    for ((row, column), cell) in table.merged_cells() {
        let (below, after) = (row + cell.row_span, column + cell.column_span);
        for r in row..below {
            for c in column..after {
                places.insert((r, c), [row, column, below, after]);
            }
        }
    }
    places
}

/// A line between two cells is written for both. PowerPoint draws that of the first.
fn borders(table: &Table, merged: &Merged, row: u32, column: u32) -> [Option<CellBorder>; 4] {
    let rtl = table.grid().is_some_and(|grid| grid.rtl);
    let anchor = |row: u32, column: u32| {
        let alone = [row, column, row + 1, column + 1];
        merged.get(&(row, column)).copied().unwrap_or(alone)
    };
    // Top, end, bottom and start, as the columns count.
    let sides = |row: u32, column: u32| {
        let [r, c, ..] = anchor(row, column);
        let [top, right, bottom, left] =
            cell_layout(table, r, c).map_or([None; 4], |cell| cell.borders);
        if rtl {
            [top, left, bottom, right]
        } else {
            [top, right, bottom, left]
        }
    };
    let [r, c, below, after] = anchor(row, column);
    let [top, end, bottom, start] = sides(row, column);
    let joined = |mine: Option<CellBorder>, other: Option<CellBorder>, first: bool| {
        if first {
            CellBorder::resolve(mine, other)
        } else {
            CellBorder::resolve(other, mine)
        }
    };
    let left = (column == c).then(|| match column.checked_sub(1) {
        Some(before) => joined(start, sides(row, before)[1], false),
        None => start,
    });
    let right = (column + 1 == after).then(|| {
        if after < table.columns() {
            joined(end, sides(row, after)[3], true)
        } else {
            end
        }
    });
    let above = (row == r).then(|| match row.checked_sub(1) {
        Some(before) => joined(top, sides(before, column)[2], false),
        None => top,
    });
    let under = (row + 1 == below).then(|| {
        if below < table.rows() {
            joined(bottom, sides(below, column)[0], true)
        } else {
            bottom
        }
    });
    [left, right, above, under].map(Option::flatten)
}

fn body_xml(text: &str, class: Conformance, look: Option<&CellLayout>) -> Result<String> {
    let a = class.drawing();
    let blank = CellLayout::default();
    let look = look.unwrap_or(&blank);
    if let Some(runs) = &look.runs {
        return design::cell_body(look, &runs.moved(text), class);
    }
    let [paragraph, run, end] = design::cell_text(look, class)?;
    let mut xml = format!(r#"<a:txBody xmlns:a="{a}"><a:bodyPr/><a:lstStyle/>"#);
    for line in text.split('\n') {
        if line.is_empty() && paragraph.is_empty() && end.is_empty() {
            xml.push_str("<a:p/>");
        } else if line.is_empty() {
            xml.push_str(&format!("<a:p>{paragraph}{end}</a:p>"));
        } else {
            xml.push_str(&format!("<a:p>{paragraph}<a:r>{run}<a:t>"));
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

/// A table states its whole look itself. Without this style PowerPoint would add a grid of lines.
const PLAIN: &str = "{2D5ABB26-0587-4C30-8999-92F81FD0307C}";

pub(super) fn create(table: &Table, rect: SlideRect, class: Conformance) -> Result<String> {
    validate(table)?;
    let fitted = resized(table, rect)?;
    let table = fitted.as_ref().unwrap_or(table);
    let a = class.drawing();
    let rows = table.rows();
    let cols = table.columns();
    let rtl = if table.grid().is_some_and(|grid| grid.rtl) {
        r#" rtl="1""#
    } else {
        ""
    };
    let ground = table.document_layout().and_then(|l| l.ground.as_ref());
    let ground = ground
        .map(|fill| design::fill_markup(fill, class))
        .transpose()?
        .unwrap_or_default();
    let mut xml = format!(
        r#"<a:tbl xmlns:a="{a}"><a:tblPr{rtl}>{ground}<a:tableStyleId>{PLAIN}</a:tableStyleId></a:tblPr><a:tblGrid>"#
    );
    for c in 0..cols {
        let w = track(table.grid().map(|g| &g.columns), c, cols, rect.width_emu)?;
        xml.push_str(&format!(r#"<a:gridCol w="{w}"/>"#));
    }
    xml.push_str("</a:tblGrid>");
    let mut active = vec![None::<Span>; cols as usize];
    let merged = merged(table);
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
            let look = cell_layout(table, row, col);
            let body = body_xml(cell.map_or("", |c| c.text.as_str()), class, look)?;
            let props = props_xml(look, borders(table, &merged, row, col), class);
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

fn update_text(
    cell: Node<'_, '_>,
    class: Conformance,
    (look, value): (Option<&CellLayout>, &str),
    edits: &mut Edits,
) -> Result<()> {
    let a = class.drawing();
    let Some(body) = child(cell, a, "txBody")? else {
        let body = body_xml(value, class, look)?;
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
    } else if original(body) == body_xml(&text(body, a)?, class, look)? {
        edits.replace(body.range(), body_xml(value, class, look)?);
    } else {
        edits.replace(body.range(), design::changed_cell(body, class, value)?);
    }
    Ok(())
}

pub(super) fn update(
    node: Node<'_, '_>,
    class: Conformance,
    old: &Table,
    new: &Table,
    rect: SlideRect,
    edits: &mut Edits,
) -> Result<()> {
    validate(new)?;
    let fitted = resized(new, rect)?;
    let new = fitted.as_ref().unwrap_or(new);
    let a = class.drawing();
    let rtl = |table: &Table| table.grid().is_some_and(|grid| grid.rtl);
    let spans = |((r, c), cell): ((u32, u32), &Cell)| (r, c, cell.row_span, cell.column_span);
    if old.rows() != new.rows()
        || old.columns() != new.columns()
        || old.document_layout() != new.document_layout()
        || rtl(old) != rtl(new)
        || !old
            .merged_cells()
            .map(spans)
            .eq(new.merged_cells().map(spans))
    {
        if original(node) != create(old, rect, class)? {
            return Err(Error::Unrepresentable);
        }
        edits.replace(node.range(), create(new, rect, class)?);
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
                update_text(cell, class, (cell_layout(old, row, col), after), edits)?;
            }
        }
    }
    Ok(())
}
