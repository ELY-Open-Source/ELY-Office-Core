mod bindings;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{DefinedName, DiagnosticKind, Location, Model, Object, ObjectId};
use eoc_table::formula::{self, Target, from_open_formula, to_open_formula};
use roxmltree::Node;

use super::{OFFICE, TABLE, TEXT, append, append_attribute, convert, units};
use crate::odf::{self, CONTENT};
use crate::{
    DocumentApp, Error, Parts, Result,
    xml::{Edits, parse},
};

pub(super) const OF: &str = "urn:oasis:names:tc:opendocument:xmlns:of:1.2";
const GROUP: &str = "named-expressions";

pub(super) fn new_sheet(
    model: &Model,
    id: ObjectId,
    remaining: &mut usize,
    allow_errors: bool,
) -> Result<String> {
    let Object::Table(t) = model.object(id)? else {
        return Err(Error::Unrepresentable);
    };
    if t.rows() != super::ROWS || t.columns() != super::COLUMNS || model.object_style(id)?.is_some()
    {
        return Err(Error::Unrepresentable);
    }
    let title = &model.sheet(id).ok_or(Error::Unrepresentable)?.name;
    let mut text = format!(
        r#"<table:table xmlns:table="{TABLE}" xmlns:office="{OFFICE}" xmlns:text="{TEXT}" table:name=""#
    );
    append_attribute(&mut text, title)?;
    append(
        &mut text,
        &format!(
            r#""><table:table-column table:number-columns-repeated="{}"/>"#,
            t.columns()
        ),
    )?;
    convert::write_rows(&mut text, t, remaining, Some((model, id)), allow_errors)?;
    append(&mut text, "</table:table>")?;
    Ok(text)
}

fn definition(node: Node<'_, '_>) -> Result<String> {
    let attr = |key| {
        node.attribute((TABLE, key))
            .filter(|s| !s.is_empty())
            .ok_or(Error::InvalidXml)
    };
    if node.has_tag_name((TABLE, "named-range")) {
        let range = attr("cell-range-address")?;
        from_open_formula(&format!("[{range}]")).map_err(|_| Error::Unrepresentable)
    } else if node.has_tag_name((TABLE, "named-expression")) {
        let value = attr("expression")?;
        let expr = if value.contains(":=") && !value.starts_with('=') {
            super::constraints::expression(node, value).ok_or(Error::Unrepresentable)?
        } else {
            value
        };
        from_open_formula(expr).map_err(|_| Error::Unrepresentable)
    } else {
        Err(Error::Unrepresentable)
    }
}

