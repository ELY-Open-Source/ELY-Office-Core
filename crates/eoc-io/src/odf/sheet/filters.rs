//! ODF 1.4 Part 3 §§9.4–9.5. Database ranges retain their original names and independent sources.
mod conditions;
mod write;

use std::collections::BTreeMap;
use std::ops::Range;

use eoc_model::{AutoFilter, CellRange, DiagnosticKind, Location, Model, Object, ObjectId, Table};
use eoc_table::formula::{self, Target};
use roxmltree::Node;

use super::{TABLE, append, append_attribute};
use crate::{Error, Result};

pub(in crate::odf) use write::{convert, write};

const RANGES: &str = "database-ranges";
const RANGE: &str = "database-range";
const ADDRESS: &str = "target-range-address";
const BUTTONS: &str = "display-filter-buttons";

// Only this container shape can be checked against the original model before rebinding.
pub(super) fn simple_group(group: Node<'_, '_>) -> bool {
    group.has_tag_name((TABLE, RANGES))
        && group.attributes().len() == 0
        && children(group, RANGE).next().is_some()
        && group.children().all(|n| {
            n.has_tag_name((TABLE, RANGE))
                || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
        })
}

fn children<'a, 'i>(parent: Node<'a, 'i>, key: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    parent
        .children()
        .filter(move |n| n.has_tag_name((TABLE, key)))
}

fn child<'a, 'i>(parent: Node<'a, 'i>, key: &'static str) -> Result<Option<Node<'a, 'i>>> {
    let mut found = children(parent, key);
    let first = found.next();
    if found.next().is_some() {
        return Err(Error::InvalidXml);
    }
    Ok(first)
}

fn flag(node: Node<'_, '_>, key: &str, default: bool) -> Result<bool> {
    match node.attribute((TABLE, key)).map(str::trim) {
        Some("true" | "1") => Ok(true),
        Some("false" | "0") => Ok(false),
        None => Ok(default),
        _ => Err(Error::InvalidXml),
    }
}

fn table(model: &Model, id: ObjectId) -> Result<&Table> {
    match model.object(id)? {
        Object::Table(t) => Ok(t),
        _ => Err(Error::Unrepresentable),
    }
}

fn address(model: &Model, raw: &str) -> Option<CellRange> {
    let raw = raw.trim();
    let mut value = format!("[{raw}]");
    if let Some((first, second)) = raw.rsplit_once(':')
        && !second.contains('.')
    {
        value = format!("[{first}:.{second}]");
    }
    let source = formula::from_open_formula(&value).ok()?;
    let parsed = formula::parse(&source).ok()?;
    let [r] = parsed.references() else {
        return None;
    };
    if parsed.nodes().len() != 1 || r.workbook.is_some() || r.end_sheet.is_some() {
        return None;
    }
    let Target::Cells { first, last } = r.target else {
        return None;
    };
    let end = last.unwrap_or(first);
    if first.row? > end.row? || first.column? > end.column? {
        return None;
    }
    let id = model.sheet_by_name(r.sheet.as_deref()?)?;
    r.range(id)
}

#[derive(Clone, Copy)]
struct Binding<'a, 'i> {
    node: Node<'a, 'i>,
    area: CellRange,
    filter: Option<Node<'a, 'i>>,
    buttons: bool,
}

impl Binding<'_, '_> {
    fn active(&self) -> bool {
        self.filter.is_some() || self.buttons
    }

    fn decode(&self, excluded: Vec<Range<u32>>, remaining: &mut usize) -> Result<AutoFilter> {
        let node = self.node;
        if node
            .attribute((TABLE, "orientation"))
            .is_some_and(|v| v != "row")
            || !flag(node, "contains-header", true)?
            || node.children().any(|n| {
                n.is_element()
                    && n.tag_name().namespace() == Some(TABLE)
                    && matches!(
                        n.tag_name().name(),
                        "database-source-sql"
                            | "database-source-table"
                            | "database-source-query"
                            | "subtotal-rules"
                    )
            })
        {
            return Err(Error::Unsupported);
        }
        let area = self.area;
        let rows = area.first_row..area.first_row + area.row_count;
        let columns = area.first_column..area.first_column + area.column_count;
        let criteria = if let Some(filter) = self.filter {
            conditions::parse(filter, area.column_count, remaining)?
        } else {
            Vec::new()
        };
        if excluded
            .iter()
            .any(|span| span.start <= rows.start || span.end > rows.end)
            || criteria.is_empty() && !excluded.is_empty()
        {
            return Err(Error::Unsupported);
        }
        Ok(AutoFilter {
            table_id: None,
            rows,
            columns,
            criteria,
            excluded,
        })
    }
}

fn bindings<'a, 'i>(
    body: Node<'a, 'i>,
    model: &Model,
) -> Result<BTreeMap<ObjectId, Vec<Binding<'a, 'i>>>> {
    let mut found = BTreeMap::<ObjectId, Vec<_>>::new();
    if let Some(group) = child(body, RANGES)? {
        for node in children(group, RANGE) {
            let Some(raw) = node.attribute((TABLE, ADDRESS)) else {
                return Err(Error::InvalidXml);
            };
            // A location can be external or point to a sheet outside the currently loaded batch.
            let Some(area) = address(model, raw) else {
                continue;
            };
            let filter = child(node, "filter")?;
            let buttons = flag(node, BUTTONS, false)?;
            found.entry(area.table).or_default().push(Binding {
                node,
                area,
                filter,
                buttons,
            });
        }
    }
    Ok(found)
}

fn protected(model: &mut Model, area: CellRange, remaining: &mut usize) -> Result<()> {
    *remaining = remaining
        .checked_sub(size_of::<eoc_model::Diagnostic>())
        .ok_or(Error::Limit)?;
    model.report(DiagnosticKind::UnsupportedObject, Location::Cells(area))?;
    Ok(())
}

pub(in crate::odf) fn read(
    body: Node<'_, '_>,
    model: &mut Model,
    loaded: &[ObjectId],
    remaining: &mut usize,
) -> Result<()> {
    let entries = bindings(body, model)?;
    for &id in loaded {
        let ranges = entries.get(&id).map_or(&[][..], Vec::as_slice);
        let mut active = ranges.iter().filter(|r| r.active());
        let first = active.next();
        let sheet = table(model, id)?;
        let mut excluded = Vec::new();
        if let Some(grid) = sheet.grid() {
            for span in grid.rows.filtered() {
                *remaining = remaining
                    .checked_sub(size_of::<Range<u32>>())
                    .ok_or(Error::Limit)?;
                excluded.push(span);
            }
        }
        if let Some(item) = first
            && active.next().is_none()
        {
            match item.decode(excluded.clone(), remaining) {
                Ok(filter) => {
                    let mut next = sheet.clone();
                    next.set_filters(vec![filter])?;
                    model.replace(id, Object::Table(next))?;
                    continue;
                }
                Err(Error::Unsupported) => {}
                Err(e) => return Err(e),
            }
        }
        // Local cell edits elsewhere may proceed. Rebuilding filters could lose unbound row flags.
        let columns = sheet.columns();
        for record in ranges.iter().filter(|r| r.active()) {
            protected(model, record.area, remaining)?;
        }
        for rows in excluded {
            protected(model, crate::sheet::region(id, rows, 0..columns), remaining)?;
        }
    }
    Ok(())
}
