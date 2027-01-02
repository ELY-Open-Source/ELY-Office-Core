//! The part of a query lists the columns of its table too. Excel 16.0.20625 was asked what it keeps there.
use std::ops::Range;

use super::patch::attribute;
use super::*;
use crate::sheet::{area, decode_name, number};

pub(super) struct Query {
    pub part: String,
    /// The part after the edit. None when no column of the query is left, which makes the table a plain one.
    pub text: Option<String>,
    /// The fields of the columns that are new.
    pub fields: BTreeMap<u32, u32>,
}

fn field(node: Node<'_, '_>, key: &str) -> Result<u32> {
    let text = node.attribute(key).ok_or(Error::Unrepresentable)?;
    text.parse().map_err(|_| Error::InvalidXml)
}

fn bound(node: Node<'_, '_>) -> Result<bool> {
    Ok(crate::sheet::constraints::flag(node, "dataBound")? != Some(false))
}

/// New columns do not come from the query. A column of the query that goes is remembered by name, so that
/// a refresh does not bring it back.
pub(super) fn follow(
    book: &Opc<'_>,
    table: &str,
    [old, next]: [&StructuredTable; 2],
    ns: &str,
) -> Result<Option<Query>> {
    let Some(part) = book.single_related(table, "queryTable")? else {
        return Ok(None);
    };
    if old
        .columns
        .iter()
        .map(|c| c.id)
        .eq(next.columns.iter().map(|c| c.id))
    {
        return Ok(None);
    }
    let doc = xml::parse(book.xml(&part)?)?;
    let top = root(&doc, ns, "queryTable")?;
    let refresh = child(top, "queryTableRefresh")?.ok_or(Error::Unrepresentable)?;
    let list = child(refresh, "queryTableFields")?.ok_or(Error::Unrepresentable)?;
    let mut known = BTreeMap::new();
    for node in children(list, "queryTableField") {
        if known.insert(field(node, "tableColumnId")?, node).is_some() {
            return Err(Error::Unrepresentable);
        }
    }
    let first = match refresh.attribute("nextId") {
        Some(text) => text.parse().map_err(|_| Error::InvalidXml)?,
        None => 1u32,
    };
    let (mut free, mut fields, mut edits) = (first, BTreeMap::new(), Edits::default());
    let (mut pending, mut own) = (String::new(), Vec::new());
    for column in &next.columns {
        if let Some(node) = known.remove(&column.id) {
            let at = node.range().start;
            if !pending.is_empty() {
                edits.replace(at..at, std::mem::take(&mut pending));
            }
            own.push(bound(node)?);
            continue;
        }
        pending.push_str(&format!(
            r#"<queryTableField xmlns="{ns}" id="{free}" dataBound="0" tableColumnId="{}"/>"#,
            column.id
        ));
        fields.insert(column.id, free);
        free = free.checked_add(1).ok_or(Error::Limit)?;
        own.push(false);
    }
    if !own.contains(&true) {
        return Ok(Some(Query {
            part,
            text: None,
            fields,
        }));
    }
    if !pending.is_empty() {
        edits.append(list, pending)?;
    }
    let (mut lost, mut count) = (String::new(), 0u32);
    for node in known.into_values() {
        if let Some(title) = node.attribute("name")
            && bound(node)?
        {
            let title = escape(title)?;
            lost.push_str(&format!(r#"<deletedField xmlns="{ns}" name="{title}"/>"#));
            count += 1;
        }
        edits.replace(node.range(), String::new());
    }
    if count > 0 {
        if let Some(gone) = child(refresh, "queryTableDeletedFields")? {
            let all = children(gone, "deletedField").count() + count as usize;
            attribute(gone, "count", Some(all.to_string()), &mut edits);
            edits.append(gone, lost)?;
        } else {
            let at = list.range().end;
            let text = format!(
                r#"<queryTableDeletedFields xmlns="{ns}" count="{count}">{lost}</queryTableDeletedFields>"#
            );
            edits.replace(at..at, text);
        }
    }
    attribute(list, "count", Some(own.len().to_string()), &mut edits);
    if free != first {
        attribute(refresh, "nextId", Some(free.to_string()), &mut edits);
    }
    let right = own.iter().rev().take_while(|own| !**own).count();
    let left = own.iter().take_while(|own| !**own).count();
    for (key, count) in [("unboundColumnsLeft", left), ("unboundColumnsRight", right)] {
        let value = (count > 0).then(|| count.to_string());
        attribute(refresh, key, value, &mut edits);
    }
    Ok(Some(Query {
        text: Some(edits.apply(doc.input_text())?),
        part,
        fields,
    }))
}

/// The tables of a worksheet that show a query, each with the part of that query.
fn tables(book: &Opc<'_>, sheet: &str) -> Result<Vec<[String; 2]>> {
    let mut found = Vec::new();
    for table in book.all_related(sheet, "table") {
        if let Some(query) = book.single_related(&table, "queryTable")? {
            found.push([table, query]);
        }
    }
    Ok(found)
}

pub(in crate::sheet) fn queried(book: &Opc<'_>, sheets: &[String]) -> Result<bool> {
    for sheet in sheets {
        if !tables(book, sheet)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The columns from the first to the last one of the query. None when its fields do not tell.
fn span(book: &Opc<'_>, [table, query]: &[String; 2]) -> Result<Option<Range<u32>>> {
    let ns = book.class.sheet();
    let (table, query) = (xml::parse(book.xml(table)?)?, xml::parse(book.xml(query)?)?);
    let (table, query) = (root(&table, ns, "table")?, root(&query, ns, "queryTable")?);
    let mut own = BTreeMap::new();
    for node in query.descendants() {
        if node.has_tag_name((ns, "queryTableField"))
            && let Some(column) = node.attribute("tableColumnId")
        {
            own.insert(number(column)?, bound(node)?);
        }
    }
    let list = child(table, "tableColumns")?.ok_or(Error::InvalidXml)?;
    let mut known = Vec::new();
    for column in children(list, "tableColumn") {
        let Some(&bound) = own.get(&id(column)?) else {
            return Ok(None);
        };
        known.push(bound);
    }
    let (_, columns) = area(table.attribute("ref").ok_or(Error::InvalidXml)?)?;
    let ends = known
        .iter()
        .position(|own| *own)
        .zip(known.iter().rposition(|own| *own));
    Ok(ends.map(|(first, last)| columns.start + first as u32..columns.start + last as u32 + 1))
}

/// The workbook with the hidden names of its queries over nothing but their columns. Excel 16.0.20625
/// does not open one where such a name begins or ends at another column of the table. The sheets come
/// with their places among the tabs.
pub(in crate::sheet) fn names(
    before: &Opc<'_>,
    book: &Opc<'_>,
    sheets: &[(usize, &str)],
) -> Result<Option<String>> {
    let title = |book: &Opc<'_>, query: &str| -> Result<Option<String>> {
        let doc = xml::parse(book.xml(query)?)?;
        let name = doc.root_element().attribute("name");
        Ok(name
            .map(decode_name)
            .transpose()?
            .map(|name| name.to_uppercase()))
    };
    let mut wanted = BTreeMap::new();
    for &(tab, sheet) in sheets {
        for own in tables(book, sheet)? {
            if let Some(title) = title(book, &own[1])? {
                wanted.insert((tab, title), Some(span(book, &own)?));
            }
        }
        for [_, query] in tables(before, sheet)? {
            if let Some(title) = title(before, &query)? {
                wanted.entry((tab, title)).or_insert(None);
            }
        }
    }
    let doc = xml::parse(book.xml(book.main)?)?;
    let list = child(root(&doc, book.class.sheet(), "workbook")?, "definedNames")?;
    let mut edits = Edits::default();
    let mut changed = false;
    for item in list
        .into_iter()
        .flat_map(|list| children(list, "definedName"))
    {
        let Some(tab) = item.attribute("localSheetId") else {
            continue;
        };
        let title = decode_name(item.attribute("name").ok_or(Error::InvalidXml)?)?;
        let key = (number(tab)? as usize, title.to_uppercase());
        let span = match wanted.get(&key) {
            Some(Some(Some(span))) => span,
            Some(None) => {
                edits.replace(item.range(), String::new());
                changed = true;
                continue;
            }
            _ => continue,
        };
        let text = item.text().unwrap_or_default();
        let Some((sheet, cells)) = text.rsplit_once('!') else {
            continue;
        };
        let Ok((rows, columns)) = area(&cells.replace('$', "")) else {
            continue;
        };
        let (start, end) = (columns.start.max(span.start), columns.end.min(span.end));
        if start >= end || (start..end) == columns {
            continue;
        }
        if item.children().count() != 1 {
            return Err(Error::Unrepresentable);
        }
        let absolute = |row, column| {
            let cell = reference(row, column);
            let (letters, digits) = cell.split_at(cell.len() - (row + 1).to_string().len());
            format!("${letters}${digits}")
        };
        let cells = [absolute(rows.start, start), absolute(rows.end - 1, end - 1)].join(":");
        edits.set_inner(item, escape(&format!("{sheet}!{cells}"))?)?;
        changed = true;
    }
    changed.then(|| edits.apply(doc.input_text())).transpose()
}
