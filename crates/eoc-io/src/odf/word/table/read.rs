use std::ops::Range;
use std::sync::Arc;

use eoc_model::{
    Alignment, BoxDesign, CellLayout, CellText, Format, LineSpacing, RowLayout, TextFormat,
};

use super::styles::Catalog;
use super::*;
use crate::odf::sheet::{extent, positive};

fn structural(node: Node<'_, '_>) -> Result<()> {
    if node.children().any(|c| {
        !(c.is_element() || c.is_text() && c.text().is_some_and(|s| s.trim_ascii().is_empty()))
    }) {
        return Err(Error::Unsupported);
    }
    Ok(())
}

fn attributes(node: Node<'_, '_>, catalog: &Catalog<'_, '_>, keys: &[&str]) -> Result<()> {
    catalog.known(listed(node, keys, catalog.guarded))?;
    Ok(())
}

fn listed(node: Node<'_, '_>, keys: &[&str], guarded: bool) -> Result<()> {
    structural(node)?;
    for a in node.attributes() {
        match (a.namespace(), a.name(), a.value()) {
            (Some(TABLE), name, _) if keys.contains(&name) => {}
            (Some(TABLE), "protected" | "protect" | "is-sub-table", "false" | "0") => {}
            (Some(TABLE), "protected" | "protect", "true" | "1") if guarded => {}
            (Some(TABLE), "visibility", "visible")
                if node.has_tag_name((TABLE, "table-column"))
                    || node.has_tag_name((TABLE, "table-row")) => {}
            (Some(OFFICE), "value-type", "string") if node.has_tag_name((TABLE, "table-cell")) => {}
            (Some(OFFICE), "string-value", _) if node.has_tag_name((TABLE, "table-cell")) => {}
            _ => return Err(Error::Unsupported),
        }
    }
    Ok(())
}

fn width(row: Node<'_, '_>) -> Result<u32> {
    let mut next = 0;
    for cell in row.children().filter(Node::is_element) {
        if !cell.has_tag_name((TABLE, "table-cell"))
            && !cell.has_tag_name((TABLE, "covered-table-cell"))
        {
            return Err(Error::Unsupported);
        }
        extent(cell, COL_REPEAT, &mut next, COLUMNS)?;
    }
    Ok(next)
}

struct Axes<'a, 'i> {
    columns: Vec<Option<&'a str>>,
    rows: Vec<(Range<u32>, Node<'a, 'i>)>,
    height: u32,
    layout: TableLayout,
}

