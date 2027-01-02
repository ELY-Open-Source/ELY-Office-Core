//! The part of a query lists the columns of its table too. Excel 16.0.20625 was asked what it keeps there.
use super::patch::attribute;
use super::*;

/// The part after the edit, and the fields of the columns that are new.
pub(super) struct Query {
    pub part: String,
    pub text: String,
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
    let left = if right == own.len() { 0 } else { left };
    for (key, count) in [("unboundColumnsLeft", left), ("unboundColumnsRight", right)] {
        let value = (count > 0).then(|| count.to_string());
        attribute(refresh, key, value, &mut edits);
    }
    Ok(Some(Query {
        text: edits.apply(doc.input_text())?,
        part,
        fields,
    }))
}
