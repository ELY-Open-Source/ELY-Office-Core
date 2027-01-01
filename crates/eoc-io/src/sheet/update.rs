use std::collections::BTreeMap;

use eoc_model::{DateSystem, Format, Table};
use roxmltree::Node;

use super::strings::{Shared, editable_value, encode};
use super::{COLUMNS, ROWS, area, cells, child, children, filled, root, rows_from, touches};
use crate::xml::Edits;
use crate::xml::blocks::{Blocks, List};
use crate::{Error, MAX_PACKAGE_BYTES, Result};

use super::typed::{self, Value};

type Changes<'a> = BTreeMap<(u32, u32), Option<Value<'a>>>;

/// How numbers and fonts of the workbook are stored.
#[derive(Default)]
pub(super) struct Text {
    pub system: DateSystem,
    /// The font of a plain cell.
    pub default: Format,
}

fn changes<'a>(old: &Table, new: &'a Table, default: &Format) -> Result<Changes<'a>> {
    if new.rows() != ROWS || new.columns() != COLUMNS {
        return Err(Error::Unrepresentable);
    }
    let mut changes = BTreeMap::new();
    for (row, col) in old.changed_cells(new) {
        let Some(cell) = new.cell(row, col) else {
            changes.insert((row, col), None);
            continue;
        };
        if cell.style.is_some() {
            return Err(Error::Unrepresentable);
        }
        let mut value = Value::at(new, row, col)?;
        let runs = new.rich_text(row, col);
        let refonted = old.rich_text(row, col) != runs;
        if refonted || old.cell(row, col).is_none() || Value::at(old, row, col)? != value {
            if !runs.is_empty() {
                let mut format = default.clone();
                if let Some(grid) = new.grid() {
                    if let Some(look) = grid.look(row, col) {
                        format.overlay(&look.font);
                    }
                    format.bold = Some(grid.is_bold(row, col));
                }
                value = Value::Rich(super::strings::rich(&cell.text, runs, &format)?);
            }
            changes.insert((row, col), Some(value));
        }
    }
    Ok(changes)
}

pub(crate) fn reference(row: u32, column: u32) -> String {
    let mut value = column + 1;
    let mut letters = String::new();
    while value > 0 {
        value -= 1;
        letters.insert(0, char::from(b'A' + (value % 26) as u8));
        value /= 26;
    }
    format!("{letters}{}", row + 1)
}