fn axes<'a, 'i>(node: Node<'a, 'i>, catalog: &Catalog<'_, '_>) -> Result<Axes<'a, 'i>> {
    let style = catalog.values("table", node.attribute((TABLE, "style-name")))?;
    let mut declared = 0;
    let mut used = 0;
    let mut columns = Vec::new();
    let mut rows = Vec::new();
    let mut height = 0;
    let mut layout = TableLayout::default();
    for child in node.children().filter(Node::is_element) {
        let group = child.has_tag_name((TABLE, "table-columns"))
            || child.has_tag_name((TABLE, "table-rows"))
            || child.has_tag_name((TABLE, "table-header-rows"));
        let header = child.has_tag_name((TABLE, "table-header-rows"));
        let leading = height == 0;
        if header && !leading {
            catalog.known::<()>(Err(Error::Unsupported))?;
        }
        if group {
            attributes(child, catalog, &[])?;
            if child.first_element_child().is_none() {
                return Err(Error::InvalidXml);
            }
        }
        let members = (!group)
            .then_some(child)
            .into_iter()
            .chain(child.children().filter(|n| group && n.is_element()));
        for member in members {
            if member.has_tag_name((TABLE, "table-column")) {
                if height != 0 || (group && !child.has_tag_name((TABLE, "table-columns"))) {
                    return Err(Error::InvalidXml);
                }
                attributes(
                    member,
                    catalog,
                    &[COL_REPEAT, "style-name", "default-cell-style-name"],
                )?;
                if member.first_element_child().is_some() {
                    return Err(Error::Unsupported);
                }
                let span = extent(member, COL_REPEAT, &mut declared, COLUMNS)?;
                let props =
                    catalog.values("table-column", member.attribute((TABLE, "style-name")))?;
                let fixed = props
                    .optimal
                    .map_or(props.width.is_some(), |automatic| !automatic);
                if span.start == 0 {
                    layout.fixed = fixed;
                } else if layout.fixed != fixed || props.width.is_some() == layout.widths.is_empty()
                {
                    catalog.known::<()>(Err(Error::Unsupported))?;
                    layout.fixed |= fixed;
                }
                if let Some(n) = props.width {
                    layout.widths.resize(span.end as usize, n);
                }
                columns.resize(
                    span.end as usize,
                    member.attribute((TABLE, "default-cell-style-name")),
                );
            } else if member.has_tag_name((TABLE, "table-row")) {
                if child.has_tag_name((TABLE, "table-columns")) {
                    return Err(Error::InvalidXml);
                }
                attributes(
                    member,
                    catalog,
                    &[ROW_REPEAT, "style-name", "default-cell-style-name"],
                )?;
                let span = extent(member, ROW_REPEAT, &mut height, ROWS)?;
                used = used.max(width(member)?);
                rows.try_reserve(1).map_err(|_| Error::Limit)?;
                rows.push((span, member));
            } else if member.has_tag_name((TEXT, "soft-page-break")) {
                catalog.known::<()>(Err(Error::Unsupported))?;
            } else {
                return Err(Error::Unsupported);
            }
        }
        if header && leading {
            layout.header_rows = height;
        }
    }
    if declared == 0 {
        columns.resize(used as usize, None);
    } else if used > declared {
        return Err(Error::InvalidXml);
    }
    if height == 0 || columns.is_empty() {
        return Err(Error::Unsupported);
    }
    // Only some of the columns have a width.
    if layout.widths.len() != columns.len() {
        layout.widths.clear();
    }
    layout.alignment = style.align;
    layout.indent = style.indent;
    layout.right_to_left = style.right_to_left;
    if let Some(n) = style.width
        && u64::from(n) != layout.widths.iter().copied().map(u64::from).sum::<u64>()
    {
        catalog.known::<()>(Err(Error::Unsupported))?;
    }
    Ok(Axes {
        columns,
        rows,
        height,
        layout,
    })
}

struct Line<'f> {
    text: String,
    fonts: text::WordFontRanges<'f>,
    align: Option<Alignment>,
    height: Option<LineSpacing>,
    runs: Vec<TextFormat>,
}

/// On slides, a span directly in the paragraph with a style and nothing but text.
fn span(node: Node<'_, '_>) -> bool {
    node.has_tag_name((TEXT, "span"))
        && node.attributes().len() == 1
        && node.has_attribute((TEXT, "style-name"))
        && node
            .children()
            .all(|n| text::plain(n) && !n.has_tag_name((TEXT, "line-break")))
}

fn spans(node: Node<'_, '_>, catalog: &Catalog<'_, '_>, limit: usize) -> Result<Vec<TextFormat>> {
    let mut runs: Vec<TextFormat> = Vec::new();
    text::decode(node, limit, |piece, _, _, bytes| {
        let parent = piece.parent().filter(|n| n.has_tag_name((TEXT, "span")));
        let name = parent.and_then(|n| n.attribute((TEXT, "style-name")));
        let format = catalog.values("text", name)?.cell.format;
        if let Some(last) = runs.last_mut()
            && last.bytes.end == bytes.start
            && last.format == format
        {
            last.bytes.end = bytes.end;
        } else if runs.len() < MAX_EXPANDED_BYTES / size_of::<TextFormat>() {
            runs.push(TextFormat { bytes, format });
        } else {
            return Err(Error::Limit);
        }
        Ok(())
    })?;
    Ok(runs)
}

fn paragraph<'f>(
    node: Node<'_, '_>,
    catalog: &Catalog<'_, '_>,
    fonts: Option<&text::Fonts<'f, '_>>,
    limit: usize,
) -> Result<Line<'f>> {
    if node
        .attributes()
        .any(|a| a.namespace() != Some(TEXT) || a.name() != "style-name")
        || node.children().any(|n| {
            !(text::plain(n) || catalog.slides && span(n)) || n.has_tag_name((TEXT, "line-break"))
        })
    {
        return Err(Error::Unsupported);
    }
    let style = catalog.values("paragraph", node.attribute((TEXT, "style-name")))?;
    let (text, fonts) = match fonts {
        Some(fonts) => text::read_with_nodes(node, limit, fonts, |_| Ok(()))?,
        None => (text::read(node, limit)?, Vec::new()),
    };
    let runs = match catalog.slides {
        true => spans(node, catalog, limit)?,
        false => Vec::new(),
    };
    Ok(Line {
        text,
        fonts,
        runs,
        align: style.cell.horizontal,
        height: style.cell.line,
    })
}

