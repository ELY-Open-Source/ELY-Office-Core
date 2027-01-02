use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellKind, Model, SheetVisibility, Tab as Place, Table, valid_sheet_name};
use roxmltree::Node;

use super::copies::Copier;
use super::{Tabs, WORKSHEET, child, children, number, order, root, strings, update};
use crate::opc::{self, Opc, relationship};
use crate::xml::blocks::{Blocks, List, in_frame};
use crate::xml::{Edits, escape, parse};
use crate::{Error, Parts, Result};

pub(super) fn structure_locked(main: Node<'_, '_>) -> Result<bool> {
    let Some(node) = child(main, "workbookProtection")? else {
        return Ok(false);
    };
    Ok(super::constraints::flag(node, "lockStructure")?.unwrap_or(false))
}

pub(crate) fn formula_matches(source: &str, body: Option<&str>) -> bool {
    let Some(text) = body else { return false };
    source.strip_prefix('=') == Some(text)
        || eoc_table::formula::to_excel_formula(source)
            .is_ok_and(|stored| stored.strip_prefix('=') == Some(text))
}

pub(crate) fn check_formulas(book: &Opc<'_>, path: &str, table: &Table) -> Result<()> {
    let body = Blocks::split(book.xml(path)?, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, book.class.sheet(), "worksheet")?;
    let mut expected = table.indexed_cells(CellKind::Formula);
    body.visit(path, sheet, |sheet, first, _| {
        let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
        let mut next = first;
        for row in super::rows_from(data, first) {
            let (r, row) = row?;
            next = r + 1;
            for cell in super::cells(row, r) {
                let (c, cell) = cell?;
                if let Some(f) = super::own_formula(cell)? {
                    let source = table.formula(r, c).ok_or(Error::Unrepresentable)?;
                    if expected.next() != Some((r, c))
                        || !(formula_matches(source, f.text())
                            || super::group_write::matches_group(table, r, c, f))
                        || f.children().any(|n| !n.is_text())
                    {
                        return Err(Error::Unrepresentable);
                    }
                }
            }
        }
        Ok(next)
    })?;
    if expected.next().is_some() {
        return Err(Error::Unrepresentable);
    }
    Ok(())
}

/// The name by which macros know a sheet must be unique, and a copy gets none.
pub(super) fn clear_code_name(source: String, ns: &str) -> Result<String> {
    if !source.contains("codeName") {
        return Ok(source);
    }
    in_frame(source, |source| {
        let doc = parse(&source)?;
        let mut edits = Edits::default();
        if let Some(properties) = child(root(&doc, ns, "worksheet")?, "sheetPr")?
            && let Some(attr) = properties.attribute_node("codeName")
        {
            edits.replace(attr.range(), String::new());
        }
        edits.apply(&source)
    })
}

pub(super) fn clear_selection(source: String, ns: &str) -> Result<String> {
    in_frame(source, |source| clear_views(source, ns))
}

fn clear_views(source: String, ns: &str) -> Result<String> {
    let doc = parse(&source)?;
    let mut edits = Edits::default();
    let mut changed = false;
    if let Some(views) = child(root(&doc, ns, "worksheet")?, "sheetViews")? {
        for view in children(views, "sheetView") {
            if let Some(attr) = view.attribute_node("tabSelected") {
                edits.replace(attr.range_value(), "0".into());
                changed = true;
            }
        }
    }
    if changed {
        edits.apply(&source)
    } else {
        Ok(source)
    }
}

pub(crate) struct Tab {
    pub source: Option<usize>,
    pub name: String,
    pub visibility: SheetVisibility,
}

pub(crate) fn state(visibility: SheetVisibility) -> &'static str {
    match visibility {
        SheetVisibility::Visible => "visible",
        SheetVisibility::Hidden => "hidden",
        SheetVisibility::VeryHidden => "veryHidden",
    }
}

