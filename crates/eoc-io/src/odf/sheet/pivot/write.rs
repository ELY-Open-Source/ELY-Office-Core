use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellAddress, Model, Object, PivotTable};
use roxmltree::Node;

use super::{Book, LIST, PILOT, TABLE, anchor, attr, encode, one};
use crate::odf::{self, CONTENT, sheet::append};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, Error, MAX_EXPANDED_BYTES, Parts, Result};

fn reports(model: &Model) -> BTreeMap<CellAddress, &PivotTable> {
    let mut items = BTreeMap::new();
    for &id in model.order() {
        if let Ok(Object::Table(sheet)) = model.object(id) {
            items.extend(sheet.pivots().iter().map(|p| (p.layout.anchor, p)));
        }
    }
    items
}

fn install(
    body: Node<'_, '_>,
    group: Option<Node<'_, '_>>,
    edits: &mut Edits,
    additions: String,
) -> Result<()> {
    if additions.is_empty() {
        return Ok(());
    }
    if let Some(group) = group {
        return edits.append(group, additions);
    }
    let block = format!(
        r#"<table:data-pilot-tables xmlns:table="{TABLE}">{additions}</table:data-pilot-tables>"#
    );
    if let Some(next) = body
        .children()
        .find(|n| n.has_tag_name((TABLE, "consolidation")) || n.has_tag_name((TABLE, "dde-links")))
    {
        let pos = next.range().start;
        edits.replace(pos..pos, block);
    } else {
        edits.append(body, block)?;
    }
    Ok(())
}

fn check(
    book: &Book<'_>,
    pilot: &PivotTable,
    previous: Option<Node<'_, '_>>,
    budget: &mut usize,
) -> Result<String> {
    let xml = encode::entry(book, pilot, previous, budget)?;
    let doc = parse(&xml)?;
    let node = doc.root_element();
    let range = book.range(attr(node, "target-range-address")?)?;
    let reopened = book.read(node, range, budget)?;
    if reopened.output != pilot.output
        || reopened.layout != pilot.layout
        || reopened.cache.fields() != pilot.cache.fields()
    {
        return Err(Error::Unrepresentable);
    }
    Ok(xml)
}

fn patch(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    let mut original = reports(before);
    let mut target = reports(after);
    if original == target {
        return Ok(());
    }
    let content = out.text(CONTENT)?;
    let doc = parse(content)?;
    let body = odf::body(doc.root_element(), DocumentApp::Table)?;
    let prior = Book::new(before, body)?;
    let book = Book::new(after, body)?;
    let list = one(body, LIST)?;
    let mut edits = Edits::default();
    let mut names = BTreeSet::new();
    let mut budget = MAX_EXPANDED_BYTES;
    if let Some(group) = list {
        for node in group.children().filter(|n| n.has_tag_name((TABLE, PILOT))) {
            let area = prior.range(attr(node, "target-range-address")?)?;
            let id = anchor(area);
            let Some(old) = original.remove(&id) else {
                if target.contains_key(&id) || !names.insert(attr(node, "name")?.to_lowercase()) {
                    return Err(Error::Unrepresentable);
                }
                continue;
            };
            if area != old.output || attr(node, "name")? != old.layout.name {
                return Err(Error::Unrepresentable);
            }
            let Some(next) = target.remove(&id) else {
                edits.replace(node.range(), String::new());
                continue;
            };
            if !names.insert(next.layout.name.to_lowercase()) {
                return Err(Error::Unrepresentable);
            }
            if next != old {
                if node.has_attribute((TABLE, "buttons")) && old.layout != next.layout {
                    return Err(Error::Unrepresentable);
                }
                edits.replace(node.range(), check(&book, next, Some(node), &mut budget)?);
            }
        }
    }
    if !original.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut additions = String::new();
    for &id in after.order() {
        let Object::Table(sheet) = after.object(id)? else {
            continue;
        };
        for pivot in sheet.pivots() {
            if target.remove(&pivot.layout.anchor).is_some() {
                if !names.insert(pivot.layout.name.to_lowercase()) {
                    return Err(Error::Unrepresentable);
                }
                append(&mut additions, &check(&book, pivot, None, &mut budget)?)?;
            }
        }
    }
    if !target.is_empty() {
        return Err(Error::Unrepresentable);
    }
    install(body, list, &mut edits, additions)?;
    let result = edits.apply(content)?;
    parse(&result)?;
    out.set(CONTENT, result)
}

pub(in crate::odf) fn write(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    match patch(before, after, out) {
        Err(Error::Unsupported | Error::Incomplete | Error::InvalidRange) => {
            Err(Error::Unrepresentable)
        }
        other => other,
    }
}

pub(in crate::odf) fn convert(model: &Model, out: &mut Parts) -> Result<()> {
    write(&Model::default(), model, out)
}