struct Slot<'f> {
    columns: Range<u32>,
    cell: Option<Cell>,
    layout: CellLayout,
    fonts: text::WordFontRanges<'f>,
}

/// The cells of a table whose content is read as blocks, in reading order.
pub(super) type Places<'a, 'i> = Vec<((u32, u32), Node<'a, 'i>)>;

/// The grid and the looks of a table, and the cells with their content still to be read.
pub(super) fn frame<'a, 'i>(
    node: Node<'a, 'i>,
    catalog: &Catalog<'_, '_>,
    budget: &mut usize,
) -> Result<(Table, Places<'a, 'i>)> {
    attributes(node, catalog, &["name", "style-name"])?;
    let Axes {
        columns,
        rows,
        height,
        mut layout,
    } = axes(node, catalog)?;
    let width = columns.len() as u32;
    grid(height, width, budget)?;
    let mut table = Table::new(height, width)?;
    let mut occupied = vec![0; columns.len()];
    let mut places = Vec::new();
    for (span, row) in rows {
        let props = catalog
            .values("table-row", row.attribute((TABLE, "style-name")))?
            .row;
        let row_style = row.attribute((TABLE, "default-cell-style-name"));
        for r in span.clone() {
            if props != RowLayout::default() {
                charge(budget, size_of::<RowLayout>(), 1)?;
                layout.rows.insert(r, props);
            }
            let mut next = 0;
            for cell in row.children().filter(Node::is_element) {
                let across = extent(cell, COL_REPEAT, &mut next, COLUMNS)?;
                if cell.has_tag_name((TABLE, "covered-table-cell")) {
                    if across.clone().any(|c| occupied[c as usize] <= r) {
                        return Err(Error::InvalidXml);
                    }
                    continue;
                }
                attributes(
                    cell,
                    catalog,
                    &[COL_REPEAT, COL_SPAN, ROW_SPAN, "style-name"],
                )?;
                if (across.len() > 1 || span.len() > 1) && cell.first_element_child().is_some() {
                    return Err(Error::Unsupported);
                }
                for c in across {
                    let name = cell.attribute((TABLE, "style-name")).or(row_style);
                    let name = name.or(columns[c as usize]);
                    charge(budget, size_of::<CellLayout>(), 1)?;
                    layout
                        .cells
                        .insert((r, c), catalog.values("table-cell", name)?.cell);
                    let value = Cell {
                        row_span: positive(cell, ROW_SPAN)?,
                        column_span: positive(cell, COL_SPAN)?,
                        ..Cell::default()
                    };
                    let bottom = r.checked_add(value.row_span).filter(|&n| n <= height);
                    let right = c.checked_add(value.column_span).filter(|&n| n <= width);
                    let (Some(bottom), Some(right)) = (bottom, right) else {
                        return Err(Error::InvalidXml);
                    };
                    let taken = &mut occupied[c as usize..right as usize];
                    if taken.iter().any(|&n| n > r) {
                        return Err(Error::InvalidXml);
                    }
                    taken.fill(bottom);
                    if value != Cell::default() {
                        table.set(r, c, value)?;
                    }
                    places.try_reserve(1).map_err(|_| Error::Limit)?;
                    places.push(((r, c), cell));
                }
            }
            if next != width {
                catalog.known::<()>(Err(Error::Unsupported))?;
            }
        }
    }
    table.set_document_layout(layout)?;
    Ok((table, places))
}