pub(crate) fn plan(before: &Model, after: &Model) -> Result<Vec<Tab>> {
    if after.order().len() > 65_534 {
        return Err(Error::Limit);
    }
    let tabs = sequence(before, after, 31)?;
    let shown = |visibility| visibility == SheetVisibility::Visible;
    if !(tabs.iter().any(|tab| shown(tab.visibility))
        || after.other_tabs().iter().any(|tab| shown(tab.visibility)))
        || tabs.iter().any(|tab| !valid_sheet_name(&tab.name))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(tabs)
}

pub(crate) fn sequence(before: &Model, after: &Model, limit: usize) -> Result<Vec<Tab>> {
    let mut original = BTreeMap::new();
    let mut reserved = BTreeSet::new();
    for tab in after.other_tabs() {
        reserved.insert(tab.name.to_uppercase());
    }
    for (index, &id) in before.order().iter().enumerate() {
        let tab = before.sheet(id).ok_or(Error::Unrepresentable)?;
        original.insert(id, index);
        reserved.insert(tab.name.to_uppercase());
    }
    let mut tabs = Vec::with_capacity(after.order().len());
    for &id in after.order() {
        let tab = after.sheet(id).ok_or(Error::Unrepresentable)?;
        let root = after.copy_source(id).unwrap_or(id);
        let source = original.get(&id).or_else(|| original.get(&root)).copied();
        let auto =
            !after.sheet_name_assigned(id) && !original.contains_key(&id) && source.is_some();
        let name = if auto {
            String::new()
        } else {
            reserved.insert(tab.name.to_uppercase());
            tab.name.clone()
        };
        tabs.push(Tab {
            source,
            name,
            visibility: tab.visibility,
        });
    }
    let mut remaining = crate::MAX_EXPANDED_BYTES;
    let mut names = BTreeSet::new();
    for tab in &mut tabs {
        if tab.name.is_empty() {
            let index = tab.source.ok_or(Error::Unrepresentable)?;
            let source = before
                .sheet(before.order()[index])
                .ok_or(Error::Unrepresentable)?;
            tab.name = order::copy_name(&source.name, &mut reserved, limit)?;
        }
        remaining = remaining.checked_sub(tab.name.len()).ok_or(Error::Limit)?;
        if !names.insert(tab.name.to_uppercase()) {
            return Err(Error::Unrepresentable);
        }
    }
    Ok(tabs)
}

fn same(a: &Place<'_>, b: &Place<'_>) -> bool {
    match (a, b) {
        (Place::Sheet(a), Place::Sheet(b)) => a == b,
        (Place::Other(a), Place::Other(b)) => a.part == b.part,
        _ => false,
    }
}

