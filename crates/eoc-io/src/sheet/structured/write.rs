use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use super::{child, children, filters, id, root};
use crate::sheet::{encode_name, reference, typed::formula_xml};
use crate::{
    Error, MAX_EXPANDED_BYTES, Parts, Result,
    opc::{self, Opc},
    xml::{self, Edits, escape},
};
use eoc_model::{
    AutoFilter, StructuredColumn, StructuredTable, Table, TableAppearance, TableTotal,
    TotalFunction,
};
use roxmltree::Node;

mod patch;
mod query;

pub(in crate::sheet) use query::{names, queried};

fn name(value: &str) -> Result<String> {
    Ok(encode_name(value)?
        .replace('\n', "&#10;")
        .replace('\t', "&#9;"))
}

fn total_attributes(total: &TableTotal) -> Result<(&'static str, Option<String>)> {
    Ok(match total {
        TableTotal::None => ("none", None),
        TableTotal::Label(s) => ("none", Some(name(s)?)),
        TableTotal::Function(f) => (
            match f {
                TotalFunction::Average => "average",
                TotalFunction::Count => "count",
                TotalFunction::CountNums => "countNums",
                TotalFunction::Max => "max",
                TotalFunction::Min => "min",
                TotalFunction::StdDev => "stdDev",
                TotalFunction::Sum => "sum",
                TotalFunction::Var => "var",
            },
            None,
        ),
        TableTotal::Formula(_) => ("custom", None),
    })
}

fn custom(column: &StructuredColumn) -> Option<&str> {
    match &column.total {
        TableTotal::Formula(s) => Some(s),
        _ => None,
    }
}