fn slot<'f>(
    node: Node<'_, '_>,
    columns: Range<u32>,
    name: Option<&str>,
    (catalog, fonts): (&Catalog<'_, '_>, Option<&text::Fonts<'f, '_>>),
    budget: &mut usize,
    depth: usize,
) -> Result<Slot<'f>> {
    if node.has_tag_name((TABLE, "covered-table-cell")) {
        attributes(node, catalog, &[COL_REPEAT])?;
        if node.first_element_child().is_some() {
            return Err(Error::Unsupported);
        }
        return Ok(Slot {
            columns,
            cell: None,
            layout: CellLayout::default(),
            fonts: Vec::new(),
        });
    }
    attributes(
        node,
        catalog,
        &[COL_REPEAT, COL_SPAN, ROW_SPAN, "style-name"],
    )?;
    let mut layout = catalog.values("table-cell", name)?.cell;
    let mut cell = Cell {
        row_span: positive(node, ROW_SPAN)?,
        column_span: positive(node, COL_SPAN)?,
        ..Cell::default()
    };
    let mut count = 0u32;
    let mut horizontal = None;
    let mut spacing = None;
    let mut ranges = Vec::new();
    let mut runs: Vec<TextFormat> = Vec::new();
    for item in node.children().filter(Node::is_element) {
        if item.has_tag_name((TEXT, "p")) {
            if count > 0 {
                charge(budget, 1, 1)?;
                cell.text.push('\n');
            }
            let line = paragraph(item, catalog, fonts, *budget)?;
            let align = line.align.or(layout.horizontal);
            let height = line.height.or(layout.line);
            if count > 0 && (horizontal, spacing) != (align, height) {
                return Err(Error::Unsupported);
            }
            horizontal = align;
            spacing = height;
            charge(
                budget,
                line.text.len() + size_of_val(line.fonts.as_slice()),
                1,
            )?;
            let start = cell.text.len();
            charge(budget, size_of::<TextFormat>(), line.runs.len())?;
            runs.extend(line.runs.into_iter().filter_map(|run| {
                let format = run.format.beyond(&layout.format);
                let bytes = start + run.bytes.start..start + run.bytes.end;
                (!bytes.is_empty() && format != Format::default())
                    .then_some(TextFormat { bytes, format })
            }));
            ranges
                .try_reserve(line.fonts.len())
                .map_err(|_| Error::Limit)?;
            ranges.extend(
                line.fonts
                    .into_iter()
                    .map(|(bytes, family)| (start + bytes.start..start + bytes.end, family)),
            );
            cell.text
                .try_reserve(line.text.len())
                .map_err(|_| Error::Limit)?;
            cell.text.push_str(&line.text);
            count += 1;
        } else if item.has_tag_name((TABLE, "table")) {
            charge(budget, size_of::<(u32, Table)>(), 1)?;
            // The model records fonts for the cells of the outer table only.
            let (nested, _) = decode(item, catalog, None, budget, depth - 1)?;
            layout.nested.try_reserve(1).map_err(|_| Error::Limit)?;
            layout.nested.push((count, nested));
        } else {
            return Err(Error::Unsupported);
        }
    }
    if count > 0 {
        layout.horizontal = horizontal;
        layout.line = spacing;
    }
    if node
        .attribute((OFFICE, "string-value"))
        .is_some_and(|s| s != cell.text)
    {
        return Err(Error::Unsupported);
    }
    if !runs.is_empty() {
        layout.runs = Some(Arc::new(CellText {
            text: cell.text.clone(),
            design: BoxDesign::default(),
            formats: runs,
        }));
    }
    if layout != CellLayout::default() {
        charge(budget, size_of::<CellLayout>(), 1)?;
    }
    Ok(Slot {
        columns,
        cell: Some(cell),
        layout,
        fonts: ranges,
    })
}

