use super::{
    area, child, children, constraints::flag, decode_name, encode_name, number, pivot::revision,
    reference,
};
use crate::{
    Error, Result,
    xml::{self, Edits},
};
use eoc_model::{
    AutoFilter, DateSpan, FilterColumn, FilterCondition, FilterCriterion, FilterOperator, Table,
    format::DateSystem,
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

const SPANS: [&str; 6] = ["year", "month", "day", "hour", "minute", "second"];

/// None when a part is missing or has no meaning.
fn span(node: Node<'_, '_>) -> Option<DateSpan> {
    let grouping = node.attribute("dateTimeGrouping")?;
    let depth = SPANS.iter().position(|name| *name == grouping)? + 1;
    let mut fields = [0; 6];
    for (field, name) in fields.iter_mut().zip(SPANS).take(depth) {
        *field = node.attribute(name)?.trim().parse().ok()?;
    }
    Some(DateSpan {
        fields,
        depth: depth as u8,
    })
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
        let (mut items, mut spans) = (Vec::new(), Vec::new());
        for entry in node.children().filter(Node::is_element) {
            if entry.has_tag_name((ns, "dateGroupItem")) {
                let Some(span) = span(entry) else {
                    return Ok(FilterCondition::Preserved);
                };
                spans.push(span);
                continue;
            }
            if !entry.has_tag_name((ns, "filter")) || extra(entry, &["val"]) || entry.has_children()
            {
                return Ok(FilterCondition::Preserved);
            }
            items.push(decode_name(
                entry.attribute("val").ok_or(Error::InvalidXml)?,
            )?);
        }
        let blank = flag(node, "blank")?.unwrap_or(false);
        if !spans.is_empty() {
            return Ok(FilterCondition::Dates {
                spans,
                items,
                blank,
            });
        }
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

pub(super) fn worksheet(node: Node<'_, '_>, sheet: &mut Table, system: DateSystem) -> Result<()> {
    if let Some(filter) = child(node, "autoFilter")? {
        let Some(raw) = filter.attribute("ref") else {
            return Ok(());
        };
        let (rows, columns) = area(&raw.replace('$', ""))?;
        read(
            node,
            [rows.start, rows.end - 1],
            [columns.start, columns.end - 1],
            sheet,
            system,
        )?;
    }
    Ok(())
}

pub(super) fn read(
    node: Node<'_, '_>,
    [row, last_row]: [u32; 2],
    [col, last_col]: [u32; 2],
    sheet: &mut Table,
    system: DateSystem,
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
    eoc_table::organize::read_filter_visibility(sheet, &mut f, system)?;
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

fn encode_column(rule: &FilterColumn) -> Result<String> {
    let mut s = format!(r#"<filterColumn colId="{}">"#, rule.column);
    let mut condition = rule.condition.clone();
    eoc_table::organize::check_texts(&condition)?;
    eoc_table::organize::settle(&mut condition);
    match &condition {
        FilterCondition::Values { items, blank } | FilterCondition::Dates { items, blank, .. } => {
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
            // The schema wants the texts first and the dates after them.
            if let FilterCondition::Dates { spans, .. } = &condition {
                for span in spans {
                    let depth = usize::from(span.depth).clamp(1, 6);
                    s.push_str("<dateGroupItem");
                    for (name, value) in SPANS.iter().zip(span.fields).take(depth) {
                        s.push_str(&format!(r#" {name}="{value}""#));
                    }
                    let grouping = SPANS[depth - 1];
                    s.push_str(&format!(r#" dateTimeGrouping="{grouping}"/>"#));
                    if s.len() > crate::MAX_EXPANDED_BYTES {
                        return Err(Error::Limit);
                    }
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
    Ok(s)
}

fn encode(f: &AutoFilter, ns: &str) -> Result<String> {
    let a = reference(f.rows.start, f.columns.start);
    let b = reference(f.rows.end - 1, f.columns.end - 1);
    let mut s = format!(r#"<autoFilter xmlns="{ns}" ref="{a}:{b}">"#);
    for rule in &f.criteria {
        s.push_str(&encode_column(rule)?);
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

/// Changes a filter where it stands, so that conditions without an editor and other markup stay.
pub(super) fn revise(
    filter: Node<'_, '_>,
    old: &[FilterColumn],
    new: &[FilterColumn],
    bounds: &str,
    edits: &mut Edits,
) -> Result<()> {
    let ns = filter.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let nodes = children(filter, "filterColumn").collect::<Vec<_>>();
    if nodes.iter().any(|n| n.parent() != Some(filter)) {
        return Err(Error::Unrepresentable);
    }
    // A table without conditions has buttons only, for which the model holds no columns.
    let known = old.len() == nodes.len();
    if !known && !old.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let preserved = |columns: &[FilterColumn]| {
        let mut count = 0;
        for column in columns {
            count += usize::from(column.condition == FilterCondition::Preserved);
        }
        count
    };
    if preserved(old) > 1 && preserved(old) != preserved(new) {
        return Err(Error::Unrepresentable);
    }
    if known {
        let mut left = old.iter().zip(&nodes).collect::<Vec<_>>();
        let mut added = String::new();
        for column in new {
            let same = left
                .iter()
                .position(|(old, _)| old.condition == column.condition);
            let Some(at) = same else {
                added.push_str(&encode_column(column)?.replacen(
                    "<filterColumn",
                    &format!(r#"<filterColumn xmlns="{ns}""#),
                    1,
                ));
                continue;
            };
            let (was, node) = left.remove(at);
            if was.column != column.column {
                let attr = node.attribute_node("colId").ok_or(Error::InvalidXml)?;
                edits.replace(attr.range_value(), column.column.to_string());
            }
        }
        for (_, node) in left {
            edits.replace(node.range(), String::new());
        }
        if !added.is_empty() {
            let after = children(filter, "sortState")
                .chain(children(filter, "extLst"))
                .next();
            match after {
                Some(next) => edits.replace(next.range().start..next.range().start, added),
                None => edits.append(filter, added)?,
            }
        }
    }
    let attr = filter.attribute_node("ref").ok_or(Error::InvalidXml)?;
    if attr.value() != bounds {
        if let Some(sort) = child(filter, "sortState")? {
            move_sort(sort, attr.value(), bounds, edits)?;
        }
        edits.replace(attr.range_value(), bounds.to_owned());
    }
    Ok(())
}

/// The order that was last applied moves with its range. In a range of another size it no longer holds.
pub(super) fn move_sort(sort: Node<'_, '_>, from: &str, to: &str, edits: &mut Edits) -> Result<()> {
    let ((rows, columns), (new_rows, new_columns)) = (area(from)?, area(to)?);
    if rows.len() != new_rows.len() || columns.len() != new_columns.len() {
        edits.replace(sort.range(), String::new());
        return Ok(());
    }
    let shift = |at: u32, from: u32, to: u32| (at + to).checked_sub(from).ok_or(Error::InvalidXml);
    for attr in sort
        .descendants()
        .filter_map(|node| node.attribute_node("ref"))
    {
        let (r, c) = area(attr.value())?;
        let first = reference(
            shift(r.start, rows.start, new_rows.start)?,
            shift(c.start, columns.start, new_columns.start)?,
        );
        let last = reference(
            shift(r.end - 1, rows.start, new_rows.start)?,
            shift(c.end - 1, columns.start, new_columns.start)?,
        );
        let text = if attr.value().contains(':') {
            format!("{first}:{last}")
        } else {
            first
        };
        edits.replace(attr.range_value(), text);
    }
    Ok(())
}

fn worksheet_filter(table: &Table) -> Option<&AutoFilter> {
    table.filters().iter().find(|f| f.table_id.is_none())
}

fn verify_visibility(sheet: &Table, system: DateSystem) -> Result<()> {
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
        eoc_table::organize::read_filter_visibility(&mut replay, &mut filter, system)?;
        restored.push(filter);
    }
    replay.set_filters(restored)?;
    if replay.filters() != filters || replay.grid() != sheet.grid() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(super) fn save(
    old: Option<&Table>,
    new: &Table,
    ns: &str,
    source: String,
    system: DateSystem,
) -> Result<String> {
    verify_visibility(new, system)?;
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
            if let Some(filter) = child(root, "autoFilter")? {
                let old = before.ok_or(Error::Unrepresentable)?;
                match after {
                    Some(new) => {
                        let first = reference(new.rows.start, new.columns.start);
                        let last = reference(new.rows.end - 1, new.columns.end - 1);
                        let bounds = format!("{first}:{last}");
                        revise(filter, &old.criteria, &new.criteria, &bounds, &mut edits)?;
                    }
                    None => edits.replace(filter.range(), String::new()),
                }
            } else if let Some(xml) = after.map(|f| encode(f, ns)).transpose()? {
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

#[cfg(test)]
mod tests {
    use eoc_model::ModelError;

    use super::*;

    fn stored(condition: FilterCondition) -> String {
        let column = FilterColumn {
            column: 0,
            condition,
        };
        encode_column(&column).unwrap()
    }

    fn inside(text: &str) -> String {
        format!(r#"<filterColumn colId="0">{text}</filterColumn>"#)
    }

    /// The forms of Excel 16.0.20625, see bench/office/excel_filter_texts.ps1.
    #[test]
    fn conditions_on_empty_cells_are_stored_as_excel_stores_them() {
        let values = |items: &[&str], blank| FilterCondition::Values {
            items: items.iter().map(|item| (*item).to_owned()).collect(),
            blank,
        };
        let only = r#"<filters blank="1"></filters>"#;
        assert_eq!(stored(values(&[""], false)), inside(only));
        assert_eq!(stored(values(&[], true)), inside(only));
        assert_eq!(
            stored(values(&["North", "", "  "], false)),
            inside(r#"<filters blank="1"><filter val="North"/></filters>"#)
        );
        let not = |value: &str| FilterCondition::Custom {
            first: FilterCriterion {
                operator: FilterOperator::NotEqual,
                value: value.into(),
            },
            second: None,
            and: false,
        };
        let filled =
            r#"<customFilters><customFilter operator="notEqual" val=" "/></customFilters>"#;
        assert_eq!(stored(not("")), inside(filled));
        assert_eq!(stored(not(" ")), inside(filled));
    }
    #[test]
    fn a_filter_on_a_text_over_255_characters_is_refused_by_name() {
        let listed = |text: String| FilterCondition::Values {
            items: vec!["North".into(), text],
            blank: false,
        };
        let compared = |text: String| FilterCondition::Custom {
            first: FilterCriterion {
                operator: FilterOperator::NotEqual,
                value: "North".into(),
            },
            second: Some(FilterCriterion {
                operator: FilterOperator::Equal,
                value: text,
            }),
            and: false,
        };
        for condition in [listed("x".repeat(256)), compared("界".repeat(256))] {
            let column = FilterColumn {
                column: 0,
                condition,
            };
            let error = encode_column(&column).unwrap_err();
            assert_eq!(error, Error::Model(ModelError::LongFilterText));
        }
        assert!(stored(listed("界".repeat(255))).contains("<filters>"));
        assert!(stored(compared("x".repeat(255))).contains("<customFilters>"));
    }
}
