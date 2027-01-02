use std::collections::BTreeSet;
use std::ops::Range;

use eoc_model::{SheetPermissions, SheetProtection, StoredKey, WorksheetGrid};
use roxmltree::Node;

use super::{after, child, children, constraints, flag, reference, set_attribute};
use crate::sheet::area;
use crate::sheet::guard::{self, SHEET};
use crate::xml::Edits;
use crate::{Error, MAX_EXPANDED_BYTES, Result};

/// What is locked unless the attribute says otherwise, then what is free.
const LOCKED: [&str; 11] = [
    "formatCells",
    "formatColumns",
    "formatRows",
    "insertColumns",
    "insertRows",
    "insertHyperlinks",
    "deleteColumns",
    "deleteRows",
    "sort",
    "autoFilter",
    "pivotTables",
];
const FREE: [&str; 2] = ["objects", "scenarios"];

fn plain(node: Node<'_, '_>) -> bool {
    node.attributes().all(|a| {
        a.namespace().is_none()
            && (a.name() == "sheet"
                || LOCKED.contains(&a.name())
                || FREE.contains(&a.name())
                || SHEET.contains(&a.name()))
    }) && !node
        .children()
        .any(|n| n.is_element() || (n.is_text() && n.text().is_some_and(|s| !s.trim().is_empty())))
}

pub(super) fn protection(sheet: Node<'_, '_>) -> Result<SheetProtection> {
    let Some(node) = child(sheet, "sheetProtection")? else {
        return Ok(SheetProtection::None);
    };
    Ok(if flag(node, "sheet")? != Some(true) {
        SheetProtection::None
    } else if plain(node) && guard::key(node, &SHEET).is_ok() {
        SheetProtection::Locked
    } else {
        SheetProtection::Source
    })
}

/// The key of a protection that is described here.
pub(super) fn key(sheet: Node<'_, '_>) -> Result<Option<StoredKey>> {
    match child(sheet, "sheetProtection")? {
        Some(node) if protection(sheet)? == SheetProtection::Locked => guard::key(node, &SHEET),
        _ => Ok(None),
    }
}

/// The attributes say what is locked. Without one Excel takes its default, which locks everything but
/// objects and scenarios.
pub(crate) fn permissions(sheet: Node<'_, '_>) -> Result<SheetPermissions> {
    let Some(node) = child(sheet, "sheetProtection")? else {
        return Ok(SheetPermissions::default());
    };
    let allowed = |key| -> Result<bool> { Ok(flag(node, key)? == Some(false)) };
    let free = |key| -> Result<bool> { Ok(flag(node, key)? != Some(true)) };
    Ok(SheetPermissions {
        format_cells: allowed("formatCells")?,
        format_columns: allowed("formatColumns")?,
        format_rows: allowed("formatRows")?,
        insert_columns: allowed("insertColumns")?,
        insert_rows: allowed("insertRows")?,
        insert_links: allowed("insertHyperlinks")?,
        delete_columns: allowed("deleteColumns")?,
        delete_rows: allowed("deleteRows")?,
        sort: allowed("sort")?,
        filter: allowed("autoFilter")?,
        pivots: allowed("pivotTables")?,
        objects: free("objects")?,
        scenarios: free("scenarios")?,
    })
}

fn sqref(rows: &Range<u32>, cols: &Range<u32>) -> String {
    let first = reference(rows.start, cols.start);
    if rows.len() == 1 && cols.len() == 1 {
        first
    } else {
        format!("{first}:{}", reference(rows.end - 1, cols.end - 1))
    }
}

fn push(value: &mut String, part: &str) -> Result<()> {
    if part.len() >= MAX_EXPANDED_BYTES - value.len() {
        return Err(Error::Limit);
    }
    if !value.is_empty() {
        value.push(' ');
    }
    value.push_str(part);
    Ok(())
}

fn intersect(a: &Range<u32>, b: &Range<u32>) -> Range<u32> {
    a.start.max(b.start)..a.end.min(b.end)
}

fn retain(item: Node<'_, '_>, grid: &WorksheetGrid) -> Result<Option<String>> {
    let mut value = String::new();
    let mut changed = false;
    for source in item
        .attribute("sqref")
        .ok_or(Error::InvalidXml)?
        .split_ascii_whitespace()
    {
        let (r, c) = area(source)?;
        let mut keep = String::new();
        let mut count = 0u64;
        for (rows, columns) in grid.unlocked() {
            let rows = intersect(&r, &rows);
            let columns = intersect(&c, &columns);
            if rows.is_empty() || columns.is_empty() {
                continue;
            }
            count += rows.len() as u64 * columns.len() as u64;
            push(&mut keep, &sqref(&rows, &columns))?;
        }
        if count == r.len() as u64 * c.len() as u64 {
            push(&mut value, source)?;
        } else {
            changed = true;
            if !keep.is_empty() {
                push(&mut value, &keep)?;
            }
        }
    }
    Ok(changed.then_some(value))
}

