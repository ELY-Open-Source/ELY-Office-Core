use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use eoc_model::{
    CalculatedValue, CellAddress, CellKind, CellValue, FormulaKind, Model, NoteBox, Object,
    ObjectId, Table, WorksheetGrid, halves,
};
use eoc_table::formula::{from_open_formula, to_excel_formula, to_open_formula};
use roxmltree::Node;

use crate::odf::{self, TABLE, sheet::positive};
use crate::xml::blocks::{Blocks, List};
use crate::{DocumentApp, Error, FileFormat, Input, Package, Result, opc, sheet, xml};

pub(super) fn check_groups(model: &Model, open: bool) -> Result<()> {
    for &id in model.order() {
        let Object::Table(table) = model.object(id)? else {
            return Err(Error::Unrepresentable);
        };
        for group in table.formula_regions() {
            match group.kind {
                FormulaKind::Array | FormulaKind::Dynamic if open => {
                    let (r, c) = group.anchor();
                    let source = table.formula(r, c).ok_or(Error::Unrepresentable)?;
                    let read = to_open_formula(source)
                        .and_then(|stored| from_open_formula(&stored))
                        .map_err(|_| Error::Unrepresentable)?;
                    if !odf::sheet::matrix::fits(&read, &group.kind)? {
                        return Err(Error::Unrepresentable);
                    }
                }
                FormulaKind::DataTable => {
                    eoc_table::calculation::DataTable::from_sheet(model, group.range(id))
                        .map_err(|_| Error::Unrepresentable)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

// Worksheet strings, including empty strings, are distinct from unallocated and blank cells.
fn values(table: &Table, worksheet: bool) -> impl Iterator<Item = (u32, u32)> + '_ {
    table
        .cells()
        .filter_map(move |((r, c), cell)| match table.cell_kind(r, c) {
            CellKind::Blank => None,
            CellKind::Text if !worksheet && cell.text.is_empty() => None,
            _ => Some((r, c)),
        })
}

pub(crate) fn same_formula(expected: &str, actual: &str, open: bool) -> bool {
    expected == actual
        || !open
            && to_excel_formula(expected).is_ok_and(|stored| {
                stored == actual || to_excel_formula(actual).is_ok_and(|actual| stored == actual)
            })
        || open
            && to_open_formula(expected)
                .and_then(|value| from_open_formula(&value))
                .is_ok_and(|converted| converted == actual)
}

fn names(expected: &Model, actual: &Model, open: bool) -> Result<()> {
    let ids: BTreeMap<_, _> = expected
        .order()
        .iter()
        .copied()
        .zip(actual.order().iter().copied())
        .collect();
    if !expected.workbook_links().eq(actual.workbook_links()) {
        return Err(Error::Unrepresentable);
    }
    let mut written = 0;
    for entry in expected.defined_names() {
        if open && odf::sheet::book::hidden_database(expected, entry)? {
            continue;
        }
        written += 1;
        let scope = entry
            .sheet
            .map(|old| ids.get(&old).copied().ok_or(Error::Unrepresentable))
            .transpose()?;
        let new = actual
            .defined_name(scope, &entry.name)
            .ok_or(Error::Unrepresentable)?;
        if entry.name != new.name
            || expected.defined_name_hidden(entry.sheet, &entry.name)
                != actual.defined_name_hidden(scope, &new.name)
            || !same_formula(&entry.formula, &new.formula, open)
        {
            return Err(Error::Unrepresentable);
        }
    }
    if actual.defined_names().count() != written {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn cache(model: &Model, id: ObjectId, row: u32, column: u32) -> Option<&CalculatedValue> {
    model
        .formula_cache(CellAddress {
            table: id,
            row,
            column,
        })
        .filter(|v| !matches!(v, CalculatedValue::Blank))
}

/// ODS cannot hold halves of characters, and the plan has named each of them.
fn same_text(expected: &str, actual: &str, open: bool) -> bool {
    if open {
        halves::without(expected) == actual
    } else {
        expected == actual
    }
}

fn same_result(
    expected: Option<&CalculatedValue>,
    actual: Option<&CalculatedValue>,
    open: bool,
) -> bool {
    match (expected, actual) {
        (Some(CalculatedValue::Text(a)), Some(CalculatedValue::Text(b))) => same_text(a, b, open),
        (a, b) => a == b,
    }
}

fn member_caches<'a>(
    model: &'a Model,
    id: ObjectId,
    sheet: &'a Table,
) -> impl Iterator<Item = (u32, u32, &'a CalculatedValue)> {
    sheet
        .indexed_cells(CellKind::Blank)
        .filter_map(move |(r, c)| {
            let value = cache(model, id, r, c)?;
            sheet.formula_region(r, c).map(|_| (r, c, value))
        })
}

fn same_groups(
    (expected, a, left): (&Model, ObjectId, &Table),
    (actual, b, right): (&Model, ObjectId, &Table),
    open: bool,
) -> bool {
    use eoc_table::calculation::DataTable;
    let mut written = right.formula_regions().iter();
    for group in left.formula_regions() {
        if open && matches!(group.kind, FormulaKind::Shared { .. }) {
            continue;
        }
        if written.next() != Some(group) {
            return false;
        }
        if group.kind == FormulaKind::DataTable {
            let (Ok(source), Ok(target)) = (
                DataTable::from_sheet(expected, group.range(a)),
                DataTable::from_sheet(actual, group.range(b)),
            ) else {
                return false;
            };
            let local = |at: CellAddress| (at.row, at.column);
            if source.row_input.map(local) != target.row_input.map(local)
                || source.column_input.map(local) != target.column_input.map(local)
            {
                return false;
            }
        }
    }
    let mut results = member_caches(actual, b, right);
    let same = member_caches(expected, a, left).all(|(row, column, value)| {
        results.next().is_some_and(|(r, c, result)| {
            (r, c) == (row, column) && same_result(Some(value), Some(result), open)
        })
    });
    written.next().is_none() && same && results.next().is_none()
}

/// Workbooks of the older form round the offsets to whole pixels.
fn same_box(expected: Option<NoteBox>, actual: Option<NoteBox>) -> bool {
    const PIXEL_EMU: u64 = 9525;
    let Some(expected) = expected else {
        return true;
    };
    let ends = |place: NoteBox| {
        place.at((0, 0)).map(|corner| {
            let cell = (corner.row, corner.column);
            (cell, corner.offset)
        })
    };
    actual.is_some_and(|actual| {
        let mut pairs = ends(expected).into_iter().zip(ends(actual));
        pairs.all(|((cell, a), (other, b))| {
            cell == other && (0..2).all(|axis| a[axis].abs_diff(b[axis]) < PIXEL_EMU)
        })
    })
}

pub(super) fn verify_notes(expected: &Model, actual: &Model, boxes: bool) -> Result<()> {
    let count = expected.comments().count();
    if expected.order().len() != actual.order().len() || count != actual.comments().count() {
        return Err(Error::Unrepresentable);
    }
    if count == 0 {
        return Ok(());
    }
    // Both sheet IDs and comment IDs change on reopen. Match the planned sheet order and cell.
    let mut matched = 0;
    for (&source, &table) in expected.order().iter().zip(actual.order()) {
        for (at, id) in expected.cell_comments(source) {
            let key = actual
                .cell_comment(CellAddress { table, ..at })
                .ok_or(Error::Unrepresentable)?;
            let before = expected.comment(id)?;
            let after = actual.comment(key)?;
            let visible = expected
                .cell_note_visible(id)?
                .ok_or(Error::Unrepresentable)?;
            if actual.cell_note_visible(key)? != Some(visible)
                || before.author != after.author
                || before.created_unix_ms != after.created_unix_ms
                || before.text != after.text
                || boxes && !same_box(expected.cell_note_box(id)?, actual.cell_note_box(key)?)
            {
                return Err(Error::Unrepresentable);
            }
            matched += 1;
        }
    }
    if matched != count {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn same_cells(
    before: (&Model, ObjectId, &Table),
    after: (&Model, ObjectId, &Table),
    open: bool,
) -> bool {
    let (expected, a, left) = before;
    let (actual, b, right) = after;
    let original = expected.sheet(a);
    let default = WorksheetGrid::default();
    if left.structured_tables() != right.structured_tables()
        || !same_groups(before, after, open)
        || left.filters() != right.filters()
        || !left.print_settings().equivalent(right.print_settings())
        || !left
            .grid()
            .unwrap_or(&default)
            .same_layout(right.grid().unwrap_or(&default))
        || original.is_some_and(|s| actual.sheet(b).is_none_or(|t| s.protection != t.protection))
    {
        return false;
    }
    let mut written = values(right, original.is_some());
    for (r, c) in values(left, original.is_some()) {
        if written.next() != Some((r, c)) {
            return false;
        }
        let equal = match (left.value(r, c), right.value(r, c)) {
            (CellValue::Number(v), CellValue::Number(w)) => v.to_bits() == w.to_bits(),
            (CellValue::Formula(v), CellValue::Formula(w)) => {
                (same_formula(&v, &w, open)
                    || left.formula_kind(r, c) == Some(&FormulaKind::DataTable))
                    && same_result(cache(expected, a, r, c), cache(actual, b, r, c), open)
                    && (open
                        || expected.stale_formula_cache(CellAddress {
                            table: a,
                            row: r,
                            column: c,
                        }) == actual.stale_formula_cache(CellAddress {
                            table: b,
                            row: r,
                            column: c,
                        }))
            }
            (CellValue::Text(v), CellValue::Text(w)) => same_text(&v, &w, open),
            (v, w) => v == w,
        };
        if !equal {
            return false;
        }
    }
    written.next().is_none()
}

/// The same lines in the same cells, which read the same cells of the same worksheets.
fn same_sparklines(before: (&Model, &Table), after: (&Model, &Table)) -> bool {
    let places = |(model, table): (&Model, &Table)| -> Vec<_> {
        let lines = table.annotations().sparklines.iter();
        lines
            .map(|line| {
                let source = line.source;
                let sheet = model.order().iter().position(|&id| id == source.table);
                let range = (source.first_row, source.first_column);
                let size = (source.row_count, source.column_count);
                let cell = (line.anchor.row, line.anchor.column);
                (cell, sheet, range, size, line.absolute)
            })
            .collect()
    };
    places(before) == places(after)
}

// Removing each match detects duplicate merges in any order.
type Merges = BTreeSet<(u32, u32, u32, u32)>;

pub(super) fn verify(expected: &Model, actual: &Model, output: &Package) -> Result<()> {
    let open = matches!(output.input(), Input::Document(FileFormat::Ods(_)));
    verify_notes(expected, actual, !open)?;
    names(expected, actual, open)?;
    super::pivots::verify(expected, actual, open)?;
    let mut tables = expected.order().iter().zip(actual.order());
    let mut next = || -> Result<(Merges, &Table)> {
        let (&before, &after) = tables.next().ok_or(Error::Unrepresentable)?;
        let (Object::Table(left), Object::Table(right)) =
            (expected.object(before)?, actual.object(after)?)
        else {
            return Err(Error::Unrepresentable);
        };
        odf::sheet::rules::verify(&left.annotations().rules, &right.annotations().rules, open)?;
        if !same_sparklines((expected, left), (actual, right)) {
            return Err(Error::Unrepresentable);
        }
        if !left.same_number_formats(right, crate::MAX_EXPANDED_BYTES)?
            || !same_cells((expected, before, left), (actual, after, right), open)
        {
            return Err(Error::Unrepresentable);
        }
        let merges = left
            .cells()
            .filter(|(_, cell)| cell.row_span > 1 || cell.column_span > 1)
            .map(|((r, c), cell)| (r, c, cell.row_span, cell.column_span))
            .collect();
        Ok((merges, left))
    };
    match output.input() {
        Input::Document(FileFormat::Xlsx(_)) => {
            let book = opc::Opc::open(&output.parts)?;
            for path in sheet::worksheets(&book)?.1 {
                let frame = Blocks::split(book.xml(&path)?, List::Rows)?.frame();
                let doc = xml::parse(&frame)?;
                xlsx(doc.root_element(), next()?.0)?;
            }
        }
        Input::Document(FileFormat::Ods(_)) => {
            let doc = xml::parse(output.parts.text(odf::CONTENT)?)?;
            let body = odf::body(doc.root_element(), DocumentApp::Table)?;
            for tab in odf::units(body, DocumentApp::Table) {
                let (merges, table) = next()?;
                ods(tab, merges, table)?;
            }
        }
        _ => return Err(Error::InvalidPackage),
    }
    if tables.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

fn xlsx(root: Node<'_, '_>, mut expected: Merges) -> Result<()> {
    if let Some(list) = sheet::child(root, "mergeCells")? {
        if expected.is_empty()
            || list
                .attribute("count")
                .is_some_and(|n| n.parse::<usize>() != Ok(expected.len()))
        {
            return Err(Error::Unrepresentable);
        }
        for node in xml::children(list).filter(Node::is_element) {
            if !node.has_tag_name("mergeCell")
                || node.tag_name().namespace() != root.tag_name().namespace()
                || xml::children(node).any(|child| child.is_element())
            {
                return Err(Error::InvalidXml);
            }
            let (r, c) = sheet::area(node.attribute("ref").ok_or(Error::InvalidXml)?)?;
            if !expected.remove(&(r.start, c.start, r.end - r.start, c.end - c.start)) {
                return Err(Error::Unrepresentable);
            }
        }
    }
    if !expected.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

// Matching disjoint rectangular covers cancel at their corners, including repeated rows.
fn toggle(corners: &mut BTreeSet<(u32, u32)>, rows: Range<u32>, columns: Range<u32>) {
    for r in [rows.start, rows.end] {
        for c in [columns.start, columns.end] {
            if !corners.insert((r, c)) {
                corners.remove(&(r, c));
            }
        }
    }
}

fn ods(tab: Node<'_, '_>, mut expected: Merges, table: &Table) -> Result<()> {
    let mut matrices = table
        .formula_regions()
        .iter()
        .filter(|group| matches!(group.kind, FormulaKind::Array | FormulaKind::Dynamic))
        .map(|group| (group.anchor(), group.rows.len(), group.columns.len()))
        .collect::<BTreeSet<_>>();
    let mut corners = BTreeSet::new();
    let mut r = 0u32;
    for row in odf::sheet::axis(tab, "table-row", odf::sheet::ROW_GROUPS) {
        let bottom = r
            .checked_add(positive(row, "number-rows-repeated")?)
            .ok_or(Error::Limit)?;
        let mut c = 0u32;
        for cell in row.children().filter(Node::is_element) {
            let right = c
                .checked_add(positive(cell, "number-columns-repeated")?)
                .ok_or(Error::Limit)?;
            let height = positive(cell, "number-rows-spanned")?;
            let width = positive(cell, "number-columns-spanned")?;
            if odf::sheet::matrix::present(cell)
                && (bottom != r + 1
                    || right != c + 1
                    || (height, width) != (1, 1) && !odf::sheet::matrix::is_one(cell)?
                    || !cell.has_attribute((TABLE, "formula"))
                    || !matrices.remove(&(
                        (r, c),
                        positive(cell, "number-matrix-rows-spanned")? as usize,
                        positive(cell, "number-matrix-columns-spanned")? as usize,
                    )))
            {
                return Err(Error::Unrepresentable);
            }
            if cell.has_tag_name((TABLE, "covered-table-cell")) {
                if cell.attributes().any(|a| {
                    a.namespace() != Some(TABLE)
                        || !matches!(a.name(), "number-columns-repeated" | "style-name")
                }) || cell.children().any(|n| {
                    n.is_element() || n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty())
                }) {
                    return Err(Error::Unrepresentable);
                }
                toggle(&mut corners, r..bottom, c..right);
            } else if !cell.has_tag_name((TABLE, "table-cell")) {
                return Err(Error::Unrepresentable);
            } else if height > 1 || width > 1 {
                // Each iteration consumes a distinct model anchor or fails.
                for y in r..bottom {
                    for x in c..right {
                        if !expected.remove(&(y, x, height, width)) {
                            return Err(Error::Unrepresentable);
                        }
                        toggle(&mut corners, y..y + height, x..x + width);
                        toggle(&mut corners, y..y + 1, x..x + 1);
                    }
                }
            }
            c = right;
        }
        r = bottom;
    }
    if !expected.is_empty() || !corners.is_empty() || !matrices.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
