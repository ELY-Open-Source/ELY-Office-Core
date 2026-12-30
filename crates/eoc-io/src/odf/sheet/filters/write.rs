use super::*;
use crate::odf::sheet::{ROW_GROUPS, ROW_REPEAT, ROWS, axis, extent};
use crate::odf::{CONTENT, body, units};
use crate::xml::{Edits, parse};
use crate::{DocumentApp, MAX_EXPANDED_BYTES, Parts};
use eoc_model::SheetProtection;
use std::collections::BTreeSet;

fn auto(sheet: &Table) -> Result<Option<&AutoFilter>> {
    if !sheet.structured_tables().is_empty() || sheet.filters().iter().any(|f| f.table_id.is_some())
    {
        return Err(Error::Unrepresentable);
    }
    Ok(sheet.filters().first())
}

fn name(model: &Model, id: ObjectId) -> Result<&str> {
    Ok(&model.sheet(id).ok_or(Error::Unrepresentable)?.name)
}

fn orphaned(model: &Model, id: ObjectId) -> Result<impl Iterator<Item = Range<u32>> + '_> {
    let sheet = table(model, id)?;
    Ok(sheet
        .grid()
        .filter(|_| sheet.filters().is_empty())
        .into_iter()
        .flat_map(|g| g.rows.filtered()))
}

fn reference(sheet: &str, filter: &AutoFilter) -> Result<String> {
    let first = crate::sheet::reference(filter.rows.start, filter.columns.start);
    let last = crate::sheet::reference(filter.rows.end - 1, filter.columns.end - 1);
    let mut out = String::new();
    append_attribute(
        &mut out,
        &format!("$'{}'.{first}:.{last}", sheet.replace('\'', "''")),
    )?;
    Ok(out)
}