fn ranges(
    sheet: Node<'_, '_>,
    ns: &str,
    before: &WorksheetGrid,
    grid: &WorksheetGrid,
    edits: &mut Edits,
) -> Result<()> {
    let list = child(sheet, "protectedRanges")?;
    let mut added = grid.clone();
    for (r, c) in before.unlocked() {
        added.set_locked(r, c, true)?;
    }
    let mut names = BTreeSet::new();
    let mut removed = Vec::new();
    let mut kept = false;
    if let Some(list) = list {
        for item in children(list, "protectedRange") {
            if let Some(name) = item.attribute("name") {
                names.insert(name.to_uppercase());
            }
            if !constraints::public_range(item) {
                kept = true;
                if added.unlocked().next().is_some() {
                    for value in item
                        .attribute("sqref")
                        .ok_or(Error::Unrepresentable)?
                        .split_ascii_whitespace()
                    {
                        let (r, c) = area(value)?;
                        if added.unlocked().any(|(rows, columns)| {
                            !intersect(&r, &rows).is_empty() && !intersect(&c, &columns).is_empty()
                        }) {
                            return Err(Error::Unrepresentable);
                        }
                    }
                }
                continue;
            }
            if let Some(remaining) = retain(item, grid)? {
                if remaining.is_empty() {
                    if item.has_children() {
                        return Err(Error::Unrepresentable);
                    }
                    removed.push(item.range());
                    continue;
                }
                set_attribute(item, "sqref", &remaining, edits)?;
            }
            kept = true;
        }
    }
    let mut value = String::new();
    for (r, c) in added.unlocked() {
        push(&mut value, &sqref(&r, &c))?;
    }
    if !value.is_empty() {
        let mut i = 1;
        while names.contains(&format!("_EOC_{i}")) {
            i += 1;
        }
        let extra = format!(r#"<protectedRange xmlns="{ns}" name="_EOC_{i}" sqref="{value}"/>"#);
        if let Some(list) = list {
            edits.append(list, extra)?;
        } else {
            after(
                sheet,
                &["sheetData", "sheetCalcPr", "sheetProtection"],
                format!(r#"<protectedRanges xmlns="{ns}">{extra}</protectedRanges>"#),
                edits,
            )?;
        }
    } else if !kept
        && !removed.is_empty()
        && let Some(list) = list
    {
        if list.attributes().len() != 0
            || list.children().any(|n| {
                !(n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
                    || n.is_element() && n.has_tag_name((ns, "protectedRange")))
            })
        {
            return Err(Error::Unrepresentable);
        }
        edits.replace(list.range(), String::new());
        return Ok(());
    }
    for range in removed {
        edits.replace(range, String::new());
    }
    Ok(())
}

pub(super) fn write(
    sheet: Node<'_, '_>,
    ns: &str,
    (before, old): (&WorksheetGrid, SheetProtection),
    (grid, new): (&WorksheetGrid, SheetProtection),
    edits: &mut Edits,
) -> Result<()> {
    if protection(sheet)? != old || old == SheetProtection::Source || new == SheetProtection::Source
    {
        return Err(Error::Unrepresentable);
    }
    if old != new {
        if let Some(node) = child(sheet, "sheetProtection")? {
            if !plain(node) {
                return Err(Error::Unrepresentable);
            }
            set_attribute(
                node,
                "sheet",
                if new == SheetProtection::Locked {
                    "1"
                } else {
                    "0"
                },
                edits,
            )?;
        } else if new == SheetProtection::Locked {
            after(
                sheet,
                &["sheetData", "sheetCalcPr"],
                format!(r#"<sheetProtection xmlns="{ns}" sheet="1"/>"#),
                edits,
            )?;
        }
    }
    if !before.unlocked().eq(grid.unlocked()) {
        ranges(sheet, ns, before, grid, edits)?;
    }
    Ok(())
}

/// States what the protection of the worksheet allows, where the file says something else.
pub(super) fn permit(
    sheet: Node<'_, '_>,
    wanted: SheetPermissions,
    edits: &mut Edits,
) -> Result<()> {
    if permissions(sheet)? == wanted {
        return Ok(());
    }
    let Some(node) = child(sheet, "sheetProtection")?.filter(|node| plain(*node)) else {
        return Err(Error::Unrepresentable);
    };
    let cells = [
        wanted.format_cells,
        wanted.format_columns,
        wanted.format_rows,
        wanted.insert_columns,
        wanted.insert_rows,
        wanted.insert_links,
        wanted.delete_columns,
        wanted.delete_rows,
        wanted.sort,
        wanted.filter,
        wanted.pivots,
    ];
    let locked = LOCKED.into_iter().zip(cells).map(|pair| (pair, true));
    let free = FREE.into_iter().zip([wanted.objects, wanted.scenarios]);
    for ((name, allowed), default) in locked.chain(free.map(|pair| (pair, false))) {
        // Only what differs from the default needs a word, unless the file has one already.
        if allowed == default || node.has_attribute(name) {
            set_attribute(node, name, if allowed { "0" } else { "1" }, edits)?;
        }
    }
    Ok(())
}
