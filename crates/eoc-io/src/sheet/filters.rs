use super::pivot::revision;
use super::{
    area, child, children, constraints::flag, decode_name, encode_name, number, reference,
};
use crate::{
    Error, Result,
    xml::{self, Edits},
};
use eoc_model::{
    AutoFilter, FilterColumn, FilterCondition, FilterCriterion, FilterOperator, Table,
};
use roxmltree::Node;

const OPS: [(&str, FilterOperator); 6] = [
    ("equal", FilterOperator::Equal),
    ("notEqual", FilterOperator::NotEqual),
    ("greaterThan", FilterOperator::Greater),
    ("lessThan", FilterOperator::Less),
    ("greaterThanOrEqual", FilterOperator::GreaterOrEqual),
    ("lessThanOrEqual", FilterOperator::LessOrEqual),
];

fn criterion(node: Node<'_, '_>) -> Result<FilterCriterion> {
    let op = node.attribute("operator").unwrap_or("equal");
    let operator = OPS
        .iter()
        .find_map(|(name, code)| (*name == op).then_some(*code))
        .ok_or(Error::InvalidXml)?;
    let value = decode_name(node.attribute("val").ok_or(Error::InvalidXml)?)?;
    Ok(FilterCriterion { operator, value })
}

fn extra(node: Node<'_, '_>, allowed: &[&str]) -> bool {
    node.attributes()
        .any(|a| !revision(a) && (a.namespace().is_some() || !allowed.contains(&a.name())))
}

fn condition(column: Node<'_, '_>) -> Result<FilterCondition> {
    let ns = column.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let mut entries = column.children().filter(Node::is_element);
    let Some(node) = entries.next() else {
        return Ok(FilterCondition::Preserved);
    };
    if entries.next().is_some() || extra(column, &["colId"]) {
        return Ok(FilterCondition::Preserved);
    }
    if node.has_tag_name((ns, "filters")) && !extra(node, &["blank"]) {
        let mut items = Vec::new();
        for entry in node.children().filter(Node::is_element) {
            if !entry.has_tag_name((ns, "filter")) || extra(entry, &["val"]) || entry.has_children()
            {
                return Ok(FilterCondition::Preserved);
            }
            items.push(decode_name(
                entry.attribute("val").ok_or(Error::InvalidXml)?,
            )?);
        }
        let blank = flag(node, "blank")?.unwrap_or(false);
        if items.is_empty() && !blank {
            return Ok(FilterCondition::Preserved);
        }
        Ok(FilterCondition::Values { items, blank })
    } else if node.has_tag_name((ns, "customFilters")) && !extra(node, &["and"]) {
        if node.children().filter(Node::is_element).any(|n| {
            !n.has_tag_name((ns, "customFilter"))
                || extra(n, &["operator", "val"])
                || n.has_children()
        }) {
            return Ok(FilterCondition::Preserved);
        }
        let mut tests = children(node, "customFilter");
        let first = criterion(tests.next().ok_or(Error::InvalidXml)?)?;
        let second = tests.next().map(criterion).transpose()?;
        if tests.next().is_some() {
            return Err(Error::InvalidXml);
        }
        Ok(FilterCondition::Custom {
            first,
            second,
            and: flag(node, "and")?.unwrap_or(false),
        })
    } else {
        Ok(FilterCondition::Preserved)
    }
}

pub(super) fn worksheet(node: Node<'_, '_>, sheet: &mut Table) -> Result<()> {
    if let Some(filter) = child(node, "autoFilter")? {
        let Some(raw) = filter.attribute("ref") else {
            return Ok(());
        };
        let (rows, columns) = area(&raw.replace('$', ""))?;
        read(
            node,
            rows.start,
            columns.start,
            rows.end - 1,
            columns.end - 1,
            sheet,
        )?;
    }
    Ok(())
}

pub(super) fn read(
    node: Node<'_, '_>,
    row: u32,
    col: u32,
    last_row: u32,
    last_col: u32,
    sheet: &mut Table,
) -> Result<()> {
    let Some(filter) = child(node, "autoFilter")? else {
        return Ok(());
    };
    let table_id = if node.has_tag_name("table") {
        Some(number(node.attribute("id").ok_or(Error::InvalidXml)?)?)
    } else {
        None
    };
    let mut criteria = Vec::new();
    for n in children(filter, "filterColumn") {
        let column = number(n.attribute("colId").ok_or(Error::InvalidXml)?)?;
        criteria.push(FilterColumn {
            column,
            condition: condition(n)?,
        });
    }
    if criteria.is_empty() && table_id.is_some() {
        return Ok(());
    }
    let mut f = AutoFilter {
        table_id,
        rows: row..last_row + 1,
        columns: col..last_col + 1,
        criteria,
        excluded: Vec::new(),
    };
    f.validate(sheet).map_err(|_| Error::InvalidXml)?;
    eoc_table::organize::read_filter_visibility(sheet, &mut f)?;
    let mut filters = sheet.filters().to_vec();
    filters.push(f);
    sheet.set_filters(filters)?;
    Ok(())
}