fn generated(
    sheet: &str,
    filter: &AutoFilter,
    names: &mut BTreeSet<String>,
    index: &mut usize,
) -> Result<String> {
    let address = reference(sheet, filter)?;
    let mut xml = format!(
        r#"<table:database-range xmlns:table="{TABLE}" table:target-range-address="{address}" table:display-filter-buttons="true""#
    );
    // §19.677.8 allows just one unnamed database range in the document.
    if !names.insert(String::new()) {
        loop {
            *index += 1;
            let title = format!("_FilterDatabase_{index}");
            if names.insert(title.to_uppercase()) {
                append(&mut xml, &format!(r#" table:name="{title}""#))?;
                break;
            }
        }
    }
    append(&mut xml, ">")?;
    append(&mut xml, &conditions::filter(&filter.criteria)?)?;
    append(&mut xml, "</table:database-range>")?;
    Ok(xml)
}

fn simple(item: &Binding<'_, '_>, named: bool) -> bool {
    item.node.attributes().all(|a| {
        a.namespace() == Some(TABLE)
            && (matches!(
                a.name(),
                ADDRESS | BUTTONS | "contains-header" | "orientation"
            ) || named && a.name() == "name")
    }) && item.node.children().all(|n| {
        Some(n) == item.filter || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
    })
}

fn movable(
    group: Node<'_, '_>,
    before: &Model,
    sources: &BTreeMap<ObjectId, Vec<Binding<'_, '_>>>,
) -> Result<()> {
    if !simple_group(group) || sources.len() != children(group, RANGE).count() {
        return Err(Error::Unrepresentable);
    }
    let mut remaining = MAX_EXPANDED_BYTES;
    for (&id, all) in sources {
        let [item] = all.as_slice() else {
            return Err(Error::Unrepresentable);
        };
        let old = auto(table(before, id)?)?.ok_or(Error::Unrepresentable)?;
        if !item.active()
            || !simple(item, true)
            || item.decode(old.excluded.clone(), &mut remaining)? != *old
        {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(())
}

fn clear(item: &Binding<'_, '_>, edits: &mut Edits) {
    if let Some(node) = item.filter {
        edits.replace(node.range(), String::new());
    }
    if let Some(a) = item.node.attribute_node((TABLE, BUTTONS)) {
        edits.replace(a.range_value(), "false".into());
    }
}

fn update(
    item: &Binding<'_, '_>,
    title: &str,
    old: &AutoFilter,
    new: &AutoFilter,
    rename: bool,
    edits: &mut Edits,
) -> Result<()> {
    if rename || old.rows != new.rows || old.columns != new.columns {
        if item
            .node
            .children()
            .any(|n| n.is_element() && Some(n) != item.filter)
        {
            return Err(Error::Unrepresentable);
        }
        let a = item
            .node
            .attribute_node((TABLE, ADDRESS))
            .ok_or(Error::InvalidXml)?;
        edits.replace(a.range_value(), reference(title, new)?);
    }
    if old.criteria != new.criteria {
        let xml = conditions::filter(&new.criteria)?;
        if let Some(node) = item.filter {
            edits.replace(node.range(), xml);
        } else if !xml.is_empty() {
            if let Some(sort) = child(item.node, "sort")? {
                let at = sort.range().start;
                edits.replace(at..at, xml);
            } else {
                edits.append(item.node, xml)?;
            }
        }
    }
    Ok(())
}

fn save(before: Option<&Model>, after: &Model, out: &mut Parts) -> Result<()> {
    let mut present = false;
    for &id in after.order() {
        let sheet = table(after, id)?;
        if auto(sheet)?.is_some() {
            name(after, id)?;
            present = true;
        }
        let mut unbound = orphaned(after, id)?;
        if let Some(old) = before.filter(|m| matches!(m.object(id), Ok(Object::Table(_)))) {
            if !unbound.eq(orphaned(old, id)?) {
                return Err(Error::Unrepresentable);
            }
        } else if unbound.next().is_some() {
            return Err(Error::Unrepresentable);
        }
    }
    let structural =
        before.filter(|m| m.order() != after.order() || crate::sheet::metadata_changed(m, after));
    if !present
        && structural.is_none()
        && before.is_none_or(|m| {
            m.order()
                .iter()
                .all(|&id| matches!(m.object(id),Ok(Object::Table(t)) if t.filters().is_empty()))
        })
    {
        return Ok(());
    }
    let doc = parse(out.text(CONTENT)?)?;
    let body = body(doc.root_element(), DocumentApp::Table)?;
    let group = child(body, RANGES)?;
    let sources = bindings(body, before.unwrap_or(after))?;
    if let Some(original) = structural
        && let Some(group) = group
    {
        movable(group, original, &sources)?;
    }
    let mut names = BTreeSet::new();
    if let Some(parent) = group {
        for node in children(parent, RANGE) {
            names.insert(
                node.attribute((TABLE, "name"))
                    .unwrap_or_default()
                    .to_uppercase(),
            );
        }
    }
    let mut edits = Edits::default();
    let mut added = String::new();
    let mut removed = Vec::new();
    let mut index = 1usize;
    let mut verified = BTreeSet::new();
    let ids = before
        .into_iter()
        .flat_map(Model::order)
        .chain(after.order())
        .copied()
        .collect::<BTreeSet<_>>();
    for id in ids {
        let previous = before.filter(|m| m.sheet(id).is_some());
        let old = previous.map(|m| auto(table(m, id)?)).transpose()?.flatten();
        let current = after.sheet(id);
        let new = current
            .map(|_| auto(table(after, id)?))
            .transpose()?
            .flatten();
        let moved = previous
            .zip(current)
            .is_some_and(|(m, s)| m.sheet(id).is_some_and(|p| p.name != s.name));
        if new.is_some() {
            verified.insert(id);
        }
        if old == new && (!moved || old.is_none()) {
            continue;
        }
        if previous
            .and_then(|m| m.sheet(id))
            .is_some_and(|s| s.protection != SheetProtection::None)
        {
            return Err(Error::Unrepresentable);
        }
        if current.is_some() {
            verified.insert(id);
        }
        let entries = sources.get(&id).map_or(&[][..], Vec::as_slice);
        let mut active = entries.iter().filter(|r| r.active());
        let source = active.next();
        if active.next().is_some() {
            return Err(Error::Unrepresentable);
        }
        match (old, new, source) {
            (None, Some(next), None) => {
                append(
                    &mut added,
                    &generated(name(after, id)?, next, &mut names, &mut index)?,
                )?;
            }
            (Some(prev), Some(next), Some(item)) => {
                update(item, name(after, id)?, prev, next, moved, &mut edits)?;
            }
            (Some(_), None, Some(item)) => {
                if simple(item, false) {
                    removed.push(item.node.range());
                } else if current.is_some() {
                    clear(item, &mut edits);
                } else {
                    return Err(Error::Unrepresentable);
                }
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    if added.is_empty()
        && let Some(group) = group
        && simple_group(group)
        && removed.len() == children(group, RANGE).count()
    {
        edits.replace(group.range(), String::new());
    } else {
        for range in removed {
            edits.replace(range, String::new());
        }
    }
    if !added.is_empty() {
        if let Some(group) = group {
            edits.append(group, added)?;
        } else {
            let xml = format!(
                r#"<table:database-ranges xmlns:table="{TABLE}">{added}</table:database-ranges>"#
            );
            if let Some(next) = body.children().find(|n| {
                n.tag_name().namespace() == Some(TABLE)
                    && matches!(
                        n.tag_name().name(),
                        "data-pilot-tables" | "consolidation" | "dde-links"
                    )
            }) {
                let at = next.range().start;
                edits.replace(at..at, xml);
            } else {
                edits.append(body, xml)?;
            }
        }
    }
    let source = edits.apply(doc.input_text())?;
    verify(after, &source, &verified)?;
    out.set(CONTENT, source)
}

fn excluded(sheet: Node<'_, '_>) -> Result<Vec<Range<u32>>> {
    let mut spans = Vec::<Range<u32>>::new();
    let mut next = 0;
    for row in axis(sheet, "table-row", ROW_GROUPS) {
        let span = extent(row, ROW_REPEAT, &mut next, ROWS)?;
        if row.attribute((TABLE, "visibility")) != Some("filter") {
            continue;
        }
        if let Some(last) = spans.last_mut()
            && last.end == span.start
        {
            last.end = span.end;
        } else {
            spans.push(span);
        }
    }
    Ok(spans)
}

fn verify(model: &Model, xml: &str, changed: &BTreeSet<ObjectId>) -> Result<()> {
    let doc = parse(xml)?;
    let body = body(doc.root_element(), DocumentApp::Table)?;
    let sources = bindings(body, model)?;
    let mut remaining = MAX_EXPANDED_BYTES;
    let mut seen = 0;
    for (&id, sheet) in model.order().iter().zip(units(body, DocumentApp::Table)) {
        if !changed.contains(&id) {
            continue;
        }
        seen += 1;
        let expected = auto(table(model, id)?)?;
        let rows = excluded(sheet)?;
        let mut entries = sources
            .get(&id)
            .into_iter()
            .flatten()
            .filter(|r| r.active());
        match (expected, entries.next()) {
            (Some(f), Some(item)) => {
                if entries.next().is_some() || item.decode(rows, &mut remaining)? != *f {
                    return Err(Error::Unrepresentable);
                }
            }
            (None, None) if rows.is_empty() => {}
            _ => return Err(Error::Unrepresentable),
        }
    }
    if seen != changed.len() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

pub(in crate::odf) fn write(before: &Model, after: &Model, out: &mut Parts) -> Result<()> {
    save(Some(before), after, out)
}

pub(in crate::odf) fn convert(model: &Model, out: &mut Parts) -> Result<()> {
    save(None, model, out)
}