fn formula(key: &str, source: &str, array: bool, ns: &str) -> Result<String> {
    let text = formula_xml(source)?;
    let array = if array { r#" array="1""# } else { "" };
    let space = xml::space(&text);
    Ok(format!(
        r#"<{key} xmlns="{ns}"{array}{space}>{text}</{key}>"#
    ))
}

/// `link` holds the attributes of a column in a table that is bound to a query or an XML map.
fn column(c: &StructuredColumn, link: &str, ns: &str) -> Result<String> {
    let mut xml = format!(
        r#"<tableColumn xmlns="{ns}" id="{}" name="{}"{link}"#,
        c.id,
        name(&c.name)?
    );
    let (function, label) = total_attributes(&c.total)?;
    if function != "none" {
        write!(xml, r#" totalsRowFunction="{function}""#).map_err(|_| Error::Limit)?;
    }
    if let Some(text) = label {
        write!(xml, r#" totalsRowLabel="{text}""#).map_err(|_| Error::Limit)?;
    }
    xml.push('>');
    if let Some(source) = &c.calculated {
        xml.push_str(&formula("calculatedColumnFormula", source, c.array, ns)?);
    }
    if let Some(source) = custom(c) {
        xml.push_str(&formula("totalsRowFormula", source, c.total_array, ns)?);
    }
    xml.push_str("</tableColumn>");
    Ok(xml)
}

fn appearance(style: &TableAppearance, ns: &str) -> Result<String> {
    let mut xml = format!(r#"<tableStyleInfo xmlns="{ns}""#);
    if let Some(s) = &style.name {
        write!(xml, r#" name="{}""#, name(s)?).map_err(|_| Error::Limit)?;
    }
    write!(
        xml,
        r#" showFirstColumn="{}" showLastColumn="{}" showRowStripes="{}" showColumnStripes="{}"/>"#,
        u8::from(style.show_first_column),
        u8::from(style.show_last_column),
        u8::from(style.show_row_stripes),
        u8::from(style.show_column_stripes)
    )
    .map_err(|_| Error::Limit)?;
    Ok(xml)
}

fn bounds(t: &StructuredTable, filter: bool) -> String {
    let start = reference(t.rows.start, t.first_column);
    let last = if filter {
        t.data_rows().end
    } else {
        t.rows.end
    };
    let end = reference(last - 1, t.column_range().end - 1);
    format!("{start}:{end}")
}

fn criteria(sheet: &Table, id: u32) -> Option<&AutoFilter> {
    sheet.filters().iter().find(|f| f.table_id == Some(id))
}

fn filter(sheet: &Table, t: &StructuredTable, ns: &str) -> Result<String> {
    if !t.filter {
        if criteria(sheet, t.id).is_some() {
            return Err(Error::Unrepresentable);
        }
        return Ok(String::new());
    }
    let saved = filters::write(
        sheet,
        t.rows.start,
        t.first_column,
        t.data_rows().end - 1,
        t.column_range().end - 1,
        ns,
    )?;
    Ok(saved.unwrap_or_else(|| format!(r#"<autoFilter xmlns="{ns}" ref="{}"/>"#, bounds(t, true))))
}

fn fresh(sheet: &Table, t: &StructuredTable, ns: &str) -> Result<String> {
    let name = name(&t.name)?;
    let header = u8::from(t.header);
    let totals = u8::from(t.totals);
    let mut xml = format!(
        r#"<table xmlns="{ns}" id="{}" name="{name}" displayName="{name}" ref="{}" headerRowCount="{header}" totalsRowCount="{totals}" totalsRowShown="{totals}">"#,
        t.id,
        bounds(t, false)
    );
    xml.push_str(&filter(sheet, t, ns)?);
    write!(xml, r#"<tableColumns count="{}">"#, t.columns.len()).map_err(|_| Error::Limit)?;
    for c in &t.columns {
        xml.push_str(&column(c, "", ns)?);
        if xml.len() > MAX_EXPANDED_BYTES {
            return Err(Error::Limit);
        }
    }
    xml.push_str("</tableColumns>");
    if let Some(style) = &t.appearance {
        xml.push_str(&appearance(style, ns)?);
    }
    xml.push_str("</table>");
    Ok(xml)
}

fn table_filters(sheet: &Table) -> impl Iterator<Item = &AutoFilter> {
    sheet.filters().iter().filter(|f| f.table_id.is_some())
}

pub(in crate::sheet) fn write(
    book: &Opc<'_>,
    out: &mut Parts,
    path: &str,
    old: Option<&Table>,
    new: &Table,
    xml: String,
) -> Result<String> {
    let ns = book.class.sheet();
    let rel = book.class.rel();
    let tables = new.structured_tables();
    if old.is_none() && tables.is_empty()
        || old.is_some_and(|b| {
            b.structured_tables() == tables && table_filters(b).eq(table_filters(new))
        })
    {
        return Ok(xml);
    }
    xml::blocks::in_frame(xml, |xml| {
        let doc = xml::parse(&xml)?;
        let sheet = root(&doc, ns, "worksheet")?;
        let list = child(sheet, "tableParts")?;
        let before = old
            .into_iter()
            .flat_map(Table::structured_tables)
            .map(|t| (t.id, t))
            .collect::<BTreeMap<_, _>>();
        let after = tables.iter().map(|t| (t.id, t)).collect::<BTreeMap<_, _>>();
        let mut seen = BTreeSet::new();
        let mut edits = Edits::default();
        if let Some(parts) = list {
            for link in children(parts, "tablePart") {
                let rid = link.attribute((rel, "id")).ok_or(Error::InvalidXml)?;
                let part = book.related(path, rid, "table")?;
                let source = book.xml(&part)?;
                let table_doc = xml::parse(source)?;
                let node = root(&table_doc, ns, "table")?;
                let key = id(node)?;
                let prev = before.get(&key).ok_or(Error::Unrepresentable)?;
                if !seen.insert(key) {
                    return Err(Error::InvalidPackage);
                }
                if let Some(next) = after.get(&key) {
                    let changed_filter = old.and_then(|b| criteria(b, key)) != criteria(new, key);
                    if prev != next || changed_filter {
                        let sheets = [old.ok_or(Error::Unrepresentable)?, new];
                        let tables: [&StructuredTable; 2] = [prev, next];
                        let query = query::follow(book, &part, tables, ns)?;
                        let own = query.as_ref();
                        let updated = patch::update(node, tables, sheets, changed_filter, own, ns)?;
                        out.set(&part, updated)?;
                        if let Some(query) = query {
                            match query.text {
                                Some(text) => out.set(&query.part, text)?,
                                None => opc::remove_table_query(book, out, &part, &query.part)?,
                            }
                        }
                    }
                } else {
                    if !patch::removable(node)
                        || link.attributes().len() != 1
                        || link.children().next().is_some()
                    {
                        return Err(Error::Unrepresentable);
                    }
                    if let Some(query) = book.single_related(&part, "queryTable")? {
                        opc::remove_table_query(book, out, &part, &query)?;
                    }
                    opc::remove_sheet_table(book, out, path, rid)?;
                    if !tables.is_empty() {
                        edits.replace(link.range(), String::new());
                    }
                }
            }
            if tables.is_empty() {
                if parts
                    .attributes()
                    .any(|a| a.namespace().is_some() || a.name() != "count")
                    || parts.children().any(|n| {
                        !(n.has_tag_name((ns, "tablePart"))
                            || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()))
                    })
                {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(parts.range(), String::new());
            } else if tables.len() != before.len() {
                patch::attribute(parts, "count", Some(tables.len().to_string()), &mut edits);
            }
        }
        if seen.len() != before.len() {
            return Err(Error::Unrepresentable);
        }
        let mut added = String::new();
        for t in tables.iter().filter(|t| !seen.contains(&t.id)) {
            let rid = opc::attach_sheet_table(book, out, path, fresh(new, t, ns)?)?;
            write!(
                added,
                r#"<tablePart xmlns="{ns}" xmlns:r="{rel}" r:id="{}"/>"#,
                escape(&rid)?
            )
            .map_err(|_| Error::Limit)?;
        }
        if !added.is_empty() {
            if let Some(parts) = list {
                edits.append(parts, added)?;
            } else {
                let xml = format!(
                    r#"<tableParts xmlns="{ns}" count="{}">{added}</tableParts>"#,
                    tables.len()
                );
                if let Some(ext) = child(sheet, "extLst")? {
                    let at = ext.range().start;
                    edits.replace(at..at, xml);
                } else {
                    edits.append(sheet, xml)?;
                }
            }
        }
        edits.apply(&xml)
    })
}
