//! Worksheet geometry, view panes and protection (ISO/IEC 29500-1 §18.3.1).
mod data;
mod locks;
mod outline;
mod save;
pub(super) use save::style_columns;
#[cfg(test)]
mod tests;
mod view;

use std::ops::Range;

use eoc_model::{SheetPermissions, SheetProtection, StoredKey, Table, WorksheetGrid};
use roxmltree::Node;

use super::constraints::{self, Formats, flag};
use super::{COLUMNS, ROWS, child, children, column_emu, number, reference};
use crate::opc::picture::set_attribute;
use crate::xml::Edits;
use crate::xml::blocks::{Blocks, List};
use crate::{Error, Result};

pub(super) fn column(node: Node<'_, '_>) -> Result<Range<u32>> {
    let first = number(node.attribute("min").ok_or(Error::InvalidXml)?)?;
    let end = number(node.attribute("max").ok_or(Error::InvalidXml)?)?;
    if first == 0 || end < first || end > COLUMNS {
        return Err(Error::InvalidXml);
    }
    Ok(first - 1..end)
}

pub(super) fn row_style(row: Node<'_, '_>) -> Result<Option<u32>> {
    let index = row.attribute("s").map(number).transpose()?;
    Ok((flag(row, "customFormat")? == Some(true)).then_some(index.unwrap_or(0)))
}

/// A newly allocated cell must carry the row/column default in its own s attribute.
pub(super) fn inherited_style(
    sheet: Node<'_, '_>,
    row: Node<'_, '_>,
    col: u32,
) -> Result<Option<u32>> {
    if let Some(style) = row_style(row)? {
        return Ok(Some(style));
    }
    for list in children(sheet, "cols") {
        for node in children(list, "col") {
            if column(node)?.contains(&col) {
                return node.attribute("style").map(number).transpose();
            }
        }
    }
    Ok(None)
}

pub(super) fn protection(sheet: Node<'_, '_>) -> Result<SheetProtection> {
    locks::protection(sheet)
}

pub(super) fn key(sheet: Node<'_, '_>) -> Result<Option<StoredKey>> {
    locks::key(sheet)
}

pub(super) fn permissions(sheet: Node<'_, '_>) -> Result<SheetPermissions> {
    locks::permissions(sheet)
}