/// A line break or tab that stands in an attribute as it is counts as a space.
fn attribute(value: &str) -> Result<String> {
    Ok(encode_name(value)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;"))
}

fn encode(f: &AutoFilter, ns: &str) -> Result<String> {
    let a = reference(f.rows.start, f.columns.start);
    let b = reference(f.rows.end - 1, f.columns.end - 1);
    let mut s = format!(r#"<autoFilter xmlns="{ns}" ref="{a}:{b}">"#);
    for rule in &f.criteria {
        s.push_str(&format!(r#"<filterColumn colId="{}">"#, rule.column));
        match &rule.condition {
            FilterCondition::Values { items, blank } => {
                s.push_str(if *blank {
                    r#"<filters blank="1">"#
                } else {
                    "<filters>"
                });
                for item in items {
                    s.push_str(&format!(r#"<filter val="{}"/>"#, attribute(item)?));
                    if s.len() > crate::MAX_EXPANDED_BYTES {
                        return Err(Error::Limit);
                    }
                }
                s.push_str("</filters>");
            }
            FilterCondition::Custom { first, second, and } => {
                s.push_str(if *and {
                    r#"<customFilters and="1">"#
                } else {
                    "<customFilters>"
                });
                for term in std::iter::once(first).chain(second) {
                    let op = OPS
                        .iter()
                        .find_map(|(name, code)| (*code == term.operator).then_some(*name))
                        .ok_or(Error::InvalidXml)?;
                    s.push_str(&format!(
                        r#"<customFilter operator="{op}" val="{}"/>"#,
                        attribute(&term.value)?
                    ));
                }
                s.push_str("</customFilters>");
            }
            FilterCondition::Preserved => return Err(Error::Unrepresentable),
        }
        s.push_str("</filterColumn>");
        if s.len() > crate::MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    s.push_str("</autoFilter>");
    Ok(s)
}

pub(super) fn write(
    sheet: &Table,
    row: u32,
    col: u32,
    last_row: u32,
    last_col: u32,
    ns: &str,
) -> Result<Option<String>> {
    sheet
        .filters()
        .iter()
        .find(|f| {
            f.table_id.is_some()
                && f.rows == (row..last_row + 1)
                && f.columns == (col..last_col + 1)
        })
        .map(|f| encode(f, ns))
        .transpose()
}

fn worksheet_filter(table: &Table) -> Option<&AutoFilter> {
    table.filters().iter().find(|f| f.table_id.is_none())
}

fn verify_visibility(sheet: &Table) -> Result<()> {
    let filters = sheet.filters();
    if filters.is_empty() {
        if sheet
            .grid()
            .is_some_and(|g| g.rows.filtered().next().is_some())
        {
            return Err(Error::Unrepresentable);
        }
        return Ok(());
    }
    let mut replay = sheet.clone();
    if let Some(grid) = sheet.grid() {
        replay.grid_mut().rows = grid.rows.including_filters();
    }
    // The worksheet consumes hidden rows first, then each table in tableParts order.
    let owners = std::iter::once(None).chain(sheet.structured_tables().iter().map(Some));
    let mut restored = Vec::with_capacity(filters.len());
    for owner in owners {
        let id = owner.map(|t| t.id);
        let Ok(index) = filters.binary_search_by_key(&id, |f| f.table_id) else {
            continue;
        };
        let mut filter = filters[index].clone();
        if let Some(table) = owner
            && (!table.filter
                || filter.rows != (table.rows.start..table.data_rows().end)
                || filter.columns != table.column_range())
        {
            return Err(Error::Unrepresentable);
        }
        filter.excluded.clear();
        eoc_table::organize::read_filter_visibility(&mut replay, &mut filter)?;
        restored.push(filter);
    }
    replay.set_filters(restored)?;
    if replay.filters() != filters || replay.grid() != sheet.grid() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(super) fn save(old: Option<&Table>, new: &Table, ns: &str, source: String) -> Result<String> {
    verify_visibility(new)?;
    let before = old.and_then(worksheet_filter);
    let after = worksheet_filter(new);
    let active = |table: &Table| table.filters().iter().any(|f| !f.criteria.is_empty());
    let mode = active(new);
    let changed = old.is_some_and(active) != mode;
    if before == after && !changed {
        return Ok(source);
    }
    crate::xml::blocks::in_frame(source, |source| {
        let doc = xml::parse(&source)?;
        let root = super::root(&doc, ns, "worksheet")?;
        let mut edits = Edits::default();
        if before != after
            && !matches!((before,after),(Some(a),Some(b)) if a.criteria==b.criteria&&a.rows==b.rows&&a.columns==b.columns)
        {
            let encoded = after.map(|f| encode(f, ns)).transpose()?;
            if let Some(filter) = child(root, "autoFilter")? {
                if before.is_none()
                    || filter.descendants().any(|n| n.is_comment() || n.is_pi())
                    || extra(filter, &["ref"])
                    || filter.parent() != Some(root)
                    || filter
                        .children()
                        .filter(Node::is_element)
                        .any(|n| !n.has_tag_name((ns, "filterColumn")))
                    || before.is_some_and(|f| {
                        f.criteria
                            .iter()
                            .any(|c| matches!(c.condition, FilterCondition::Preserved))
                    })
                {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(filter.range(), encoded.unwrap_or_default());
            } else if let Some(xml) = encoded {
                let mut at = child(root, "sheetData")?
                    .ok_or(Error::InvalidXml)?
                    .range()
                    .end;
                for name in [
                    "sheetCalcPr",
                    "sheetProtection",
                    "protectedRanges",
                    "scenarios",
                ] {
                    if let Some(earlier) = child(root, name)? {
                        at = earlier.range().end;
                    }
                }
                edits.replace(at..at, xml);
            }
        }
        if changed {
            if let Some(pr) = child(root, "sheetPr")? {
                crate::opc::picture::set_attribute(
                    pr,
                    "filterMode",
                    if mode { "1" } else { "0" },
                    &mut edits,
                )?;
            } else if mode {
                let pos = root
                    .children()
                    .find(Node::is_element)
                    .ok_or(Error::InvalidXml)?
                    .range()
                    .start;
                edits.replace(
                    pos..pos,
                    format!(r#"<sheetPr xmlns="{ns}" filterMode="1"/>"#),
                );
            }
        }
        edits.apply(&source)
    })
}