pub(super) fn check_range<T>(
    changes: &BTreeMap<(u32, u32), T>,
    range: &str,
    allow_anchor: bool,
) -> Result<()> {
    let (rows, columns) = area(range)?;
    let start = (rows.start, columns.start);
    let end = (rows.end - 1, columns.end - 1);
    for (&key, _) in changes.range(start..=end) {
        if (start.1..=end.1).contains(&key.1) && (!allow_anchor || key != start) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn dimension(table: &Table) -> String {
    let mut top = ROWS;
    let mut left = COLUMNS;
    let mut bottom = 0;
    let mut right = 0;
    for ((row, col), cell) in table.cells() {
        top = top.min(row);
        left = left.min(col);
        bottom = bottom.max(row + cell.row_span - 1);
        right = right.max(col + cell.column_span - 1);
    }
    if top == ROWS {
        "A1".into()
    } else if (top, left) == (bottom, right) {
        reference(top, left)
    } else {
        format!("{}:{}", reference(top, left), reference(bottom, right))
    }
}

pub(super) fn insert_attr(edits: &mut Edits, node: Node<'_, '_>, attr: String) -> Result<()> {
    let range = node.range();
    let source = &node.document().input_text()[range.clone()];
    let at = range.start
        + source
            .find([' ', '\t', '\r', '\n', '>', '/'])
            .ok_or(Error::InvalidXml)?;
    edits.replace(at..at, attr);
    Ok(())
}

/// Takes the content out of a cell. What is left of it is its style, if it has one.
fn empty_cell(edits: &mut Edits, cell: Node<'_, '_>, content: &[Node<'_, '_>]) -> Result<()> {
    let known = |a: &roxmltree::Attribute<'_, '_>| {
        a.namespace().is_none() && matches!(a.name(), "r" | "t" | "s" | "vm")
    };
    if !cell.attributes().all(|a| known(&a)) {
        return Err(Error::Unrepresentable);
    }
    if crate::xml::unqualified(cell, "s").is_none() {
        edits.replace(cell.range(), String::new());
        return Ok(());
    }
    for name in ["t", "vm"] {
        if let Some(old) = crate::xml::unqualified(cell, name) {
            edits.replace(old.range(), String::new());
        }
    }
    for node in content {
        edits.replace(node.range(), String::new());
    }
    Ok(())
}

fn replace_cell(
    edits: &mut Edits,
    cell: Node<'_, '_>,
    new: Option<Value<'_>>,
    ns: &str,
    shared: &[Shared],
    system: DateSystem,
) -> Result<bool> {
    let kind = super::strings::kind(cell);
    let encode_value = |value: &Value<'_>| {
        if let ("d", Value::Number(s)) = (kind, value) {
            let text = super::iso::write(crate::xml::finite_number(s)?, system)?;
            return Ok(("d", format!(r#"<v xmlns="{ns}">{text}</v>"#)));
        }
        value.encode(ns)
    };
    if super::cache::ordinary(cell)? {
        let formula = child(cell, "f")?.ok_or(Error::InvalidXml)?;
        let cache = child(cell, "v")?;
        if cell.children().any(|n| {
            n != formula
                && Some(n) != cache
                && !n.text().is_some_and(|s| n.is_text() && s.trim().is_empty())
        }) || cache.is_some_and(|v| !super::strings::plain_value(v))
        {
            return Err(Error::Unrepresentable);
        }
        let Some(next) = new else {
            let content: Vec<_> = [Some(formula), cache].into_iter().flatten().collect();
            empty_cell(edits, cell, &content)?;
            return Ok(false);
        };
        if let Some(rich) = crate::xml::unqualified(cell, "vm") {
            edits.replace(rich.range(), String::new());
        }
        let (ty, xml) = match &next {
            Value::Formula(source) => (
                if kind == "d" { "d" } else { "n" },
                typed::formula_xml(source)?,
            ),
            other => encode_value(other)?,
        };
        if kind != ty {
            crate::opc::picture::set_attribute(cell, "t", ty, edits)?;
        }
        if let Some(node) = cache {
            edits.replace(node.range(), String::new());
        }
        if matches!(next, Value::Formula(_)) {
            crate::xml::keep_space(formula, &xml, edits)?;
            edits.set_inner(formula, xml)?;
        } else {
            edits.replace(formula.range(), xml);
        }
        return Ok(false);
    }
    let old = editable_value(cell, shared)?;
    let Some(next) = new else {
        if crate::xml::children(cell).any(|n| {
            n.parent() != Some(cell)
                || (Some(n) != old
                    && !(n.is_text() && n.text().is_some_and(|v| v.trim().is_empty())))
        }) {
            return Err(Error::Unrepresentable);
        }
        empty_cell(edits, cell, old.as_slice())?;
        return Ok(kind == "s");
    };
    let Value::Text(text) = next else {
        if let Some(v) = old {
            match (kind, &next) {
                ("n", Value::Number(s)) => {
                    edits.set_inner(v, s.to_string())?;
                    return Ok(false);
                }
                ("d", Value::Number(s)) => {
                    let text = super::iso::write(crate::xml::finite_number(s)?, system)?;
                    edits.set_inner(v, text)?;
                    return Ok(false);
                }
                ("e", Value::Error(s)) => {
                    edits.set_inner(v, encode(s)?)?;
                    return Ok(false);
                }
                ("b", Value::Boolean(b)) => {
                    edits.set_inner(v, u8::from(*b).to_string())?;
                    return Ok(false);
                }
                _ => {}
            }
        }
        let (ty, body) = encode_value(&next)?;
        if kind != ty {
            if let Some(attr) = crate::xml::unqualified(cell, "t") {
                edits.replace(attr.range_value(), ty.into());
            } else {
                insert_attr(edits, cell, format!(r#" t="{ty}""#))?;
            }
        }
        if let Some(v) = old {
            edits.replace(v.range(), body);
        } else if !body.is_empty() {
            if let Some(first) = crate::xml::children(cell).find(Node::is_element) {
                let at = first.range().start;
                edits.replace(at..at, body);
            } else {
                edits.append(cell, body)?;
            }
        }
        return Ok(kind == "s");
    };
    if kind == "inlineStr"
        && let Some(item) = old
        && let Some(t) = child(item, "t")?
    {
        crate::xml::keep_space(t, text, edits)?;
        edits.set_inner(t, encode(text)?)?;
        return Ok(false);
    }
    if kind != "inlineStr" {
        if let Some(attr) = crate::xml::unqualified(cell, "t") {
            edits.replace(attr.range(), r#"t="inlineStr""#.into());
        } else {
            insert_attr(edits, cell, r#" t="inlineStr""#.into())?;
        }
    }
    let (_, value) = Value::Text(text).encode(ns)?;
    if let Some(v) = old {
        edits.replace(v.range(), value);
    } else if let Some(first) = crate::xml::children(cell).find(Node::is_element) {
        let pos = first.range().start;
        edits.replace(pos..pos, value);
    } else {
        edits.append(cell, value)?;
    }
    Ok(kind == "s")
}

fn append(target: &mut String, text: &str) -> Result<()> {
    if text.len() > MAX_PACKAGE_BYTES - target.len() {
        return Err(Error::Limit);
    }
    target.try_reserve(text.len()).map_err(|_| Error::Limit)?;
    target.push_str(text);
    Ok(())
}

fn new_cells(changes: &mut Changes<'_>, ns: &str, row: u32, stop: u32) -> Result<String> {
    let mut cells = String::new();
    while let Some((&(r, col), _)) = changes.first_key_value()
        && r == row
        && col < stop
    {
        if changes.len().is_multiple_of(512) {
            crate::stream::checkpoint()?;
        }
        let Some((_, Some(text))) = changes.pop_first() else {
            return Err(Error::Unrepresentable);
        };
        let addr = reference(row, col);
        let (ty, value) = text.encode(ns)?;
        append(
            &mut cells,
            &format!(r#"<c xmlns="{ns}" r="{addr}" t="{ty}">{value}</c>"#),
        )?;
    }
    Ok(cells)
}

fn new_rows(changes: &mut Changes<'_>, ns: &str, stop: u32) -> Result<String> {
    let mut rows = String::new();
    while let Some((&(row, _), _)) = changes.first_key_value()
        && row < stop
    {
        let n = row + 1;
        append(&mut rows, &format!(r#"<row xmlns="{ns}" r="{n}">"#))?;
        append(&mut rows, &new_cells(changes, ns, row, COLUMNS)?)?;
        append(&mut rows, "</row>")?;
    }
    Ok(rows)
}

fn update_row(
    edits: &mut Edits,
    row: Node<'_, '_>,
    r: u32,
    ns: &str,
    changes: &mut Changes<'_>,
    shared: &[Shared],
    system: DateSystem,
) -> Result<bool> {
    let mut counts_changed = false;
    let mut deleted = false;
    if !row.has_attribute("r") {
        insert_attr(edits, row, format!(r#" r="{}""#, r + 1))?;
    }
    for item in cells(row, r) {
        let (c, cell) = item?;
        let inserted = new_cells(changes, ns, r, c)?;
        if !inserted.is_empty() {
            let pos = cell.range().start;
            edits.replace(pos..pos, inserted);
        }
        let changed = changes.remove(&(r, c));
        if deleted && changed != Some(None) && !cell.has_attribute("r") {
            insert_attr(edits, cell, format!(r#" r="{}""#, reference(r, c)))?;
        }
        deleted = changed == Some(None);
        if let Some(text) = changed {
            counts_changed |= replace_cell(edits, cell, text, ns, shared, system)?;
        }
    }
    let inserted = new_cells(changes, ns, r, COLUMNS)?;
    if !inserted.is_empty() {
        if let Some(ext) = child(row, "extLst")? {
            let pos = ext.range().start;
            edits.replace(pos..pos, inserted);
        } else {
            edits.append(row, inserted)?;
        }
    }
    Ok(counts_changed)
}

pub(super) fn table(
    source: &str,
    ns: &str,
    old: &Table,
    new: &Table,
    shared: &[Shared],
    text: &Text,
) -> Result<(String, bool)> {
    let changes = changes(old, new, &text.default)?;
    let unmarked = super::group_write::unmarked(source, ns, old)?;
    let plain = super::group_write::dissolve(&unmarked, ns, old, new)?;
    let source = plain.as_ref();
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
    if let Some(merges) = child(sheet, "mergeCells")? {
        for area in children(merges, "mergeCell") {
            let range = area.attribute("ref").ok_or(Error::InvalidXml)?;
            let (rows, cols) = super::area(range)?;
            let anchor = |table: &Table| {
                table
                    .cell(rows.start, cols.start)
                    .map(|c| (c.row_span, c.column_span))
            };
            if anchor(old) != Some((rows.end - rows.start, cols.end - cols.start))
                || anchor(old) == anchor(new)
            {
                check_range(&changes, range, true)?;
            }
        }
    }
    let known = old
        .formula_regions()
        .iter()
        .filter_map(|g| match g.kind {
            eoc_model::FormulaKind::Shared { index, .. } => Some(index),
            _ => None,
        })
        .collect::<std::collections::BTreeSet<_>>();
    filled(&body, sheet, ns, |range, shared| {
        if shared.is_some_and(|index| known.contains(&index)) {
            return Ok(());
        }
        check_range(&changes, range, false)
    })?;
    let mut edits = Edits::default();
    typed::update_merges(sheet, &mut edits, old, new, ns)?;
    let structural = old.merged_cells().ne(new.merged_cells())
        || changes
            .iter()
            .any(|(&(r, c), value)| value.is_none() || old.cell(r, c).is_none());
    if structural && let Some(dim) = child(sheet, "dimension")? {
        let attr = dim.attribute_node("ref").ok_or(Error::InvalidXml)?;
        edits.replace(attr.range(), format!(r#"ref="{}""#, dimension(new)));
    }
    let mut edits = body.frame_edits(edits);
    let target = Target {
        body: &body,
        frame: sheet,
        ns,
        shared,
        system: text.system,
    };
    let counts_changed = write_data(&target, changes, structural, &mut edits)?;
    Ok((edits.apply(source)?, counts_changed))
}

struct Target<'a, 'i> {
    body: &'a Blocks<'i>,
    frame: Node<'a, 'i>,
    ns: &'a str,
    shared: &'a [Shared],
    system: DateSystem,
}

fn write_data(
    target: &Target<'_, '_>,
    mut changes: Changes<'_>,
    structural: bool,
    edits: &mut Edits,
) -> Result<bool> {
    let ns = target.ns;
    let mut counts_changed = false;
    let mut touched = changes.keys().map(|key| key.0).collect::<Vec<_>>();
    touched.dedup();
    target
        .body
        .edit(target.frame, edits, touches(&touched), |block, edits| {
            let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            let mut next = block.first;
            for item in rows_from(data, block.first) {
                let (r, row) = item?;
                next = r + 1;
                let inserted = new_rows(&mut changes, ns, r)?;
                if !inserted.is_empty() {
                    let pos = row.range().start;
                    edits.replace(pos..pos, inserted);
                }
                let changed = changes
                    .first_key_value()
                    .is_some_and(|(&(index, _), _)| index == r);
                if changed {
                    if structural && let Some(spans) = row.attribute_node("spans") {
                        edits.replace(spans.range(), String::new());
                    }
                    counts_changed |= update_row(
                        edits,
                        row,
                        r,
                        ns,
                        &mut changes,
                        target.shared,
                        target.system,
                    )?;
                } else if structural && !row.has_attribute("r") {
                    insert_attr(edits, row, format!(r#" r="{}""#, r + 1))?;
                }
            }
            let inserted = new_rows(&mut changes, ns, block.end)?;
            if !inserted.is_empty() {
                edits.append(data, inserted)?;
            }
            Ok(next)
        })?;
    if !changes.is_empty() {
        return Err(Error::Unrepresentable);
    }
    Ok(counts_changed)
}

pub(super) fn blanks(
    source: &str,
    ns: &str,
    required: &std::collections::BTreeSet<(u32, u32)>,
) -> Result<String> {
    let body = Blocks::split(source, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, ns, "worksheet")?;
    let mut changes = required
        .iter()
        .map(|&key| (key, Some(Value::Blank)))
        .collect::<Changes<'_>>();
    let mut touched = required.iter().map(|key| key.0).collect::<Vec<_>>();
    touched.dedup();
    body.edit(
        sheet,
        &mut Edits::default(),
        touches(&touched),
        |block, _| {
            let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            let mut next = block.first;
            for item in rows_from(data, block.first) {
                let (row, node) = item?;
                next = row + 1;
                for cell in cells(node, row) {
                    changes.remove(&(row, cell?.0));
                }
            }
            Ok(next)
        },
    )?;
    if changes.is_empty() {
        return Ok(source.to_owned());
    }
    let mut edits = Edits::default();
    if let Some(dim) = child(sheet, "dimension")? {
        edits.replace(dim.range(), String::new());
    }
    let mut edits = body.frame_edits(edits);
    let target = Target {
        body: &body,
        frame: sheet,
        ns,
        shared: &[],
        system: DateSystem::default(),
    };
    write_data(&target, changes, true, &mut edits)?;
    edits.apply(source)
}