fn row_slots<'f>(
    row: Node<'_, '_>,
    count: usize,
    columns: &[Option<&str>],
    (catalog, fonts): (&Catalog<'_, '_>, Option<&text::Fonts<'f, '_>>),
    budget: &mut usize,
    depth: usize,
) -> Result<Vec<Slot<'f>>> {
    let mut next = 0;
    let mut slots = Vec::new();
    let row_style = row.attribute((TABLE, "default-cell-style-name"));
    for cell in row.children().filter(Node::is_element) {
        let span = extent(cell, COL_REPEAT, &mut next, COLUMNS)?;
        let defaults = &columns[span.start as usize..span.end as usize];
        let mut name = cell.attribute((TABLE, "style-name")).or(row_style);
        if name.is_none() && cell.has_tag_name((TABLE, "table-cell")) {
            name = defaults[0];
            if defaults.iter().any(|s| *s != name) {
                return Err(Error::Unsupported);
            }
        }
        let copies = span.len().checked_mul(count).ok_or(Error::Limit)?;
        let initial = *budget / copies;
        let mut available = initial;
        let item = slot(cell, span, name, (catalog, fonts), &mut available, depth)?;
        charge(budget, initial - available, copies)?;
        slots.try_reserve(1).map_err(|_| Error::Limit)?;
        slots.push(item);
    }
    if next as usize != columns.len() {
        if row_style.is_some() || columns[next as usize..].iter().any(Option::is_some) {
            return Err(Error::Unsupported);
        }
        let layout = catalog.values("table-cell", None)?.cell;
        if layout != CellLayout::default() {
            charge(
                budget,
                size_of::<CellLayout>(),
                (columns.len() - next as usize)
                    .checked_mul(count)
                    .ok_or(Error::Limit)?,
            )?;
        }
        slots.push(Slot {
            columns: next..columns.len() as u32,
            cell: Some(Cell::default()),
            layout,
            fonts: Vec::new(),
        });
    }
    Ok(slots)
}

fn populate<'f>(
    table: &mut Table,
    layout: &mut TableLayout,
    occupied: &mut [u32],
    row: u32,
    slots: &[Slot<'f>],
    found: &mut Vec<CellFonts<'f>>,
) -> Result<()> {
    for slot in slots {
        for col in slot.columns.clone() {
            let Some(cell) = &slot.cell else {
                if occupied[col as usize] <= row {
                    return Err(Error::InvalidXml);
                }
                continue;
            };
            let bottom = row
                .checked_add(cell.row_span)
                .filter(|&n| n <= table.rows())
                .ok_or(Error::InvalidXml)?;
            let right = col
                .checked_add(cell.column_span)
                .filter(|&n| n <= table.columns())
                .ok_or(Error::InvalidXml)?;
            let targets = &mut occupied[col as usize..right as usize];
            if targets.iter().any(|&n| n > row) {
                return Err(Error::InvalidXml);
            }
            targets.fill(bottom);
            if !cell.text.is_empty() || cell.row_span > 1 || cell.column_span > 1 {
                table.set(row, col, cell.clone())?;
            }
            if slot.layout != CellLayout::default() {
                layout.cells.insert((row, col), slot.layout.clone());
            }
            if !slot.fonts.is_empty() {
                found.try_reserve(1).map_err(|_| Error::Limit)?;
                found.push(((row, col), slot.fonts.clone()));
            }
        }
    }
    Ok(())
}

pub(super) fn decode<'f>(
    node: Node<'_, '_>,
    catalog: &Catalog<'_, '_>,
    fonts: Option<&text::Fonts<'f, '_>>,
    budget: &mut usize,
    depth: usize,
) -> Result<(Table, Vec<CellFonts<'f>>)> {
    if depth == 0 {
        return Err(Error::Limit);
    }
    if !node.has_tag_name((TABLE, "table")) {
        return Err(Error::InvalidXml);
    }
    attributes(node, catalog, &["name", "style-name"])?;
    if node.has_attribute((TABLE, "name")) && depth != LEVELS {
        return Err(Error::Unsupported);
    }
    let Axes {
        columns,
        rows,
        height,
        mut layout,
    } = axes(node, catalog)?;
    let width = columns.len() as u32;
    grid(height, width, budget)?;
    let mut table = Table::new(height, width)?;
    let mut occupied = vec![0; columns.len()];
    let mut found = Vec::new();
    for (span, row) in rows {
        let props = catalog
            .values("table-row", row.attribute((TABLE, "style-name")))?
            .row;
        let slots = row_slots(row, span.len(), &columns, (catalog, fonts), budget, depth)?;
        if props != RowLayout::default() {
            charge(budget, size_of::<RowLayout>(), span.len())?;
        }
        for r in span {
            if props != RowLayout::default() {
                layout.rows.insert(r, props);
            }
            populate(
                &mut table,
                &mut layout,
                &mut occupied,
                r,
                &slots,
                &mut found,
            )?;
        }
    }
    table.set_document_layout(layout)?;
    Ok((table, found))
}
