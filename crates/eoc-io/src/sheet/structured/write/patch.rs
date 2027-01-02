use super::query::Query;
use super::*;
use crate::sheet::pivot::revision;

// Values have already been encoded for their particular OOXML attribute type.
pub(super) fn attribute(node: Node<'_, '_>, key: &str, value: Option<String>, edits: &mut Edits) {
    match (node.attribute_node(key), value) {
        (Some(a), Some(s)) => edits.replace(a.range_value(), s),
        (Some(a), None) => edits.replace(a.range(), String::new()),
        (None, Some(s)) => {
            let range = node.range();
            let raw = &node.document().input_text()[range.clone()];
            let at = range.start
                + raw
                    .find([' ', '\t', '\r', '\n', '/', '>'])
                    .unwrap_or(raw.len());
            edits.replace(at..at, format!(r#" {key}="{s}""#));
        }
        (None, None) => {}
    }
}

fn known(node: Node<'_, '_>, ns: &str) -> bool {
    if !node.is_element() {
        return node.is_text();
    }
    if node.tag_name().namespace() != Some(ns) {
        return false;
    }
    let attrs: &[&str] = match node.tag_name().name() {
        "table" => &[
            "id",
            "name",
            "displayName",
            "ref",
            "headerRowCount",
            "totalsRowCount",
            "totalsRowShown",
            "tableType",
            "headerRowDxfId",
            "dataDxfId",
            "totalsRowDxfId",
            "headerRowBorderDxfId",
            "tableBorderDxfId",
            "totalsRowBorderDxfId",
            "headerRowCellStyle",
            "dataCellStyle",
            "totalsRowCellStyle",
        ],
        "tableColumns" => &["count"],
        "tableColumn" => &[
            "id",
            "name",
            "totalsRowFunction",
            "totalsRowLabel",
            "headerRowDxfId",
            "dataDxfId",
            "totalsRowDxfId",
            "headerRowCellStyle",
            "dataCellStyle",
            "totalsRowCellStyle",
            "uniqueName",
            "queryTableFieldId",
        ],
        "xmlColumnPr" => &["mapId", "xpath", "denormalized", "xmlDataType"],
        "calculatedColumnFormula" | "totalsRowFormula" => &["array"],
        "tableStyleInfo" => &[
            "name",
            "showRowStripes",
            "showColumnStripes",
            "showFirstColumn",
            "showLastColumn",
        ],
        "autoFilter" => &["ref"],
        "filterColumn" => &["colId"],
        "filters" => &["blank"],
        "filter" => &["val"],
        "dateGroupItem" => &[
            "year",
            "month",
            "day",
            "hour",
            "minute",
            "second",
            "dateTimeGrouping",
        ],
        // EOC keeps these rules until a new one takes their place.
        "top10" => &["top", "percent", "val", "filterVal"],
        "dynamicFilter" => &["type", "val", "valIso", "maxVal", "maxValIso"],
        "colorFilter" => &["dxfId", "cellColor"],
        "iconFilter" => &["iconSet", "iconId"],
        "customFilters" => &["and"],
        "customFilter" => &["operator", "val"],
        _ => return false,
    };
    node.attributes().all(|a| {
        revision(a) || xml::is_space(&a) || a.namespace().is_none() && attrs.contains(&a.name())
    })
}

pub(super) fn removable(node: Node<'_, '_>) -> bool {
    let Some(ns) = node.tag_name().namespace() else {
        return false;
    };
    node.descendants().all(|n| known(n, ns))
}

fn insert_before(
    parent: Node<'_, '_>,
    keys: &[&str],
    xml: String,
    edits: &mut Edits,
) -> Result<()> {
    if let Some(next) = parent.children().find(|n| {
        n.is_element()
            && n.tag_name().namespace() == parent.tag_name().namespace()
            && keys.contains(&n.tag_name().name())
    }) {
        let at = next.range().start;
        edits.replace(at..at, xml);
    } else {
        edits.append(parent, xml)?;
    }
    Ok(())
}

fn update_column(
    node: Node<'_, '_>,
    old: &StructuredColumn,
    next: &StructuredColumn,
    ns: &str,
    edits: &mut Edits,
) -> Result<()> {
    if old.name != next.name {
        attribute(node, "name", Some(name(&next.name)?), edits);
    }
    if old.total != next.total {
        let (function, label) = total_attributes(&next.total)?;
        attribute(
            node,
            "totalsRowFunction",
            (function != "none").then(|| function.to_owned()),
            edits,
        );
        attribute(node, "totalsRowLabel", label, edits);
    }
    let mut added = String::new();
    let calculated = |c: &StructuredColumn| Some((c.calculated.clone()?, c.array));
    let total = |c: &StructuredColumn| Some((custom(c)?.to_owned(), c.total_array));
    for (key, from, to) in [
        ("calculatedColumnFormula", calculated(old), calculated(next)),
        ("totalsRowFormula", total(old), total(next)),
    ] {
        if from == to {
            continue;
        }
        match (child(node, key)?, to) {
            (Some(existing), Some((text, array))) if existing.children().all(|n| n.is_text()) => {
                let text = formula_xml(&text)?;
                xml::keep_space(existing, &text, edits)?;
                edits.set_inner(existing, text)?;
                if from.is_some_and(|(_, was)| was != array) {
                    attribute(existing, "array", array.then(|| "1".to_owned()), edits);
                }
            }
            (Some(existing), None) if removable(existing) => {
                edits.replace(existing.range(), String::new())
            }
            (None, Some((text, array))) => added.push_str(&formula(key, &text, array, ns)?),
            _ => return Err(Error::Unrepresentable),
        }
    }
    if !added.is_empty() {
        insert_before(
            node,
            &["totalsRowFormula", "xmlColumnPr", "extLst"],
            added,
            edits,
        )?;
    }
    Ok(())
}

fn columns(
    node: Node<'_, '_>,
    [old, next]: [&StructuredTable; 2],
    query: Option<&Query>,
    ns: &str,
    edits: &mut Edits,
) -> Result<()> {
    let list = child(node, "tableColumns")?.ok_or(Error::InvalidXml)?;
    let mut mapped = false;
    for entry in children(list, "tableColumn") {
        let key = id(entry)?;
        mapped |=
            child(entry, "xmlColumnPr")?.is_some() && next.columns.iter().any(|c| c.id == key);
    }
    let kind = node.attribute("tableType");
    // As in Excel, a table that has no column of its source any more is a plain one.
    let released = match kind {
        Some("queryTable") => query.is_some_and(|query| query.text.is_none()),
        Some("xml") => !mapped,
        _ => false,
    };
    if released {
        attribute(node, "tableType", None, edits);
    }
    // Excel does not open a bound table with a column that lacks its unique name.
    let bound = !released && kind.is_some_and(|kind| kind != "worksheet");
    let fresh = |c: &StructuredColumn| {
        let mut link = String::new();
        if bound {
            link.push_str(&format!(r#" uniqueName="{}""#, c.id));
        }
        if let Some(field) = query.and_then(|query| query.fields.get(&c.id))
            && !released
        {
            link.push_str(&format!(r#" queryTableFieldId="{field}""#));
        }
        column(c, &link, ns)
    };
    let previous = old
        .columns
        .iter()
        .map(|c| (c.id, c))
        .collect::<BTreeMap<_, _>>();
    let current = next
        .columns
        .iter()
        .map(|c| (c.id, c))
        .collect::<BTreeMap<_, _>>();
    if previous.len() != current.len() {
        attribute(list, "count", Some(current.len().to_string()), edits);
    }
    let mut ordered = next.columns.iter().peekable();
    for entry in children(list, "tableColumn") {
        let key = id(entry)?;
        if !current.contains_key(&key) {
            edits.replace(entry.range(), String::new());
            continue;
        }
        let at = entry.range().start;
        while ordered
            .peek()
            .is_some_and(|c| !previous.contains_key(&c.id))
        {
            let c = ordered.next().ok_or(Error::Unrepresentable)?;
            edits.replace(at..at, fresh(c)?);
        }
        let new = ordered.next().ok_or(Error::Unrepresentable)?;
        if key != new.id {
            return Err(Error::Unrepresentable);
        }
        if released {
            attribute(entry, "uniqueName", None, edits);
            attribute(entry, "queryTableFieldId", None, edits);
        }
        let old = previous.get(&key).ok_or(Error::Unrepresentable)?;
        if *old != new {
            update_column(entry, old, new, ns, edits)?;
        }
    }
    let mut tail = String::new();
    for c in ordered {
        if previous.contains_key(&c.id) {
            return Err(Error::Unrepresentable);
        }
        tail.push_str(&fresh(c)?);
        if tail.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    if !tail.is_empty() {
        edits.append(list, tail)?;
    }
    Ok(())
}

pub(super) fn update(
    node: Node<'_, '_>,
    [old, next]: [&StructuredTable; 2],
    [before, sheet]: [&Table; 2],
    changed_filter: bool,
    query: Option<&Query>,
    ns: &str,
) -> Result<String> {
    let mut edits = Edits::default();
    if old.name != next.name {
        let s = name(&next.name)?;
        attribute(node, "displayName", Some(s.clone()), &mut edits);
        if node.attribute("name").is_some() {
            attribute(node, "name", Some(s), &mut edits);
        }
    }
    let moved = old.rows != next.rows || old.column_range() != next.column_range();
    if moved {
        if let Some(sort) = child(node, "sortState")? {
            filters::move_sort(sort, &bounds(old, true), &bounds(next, true), &mut edits)?;
        }
        attribute(node, "ref", Some(bounds(next, false)), &mut edits);
    }
    if old.header != next.header {
        attribute(
            node,
            "headerRowCount",
            Some(u8::from(next.header).to_string()),
            &mut edits,
        );
    }
    if old.totals != next.totals {
        let n = u8::from(next.totals).to_string();
        attribute(node, "totalsRowCount", Some(n.clone()), &mut edits);
        attribute(node, "totalsRowShown", Some(n), &mut edits);
    }
    let bounds_changed = bounds(old, true) != bounds(next, true);
    if old.filter != next.filter || changed_filter || old.filter && bounds_changed {
        match child(node, "autoFilter")? {
            Some(existing) if next.filter => {
                let columns = |id, table| {
                    let filter: Option<&AutoFilter> = criteria(table, id);
                    filter.map(|f| f.criteria.as_slice()).unwrap_or_default()
                };
                let (was, now) = (columns(old.id, before), columns(next.id, sheet));
                filters::revise(existing, was, now, &bounds(next, true), &mut edits)?;
            }
            Some(existing) => edits.replace(existing.range(), filter(sheet, next, ns)?),
            None => {
                let xml = filter(sheet, next, ns)?;
                if !xml.is_empty() {
                    insert_before(node, &["sortState", "tableColumns"], xml, &mut edits)?;
                }
            }
        }
    }
    if old.columns != next.columns {
        columns(node, [old, next], query, ns, &mut edits)?;
    }
    if old.appearance != next.appearance {
        let xml = next
            .appearance
            .as_ref()
            .map(|s| appearance(s, ns))
            .transpose()?
            .unwrap_or_default();
        if let Some(existing) = child(node, "tableStyleInfo")? {
            if !removable(existing) {
                return Err(Error::Unrepresentable);
            }
            edits.replace(existing.range(), xml);
        } else {
            insert_before(node, &["extLst"], xml, &mut edits)?;
        }
    }
    edits.apply(node.document().input_text())
}