pub(in crate::odf) fn read_names(
    model: &mut Model,
    parent: Node<'_, '_>,
    sheet: Option<ObjectId>,
) -> Result<()> {
    for group in parent.children().filter(|n| n.has_tag_name((TABLE, GROUP))) {
        for item in group.children().filter(Node::is_element) {
            let formula = match definition(item) {
                Ok(expr) => expr,
                Err(Error::Unrepresentable) => {
                    if sheet.is_some() {
                        model.report(
                            DiagnosticKind::UnsupportedObject,
                            Location::Source {
                                part: CONTENT.into(),
                                bytes: item.range(),
                                object: None,
                            },
                        )?;
                    }
                    model.report(
                        DiagnosticKind::UnsupportedObject,
                        Location::Source {
                            part: CONTENT.into(),
                            bytes: item.range(),
                            object: sheet,
                        },
                    )?;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let name = item.attribute((TABLE, "name")).ok_or(Error::InvalidXml)?;
            if name.trim().is_empty() || model.defined_name(sheet, name).is_some() {
                return Err(Error::InvalidXml);
            }
            if sheet.is_some_and(|id| model.sheet(id).is_none()) {
                return Err(Error::InvalidPackage);
            }
            model.set_defined_name(DefinedName {
                sheet,
                name: name.to_owned(),
                formula,
            })?;
        }
    }
    Ok(())
}

fn write_definition(
    name: &DefinedName,
    base: &str,
    original_base: Option<&str>,
    data: &mut String,
) -> Result<()> {
    let formula = to_open_formula(&name.formula).map_err(|_| Error::Unrepresentable)?;
    let address = format!("$'{}'.$A$1", base.replace('\'', "''"));
    let range = formula
        .strip_prefix("of:=[")
        .and_then(|v| v.strip_suffix(']'))
        .filter(|v| !v.contains(['[', ']']) && !v.eq_ignore_ascii_case("#REF!"));
    let (tag, key, value) = match range {
        Some(v) => ("named-range", "cell-range-address", v),
        None => ("named-expression", "expression", formula.as_str()),
    };
    append(
        data,
        &format!(r#"<table:{tag} xmlns:table="{TABLE}" xmlns:of="{OF}" table:name=""#),
    )?;
    append_attribute(data, &name.name)?;
    append(data, r#"" table:base-cell-address=""#)?;
    append_attribute(data, original_base.unwrap_or(&address))?;
    append(data, &format!(r#"" table:{key}=""#))?;
    append_attribute(data, value)?;
    append(data, r#""/>"#)
}

fn write_names(
    parent: Node<'_, '_>,
    names: &[&DefinedName],
    base: &str,
    edits: &mut Edits,
) -> Result<()> {
    let mut groups = parent.children().filter(|n| n.has_tag_name((TABLE, GROUP)));
    let list = groups.next();
    if groups.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    let mut pending = names
        .iter()
        .map(|&entry| (entry.name.to_uppercase(), entry))
        .collect::<BTreeMap<_, _>>();
    if let Some(group) = list {
        for item in group.children().filter(Node::is_element) {
            let key = item
                .attribute((TABLE, "name"))
                .ok_or(Error::Unrepresentable)?
                .to_uppercase();
            let old = definition(item)?;
            let Some(new) = pending.remove(&key) else {
                edits.replace(item.range(), String::new());
                continue;
            };
            if old == new.formula && item.attribute((TABLE, "name")) == Some(new.name.as_str()) {
                continue;
            }
            if item.attributes().any(|a| {
                a.namespace() != Some(TABLE)
                    || !matches!(
                        a.name(),
                        "name" | "base-cell-address" | "cell-range-address" | "expression"
                    )
            }) || item.children().next().is_some()
            {
                return Err(Error::Unrepresentable);
            }
            let mut node = String::new();
            write_definition(
                new,
                base,
                item.attribute((TABLE, "base-cell-address")),
                &mut node,
            )?;
            edits.replace(item.range(), node);
        }
    }
    if pending.is_empty() {
        return Ok(());
    }
    let mut dependencies = BTreeMap::<String, BTreeSet<String>>::new();
    let mut dependents = BTreeMap::<String, Vec<String>>::new();
    let mut ready = Vec::new();
    for (key, entry) in &pending {
        let expr = formula::parse(&entry.formula).map_err(|_| Error::Unrepresentable)?;
        let deps = dependencies.entry(key.clone()).or_default();
        for reference in expr.references() {
            if let Target::Name(name) = &reference.target
                && reference.workbook.is_none()
                && reference.sheet.is_none()
            {
                let target = name.to_uppercase();
                if pending.contains_key(&target) && deps.insert(target.clone()) {
                    dependents.entry(target).or_default().push(key.clone());
                }
            }
        }
        if deps.is_empty() {
            ready.push(key.clone());
        }
    }
    let mut data = String::new();
    while let Some(key) = ready.pop() {
        let entry = pending.remove(&key).ok_or(Error::InvalidXml)?;
        write_definition(entry, base, None, &mut data)?;
        for next in dependents.remove(&key).unwrap_or_default() {
            let deps = dependencies.get_mut(&next).ok_or(Error::InvalidXml)?;
            deps.remove(&key);
            if deps.is_empty() {
                ready.push(next);
            }
        }
    }
    if !pending.is_empty() {
        return Err(Error::Unrepresentable);
    }
    if let Some(group) = list {
        edits.append(group, data)?;
    } else {
        let group = format!(
            r#"<table:named-expressions xmlns:table="{TABLE}">{data}</table:named-expressions>"#
        );
        if parent.has_tag_name((TABLE, "table")) {
            edits.append(parent, group)?;
        } else {
            let at = units(parent, DocumentApp::Table)
                .last()
                .ok_or(Error::InvalidPackage)?
                .range()
                .end;
            edits.replace(at..at, group);
        }
    }
    Ok(())
}

pub(crate) fn hidden_database(model: &Model, item: &DefinedName) -> Result<bool> {
    use eoc_table::organize::{FILTER_DATABASE, filter_database};
    if !model.defined_name_hidden(item.sheet, &item.name) {
        return Ok(false);
    }
    if item.name.eq_ignore_ascii_case(FILTER_DATABASE)
        && let Some(id) = item.sheet
        && filter_database(model, id)
            .map_err(|_| Error::Unrepresentable)?
            .is_some()
    {
        return Ok(true);
    }
    Err(Error::Unrepresentable)
}

fn names(model: &Model, parts: &mut Parts) -> Result<()> {
    let doc = parse(parts.text(CONTENT)?)?;
    let body = odf::body(doc.root_element(), DocumentApp::Table)?;
    let mut by_scope = BTreeMap::<Option<ObjectId>, Vec<&DefinedName>>::new();
    for item in model.defined_names() {
        if hidden_database(model, item)? {
            continue;
        }
        by_scope.entry(item.sheet).or_default().push(item);
    }
    let mut edits = Edits::default();
    let mut first = None;
    for (node, &id) in units(body, DocumentApp::Table).zip(model.order()) {
        let title = node
            .attribute((TABLE, "name"))
            .ok_or(Error::InvalidPackage)?;
        first.get_or_insert(title);
        let local = by_scope.remove(&Some(id)).unwrap_or_default();
        write_names(node, &local, title, &mut edits)?;
    }
    let global = by_scope.remove(&None).unwrap_or_default();
    write_names(
        body,
        &global,
        first.ok_or(Error::InvalidPackage)?,
        &mut edits,
    )?;
    if !by_scope.is_empty() {
        return Err(Error::InvalidPackage);
    }
    let content = edits.apply(doc.input_text())?;
    parts.set(CONTENT, content)
}

pub(super) fn convert_names(model: &Model, out: &mut Parts) -> Result<()> {
    if model.workbook_links().next().is_some() {
        return Err(Error::Unrepresentable);
    }
    if model.defined_names().next().is_some() {
        names(model, out)?;
    }
    Ok(())
}
fn update_bases(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let tree = parse(out.text(CONTENT)?)?;
    let body = odf::body(tree.root_element(), DocumentApp::Table)?;
    let mut edits = Edits::default();
    for node in body.descendants().filter(|n| {
        n.has_tag_name((TABLE, "named-expression")) || n.has_tag_name((TABLE, "named-range"))
    }) {
        let Some(attr) = node.attribute_node((TABLE, "base-cell-address")) else {
            continue;
        };
        let Some((prefix, cell)) = attr.value().rsplit_once('.') else {
            return Err(Error::Unrepresentable);
        };
        if prefix.is_empty() {
            continue;
        }
        let prefix = prefix.strip_prefix('$').unwrap_or(prefix);
        let name =
            if let Some(quoted) = prefix.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
                quoted.replace("''", "'")
            } else {
                prefix.to_owned()
            };
        let Some(id) = before.sheet_by_name(&name) else {
            continue;
        };
        if after.sheet(id).is_none() && bindings::needs_base(node)? {
            return Err(Error::Unrepresentable);
        }
        let sheet = after
            .sheet(id)
            .or_else(|| after.order().first().and_then(|&id| after.sheet(id)))
            .ok_or(Error::Unrepresentable)?;
        if name != sheet.name {
            let mut replacement = String::new();
            append_attribute(
                &mut replacement,
                &format!("$'{}'.{cell}", sheet.name.replace('\'', "''")),
            )?;
            edits.replace(attr.range_value(), replacement);
        }
    }
    let text = edits.apply(tree.input_text())?;
    out.set(CONTENT, text)
}

pub(in crate::odf) fn finish(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    if !before.workbook_links().eq(after.workbook_links()) {
        return Err(Error::Unrepresentable);
    }
    let changed = before.order().iter().any(|&id| {
        before
            .sheet(id)
            .is_some_and(|old| after.sheet(id).is_none_or(|n| n.name != old.name))
    });
    if changed || after.order().iter().any(|&id| before.sheet(id).is_none()) {
        bindings::check(before, after, out)?;
    }
    if after
        .defined_names()
        .any(|n| after.defined_name_hidden(n.sheet, &n.name))
    {
        return Err(Error::Unrepresentable);
    }
    if !before.defined_names().eq(after.defined_names()) {
        names(after, out)?;
    }
    if changed {
        update_bases(before, after, out)?;
    }
    Ok(())
}