/// The worksheet with these permissions in its protection. Without protection they say nothing.
pub(super) fn permit(
    source: String,
    ns: &str,
    protection: SheetProtection,
    wanted: SheetPermissions,
) -> Result<String> {
    if protection == SheetProtection::None {
        return Ok(source);
    }
    let body = Blocks::split(&source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = super::root(&doc, ns, "worksheet")?;
    if locks::permissions(sheet)? == wanted {
        return Ok(source);
    }
    let mut edits = Edits::default();
    locks::permit(sheet, wanted, &mut edits)?;
    let output = edits.apply(&source)?;
    let body = Blocks::split(&output, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    if locks::permissions(super::root(&doc, ns, "worksheet")?)? != wanted {
        return Err(Error::Unrepresentable);
    }
    Ok(output)
}

pub(super) fn geometry(sheet: &str, ns: &str) -> Result<WorksheetGrid> {
    let body = Blocks::split(sheet, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    data::geometry(&body, super::root(&doc, ns, "worksheet")?)
}

/// Track geometry, styles and cell number formats, gathered over the blocks of one worksheet.
pub(super) struct Reader {
    data: data::Reader,
    budget: usize,
}

impl Reader {
    pub fn new(sheet: Node<'_, '_>, formats: &Formats<'_>) -> Result<Self> {
        Ok(Self {
            data: data::Reader::new(sheet, Some(formats))?,
            budget: crate::MAX_EXPANDED_BYTES,
        })
    }

    pub fn rows(
        &mut self,
        sheet: Node<'_, '_>,
        first: u32,
        table: &mut Table,
        formats: &Formats<'_>,
    ) -> Result<u32> {
        let budget = &mut self.budget;
        self.data
            .rows(sheet, first, Some(formats), |row, column, code| {
                *budget = budget.checked_sub(code.len()).ok_or(Error::Limit)?;
                Ok(table.set_number_format(row, column, Some(code.to_owned()))?)
            })
    }

    pub fn finish(
        self,
        sheet: Node<'_, '_>,
        table: &mut Table,
        formats: &Formats<'_>,
    ) -> Result<()> {
        let mut grid = self.data.finish(sheet, Some(formats))?;
        view::read(sheet, &mut grid)?;
        constraints::public_ranges(sheet, |rows, cols| Ok(grid.set_locked(rows, cols, false)?))?;
        grid.validate(table.rows(), table.columns())?;
        if grid != WorksheetGrid::default() || table.grid().is_some() {
            *table.grid_mut() = grid;
        }
        Ok(())
    }
}

/// Reads the tracks and cell formats of a whole worksheet.
pub(super) fn formats(source: &str, formats: &mut Formats<'_>) -> Result<Table> {
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = doc.root_element();
    let mut table = Table::new(ROWS, COLUMNS)?;
    formats.load_columns(sheet)?;
    let mut reader = Reader::new(sheet, formats)?;
    body.visit("", sheet, |sheet, first, _| {
        formats.load_rows(sheet, first)?;
        reader.rows(sheet, first, &mut table, formats)
    })?;
    reader.finish(sheet, &mut table, formats)?;
    Ok(table)
}

fn clear(node: Node<'_, '_>, key: &str, edits: &mut Edits) {
    if let Some(attr) = node.attribute_node(key) {
        edits.replace(attr.range(), String::new());
    }
}

pub(super) fn after(
    root: Node<'_, '_>,
    preceding: &[&str],
    text: String,
    edits: &mut Edits,
) -> Result<()> {
    let mut pos = None;
    for n in root.children().filter(Node::is_element) {
        if n.tag_name().namespace() == root.tag_name().namespace()
            && preceding.contains(&n.tag_name().name())
        {
            pos = Some(n.range().end);
        }
    }
    let pos = pos
        .or_else(|| root.first_element_child().map(|n| n.range().start))
        .ok_or(Error::InvalidXml)?;
    edits.replace(pos..pos, text);
    Ok(())
}

const BEFORE_FORMAT: &[&str] = &["sheetPr", "dimension", "sheetViews"];

fn drop_empty_columns(source: String, ns: &str) -> Result<String> {
    let doc = crate::xml::parse(&source)?;
    let sheet = super::root(&doc, ns, "worksheet")?;
    let mut edits = Edits::default();
    for list in children(sheet, "cols").filter(|list| children(*list, "col").next().is_none()) {
        edits.replace(list.range(), String::new());
    }
    edits.apply(&source)
}

pub(super) fn write(
    old: &Table,
    new: &Table,
    old_protection: SheetProtection,
    new_protection: SheetProtection,
    ns: &str,
    source: &str,
) -> Result<String> {
    let default = WorksheetGrid::default();
    let before = old.grid().unwrap_or(&default);
    let grid = new.grid().unwrap_or(&default);
    grid.validate(ROWS, COLUMNS)
        .map_err(|_| Error::Unrepresentable)?;
    let geometry = before.rows != grid.rows
        || before.columns != grid.columns
        || before.line_sides() != grid.line_sides();
    let panes = before.rtl != grid.rtl || before.panes() != grid.panes();
    let locks = old_protection != new_protection || !before.unlocked().eq(grid.unlocked());
    if !geometry && !panes && !locks {
        return Ok(source.to_owned());
    }
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = super::root(&doc, ns, "worksheet")?;
    let usual = save::standard(sheet)?;
    let mut edits = Edits::default();
    let mut rows = Edits::default();
    if panes {
        view::write(sheet, ns, before, grid, &mut edits)?;
    }
    if geometry {
        save::write((&body, sheet), ns, before, grid, &mut edits, &mut rows)?;
    }
    if locks {
        locks::write(
            sheet,
            ns,
            (before, old_protection),
            (grid, new_protection),
            &mut edits,
        )?;
    }
    let mut edits = body.frame_edits(edits);
    edits.extend(rows);
    let output = crate::xml::blocks::in_frame(edits.apply(source)?, |source| {
        drop_empty_columns(source, ns)
    })?;
    let body = Blocks::split(&output, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = super::root(&doc, ns, "worksheet")?;
    if geometry {
        let mut check = data::geometry(&body, sheet)?;
        // A column without a width of its own was written with the standard one, which a width that
        // went with its column may have named.
        let size = |text: &str| column_emu(crate::xml::finite_number(text)?);
        let standard = [size(&usual)?, size(&save::standard(sheet)?)?];
        let plain: Vec<u32> = check
            .columns
            .sizes()
            .filter(|(_, size)| standard.contains(size))
            .flat_map(|(range, _)| range)
            .filter(|column| grid.columns.sizes().all(|(own, _)| !own.contains(column)))
            .collect();
        for column in plain {
            check.columns.set_size(column..column + 1, None)?;
        }
        if check.rows != grid.rows.including_filters() || check.columns != grid.columns {
            return Err(Error::Unrepresentable);
        }
    }
    if panes {
        let mut check = WorksheetGrid::default();
        view::read(sheet, &mut check)?;
        if check.rtl != grid.rtl || check.panes() != grid.panes() {
            return Err(Error::Unrepresentable);
        }
    }
    if locks && protection(sheet)? != new_protection {
        return Err(Error::Unrepresentable);
    }
    Ok(output)
}