/// The selected and the first tab follow their tabs. All other settings of the views stay.
fn views(main: Node<'_, '_>, before: &Model, after: &Model, edits: &mut Edits) -> Result<()> {
    let old_tabs = before.tabs().collect::<Vec<_>>();
    let visible = after
        .tabs()
        .enumerate()
        .filter(|(_, tab)| {
            let visibility = match tab {
                Place::Sheet(id) => after.sheet(*id).map(|sheet| sheet.visibility),
                Place::Other(tab) => Some(tab.visibility),
            };
            visibility == Some(SheetVisibility::Visible)
        })
        .collect::<Vec<_>>();
    let &(first, _) = visible.first().ok_or(Error::Unrepresentable)?;
    let ns = main.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let list = child(main, "bookViews")?;
    let mut found = false;
    for view in list
        .into_iter()
        .flat_map(|list| children(list, "workbookView"))
    {
        found = true;
        for key in ["activeTab", "firstSheet"] {
            let attr = view.attribute_node(key);
            let old = attr.map(|a| number(a.value())).transpose()?.unwrap_or(0) as usize;
            let target = old_tabs
                .get(old)
                .and_then(|tab| visible.iter().find(|(_, new)| same(tab, new)))
                .map_or(first, |&(at, _)| at);
            if target == old {
                continue;
            }
            if let Some(attr) = attr {
                edits.replace(attr.range_value(), target.to_string());
            } else {
                update::insert_attr(edits, view, format!(r#" {key}="{target}""#))?;
            }
        }
    }
    if first != 0 && !found {
        let view =
            format!(r#"<workbookView xmlns="{ns}" activeTab="{first}" firstSheet="{first}"/>"#);
        if let Some(list) = list {
            edits.append(list, view)?;
        } else {
            let at = child(main, "sheets")?
                .ok_or(Error::InvalidXml)?
                .range()
                .start;
            edits.replace(
                at..at,
                format!(r#"<bookViews xmlns="{ns}">{view}</bookViews>"#),
            );
        }
    }
    Ok(())
}

/// Takes the caches out of the workbook whose reports all stood on removed sheets. Gives the links to them.
fn unused_caches(
    book: &Opc<'_>,
    main: Node<'_, '_>,
    removed: &BTreeSet<&str>,
    spared: &BTreeSet<String>,
    edits: &mut Edits,
) -> Result<BTreeMap<String, String>> {
    const KIND: &str = "pivotCacheDefinition";
    let gone = orphans(book, removed)?;
    let mut users = BTreeMap::<String, Vec<&str>>::new();
    let mut owned = BTreeMap::new();
    for (from, links) in &book.links {
        for (id, link) in links
            .iter()
            .filter(|(_, link)| link.matches(book.class, KIND))
        {
            let part = link.internal(from, book.parts)?;
            if from == book.main {
                owned.insert(id.clone(), part);
            } else {
                users.entry(part).or_default().push(from);
            }
        }
    }
    owned.retain(|_, part| {
        let users = users.get(part);
        !spared.contains(part)
            && users.is_some_and(|users| users.iter().all(|&user| gone.contains(user)))
    });
    let Some(list) = child(main, "pivotCaches")?.filter(|_| !owned.is_empty()) else {
        return Ok(owned);
    };
    let caches: Vec<_> = children(list, "pivotCache").collect();
    let (left, lost): (Vec<_>, Vec<_>) = caches.into_iter().partition(|node| {
        let id = node.attribute((book.class.rel(), "id"));
        id.is_none_or(|id| !owned.contains_key(id))
    });
    if left.is_empty() {
        edits.replace(list.range(), String::new());
    } else {
        for node in lost {
            edits.replace(node.range(), String::new());
        }
    }
    Ok(owned)
}

/// Parts that were reached only through removed sheets, whose content must not stay in the file.
fn orphans(book: &Opc<'_>, removed: &BTreeSet<&str>) -> Result<BTreeSet<String>> {
    let reach = |start: Vec<String>, skip: &BTreeSet<&str>| -> Result<BTreeSet<String>> {
        let mut seen = BTreeSet::new();
        let mut pending = start;
        while let Some(from) = pending.pop() {
            for link in book.links.get(&from).into_iter().flat_map(|l| l.values()) {
                if link.external {
                    continue;
                }
                let Ok(to) = link.internal(&from, book.parts) else {
                    continue;
                };
                if !skip.contains(to.as_str()) && seen.insert(to.clone()) {
                    pending.push(to);
                }
            }
        }
        Ok(seen)
    };
    let kept = reach(vec![String::new()], removed)?;
    let gone = reach(
        removed.iter().map(|&path| path.to_owned()).collect(),
        &BTreeSet::new(),
    )?;
    Ok(gone.difference(&kept).cloned().collect())
}

fn tab_xml(
    book: &Opc<'_>,
    source: Option<Node<'_, '_>>,
    tab: &Tab,
    fresh: Option<(u32, String)>,
) -> Result<String> {
    let state = state(tab.visibility);
    let Some(sheet) = source else {
        let (number, link) = fresh.ok_or(Error::InvalidPackage)?;
        return Ok(format!(
            r#"<sheet xmlns="{}" xmlns:r="{}" name="{}" sheetId="{number}" state="{state}" r:id="{link}"/>"#,
            book.class.sheet(),
            book.class.rel(),
            strings::encode(&tab.name)?
        ));
    };
    let mut changes = Edits::default();
    let old = sheet.attribute_node("name").ok_or(Error::InvalidXml)?;
    if strings::decode(old.value())? != tab.name {
        changes.replace(old.range_value(), strings::encode(&tab.name)?);
    }
    if let Some(attr) = sheet.attribute_node("state") {
        if attr.value() != state {
            changes.replace(attr.range_value(), state.to_owned());
        }
    } else if tab.visibility != SheetVisibility::Visible {
        update::insert_attr(&mut changes, sheet, format!(r#" state="{state}""#))?;
    }
    if let Some((number, link)) = fresh {
        changes.replace(
            sheet
                .attribute_node("sheetId")
                .ok_or(Error::InvalidXml)?
                .range_value(),
            number.to_string(),
        );
        changes.replace(
            sheet
                .attribute_node((book.class.rel(), "id"))
                .ok_or(Error::InvalidXml)?
                .range_value(),
            link,
        );
    }
    changes.apply_node(sheet)
}

fn rel_id<'a>(node: Node<'a, '_>, book: &Opc<'_>) -> Result<&'a str> {
    node.attribute((book.class.rel(), "id"))
        .ok_or(Error::InvalidXml)
}

pub(super) fn rewrite(
    book: &Opc<'_>,
    main: Node<'_, '_>,
    paths: &[String],
    before: &Model,
    after: &Model,
    out: &mut Parts,
    counts_changed: &mut bool,
) -> Result<Vec<(usize, String)>> {
    if structure_locked(main)? {
        return Err(Error::Unrepresentable);
    }
    let tabs = plan(before, after)?;
    let mut edits = Edits::default();
    views(main, before, after, &mut edits)?;
    let list = child(main, "sheets")?.ok_or(Error::InvalidXml)?;
    let every = Tabs::read(book, main)?;
    let sheets: Vec<_> = every.worksheets().collect();
    let entries: Vec<_> = every.all.iter().map(|(node, ..)| *node).collect();
    if sheets.len() != before.order().len()
        || sheets.len() != paths.len()
        || entries.len() != before.tabs().count()
        || list.parent() != Some(main)
        || entries.iter().any(|entry| entry.parent() != Some(list))
        || list.children().filter(Node::is_element).count() != entries.len()
    {
        return Err(Error::Unrepresentable);
    }
    let existing: BTreeSet<_> = after.order().iter().copied().collect();
    let input = out.clone();
    let rel_path = relationship::path(book.main);
    let links = parse(input.text(&rel_path)?)?;
    let types = parse(input.text(opc::TYPES)?)?;
    let mut rel_edits = Edits::default();
    let mut type_edits = Edits::default();
    let mut relations = BTreeMap::new();
    for link in links
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
    {
        relations.insert(link.attribute("Id").ok_or(Error::InvalidPackage)?, link);
    }
    let mut used_links: BTreeSet<_> = relations.keys().map(|&id| id.to_owned()).collect();
    let mut ids = BTreeSet::new();
    for entry in &entries {
        ids.insert(number(
            entry.attribute("sheetId").ok_or(Error::InvalidXml)?,
        )?);
    }
    let mut removed = BTreeSet::new();
    let mut shared = Vec::new();
    for (index, &sheet) in sheets.iter().enumerate() {
        let id = before.order()[index];
        let path = &paths[index];
        let text = book.xml(path)?;
        let has_strings = text.contains(r#"t="s""#) || text.contains("t='s'");
        shared.push(has_strings);
        if existing.contains(&id) {
            continue;
        }
        removed.insert(path.as_str());
        let rel = relations
            .get(rel_id(sheet, book)?)
            .ok_or(Error::InvalidPackage)?;
        rel_edits.replace(rel.range(), String::new());
        *counts_changed |= has_strings;
    }
    if !removed.is_empty() {
        // Slicers and timelines without a report still read their items there.
        let spared = super::slicers::spared(book, before, after)?
            .into_values()
            .collect();
        let caches = unused_caches(book, main, &removed, &spared, &mut edits)?;
        for id in caches.keys() {
            let rel = relations.get(id.as_str()).ok_or(Error::InvalidPackage)?;
            rel_edits.replace(rel.range(), String::new());
        }
        let mut starts = removed.clone();
        starts.extend(caches.values().map(String::as_str));
        let mut gone = orphans(book, &starts)?;
        gone.extend(starts.iter().map(|&path| path.to_owned()));
        for path in &gone {
            let declaration = opc::declaration(types.root_element(), path)?;
            if declaration.has_tag_name((opc::NS, "Override")) {
                type_edits.replace(declaration.range(), String::new());
            }
            out.remove(path)?;
            let rels = relationship::path(path);
            if out.contains(&rels) {
                out.remove(&rels)?;
            }
        }
    }
    let mut files: BTreeSet<_> = input.names().map(str::to_ascii_lowercase).collect();
    let mut new_links = String::new();
    let mut new_types = String::new();
    let mut destinations = Vec::new();
    let mut numbers = (1..=65_534u32).filter(|n| !ids.contains(n));
    let mut link_number = 0u32;
    let mut file_number = 0u32;
    let mut rewritten = BTreeMap::new();
    for (tab, &id) in tabs.iter().zip(after.order()) {
        let index = tab.source.unwrap_or(usize::MAX);
        let sheet = tab.source.map(|i| sheets[i]);
        let path = tab
            .source
            .or((!paths.is_empty()).then_some(0))
            .map_or("xl/worksheets/", |i| &paths[i]);
        if before.order().get(index) == Some(&id) {
            destinations.push((index, path.to_owned()));
            rewritten.insert(id, tab_xml(book, sheet, tab, None)?);
            continue;
        }
        *counts_changed |= tab.source.is_some_and(|i| shared[i]);
        let number = numbers.next().ok_or(Error::Limit)?;
        let link = loop {
            link_number = link_number.checked_add(1).ok_or(Error::Limit)?;
            let candidate = format!("rId{link_number}");
            if used_links.insert(candidate.clone()) {
                break candidate;
            }
        };
        let dir = path.rfind('/').map_or("", |n| &path[..=n]);
        let file = loop {
            file_number = file_number.checked_add(1).ok_or(Error::Limit)?;
            let candidate = format!("{dir}sheet{file_number}.xml");
            if files.insert(candidate.to_ascii_lowercase()) {
                break candidate;
            }
        };
        new_links.push_str(&format!(
            r#"<Relationship xmlns="{}" Id="{link}" Type="{}/worksheet" Target="/{}"/>"#,
            relationship::NS,
            book.class.rel(),
            escape(&file)?
        ));
        new_types.push_str(&opc::override_xml(&file, WORKSHEET)?);
        if tab.source.is_some() {
            let mut copier = Copier {
                book,
                out,
                types: types.root_element(),
                files: &mut files,
                declared: &mut new_types,
                messages: BTreeMap::new(),
            };
            copier.sheet(path, &file)?;
        }
        destinations.push((index, file));
        rewritten.insert(id, tab_xml(book, sheet, tab, Some((number, link)))?);
    }
    let text = main.document().input_text();
    let replacements = after.tabs().map(|tab| match tab {
        Place::Sheet(id) => rewritten.remove(&id).ok_or(Error::Unrepresentable),
        Place::Other(tab) => every
            .all
            .iter()
            .find(|(.., path)| *path == tab.part)
            .map(|(node, ..)| text[node.range()].to_owned())
            .ok_or(Error::Unrepresentable),
    });
    order::rewrite(&entries, replacements, &mut edits)?;
    out.set(book.main, edits.apply(text)?)?;
    if !new_links.is_empty() {
        rel_edits.append(links.root_element(), new_links)?;
        type_edits.append(types.root_element(), new_types)?;
    }
    out.set(&rel_path, rel_edits.apply(links.input_text())?)?;
    out.set(opc::TYPES, type_edits.apply(types.input_text())?)?;
    Ok(destinations)
}

#[cfg(test)]
mod tests;
