use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{CellKind, Model, SheetVisibility, Table, valid_sheet_name};
use roxmltree::Node;

use super::{WORKSHEET, child, children, number, order, root, strings, update};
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

fn check_sheet(
    book: &Opc<'_>,
    path: &str,
    parts: &Parts,
    fixed: bool,
    keep_printer: bool,
    before: &Model,
    id: eoc_model::ObjectId,
) -> Result<bool> {
    let body = Blocks::split(book.xml(path)?, List::Rows)?;
    let frame = body.frame();
    let doc = body.parse(&frame)?;
    let sheet = root(&doc, book.class.sheet(), "worksheet")?;
    let page = child(sheet, "pageSetup")?;
    let printer = page.and_then(|node| node.attribute((book.class.rel(), "id")));
    let rels = relationship::path(path);
    let notes = super::notes::allowed(book, path, sheet, before, id)?;
    if parts.contains(&rels) {
        let links = parse(parts.text(&rels)?)?;
        if (!fixed && printer.is_none() && notes.is_empty())
            || links
                .root_element()
                .children()
                .filter(Node::is_element)
                .any(|link| {
                    let kind = link
                        .attribute("Type")
                        .and_then(|s| s.strip_prefix(book.class.rel()));
                    !link.has_tag_name((relationship::NS, "Relationship"))
                        || !link.attribute("Id").is_some_and(|id| notes.contains(id))
                            && match kind {
                                Some("/image") => !fixed,
                                Some("/printerSettings") => {
                                    !keep_printer
                                        || printer.is_none()
                                        || link.attribute("Id") != printer
                                }
                                _ => true,
                            }
                })
        {
            return Err(Error::Unrepresentable);
        }
    }
    let mut sections = super::annotations::sections(before, id, sheet)?;
    if let Some(node) = child(sheet, "autoFilter")? {
        let current = eoc_table::workbook::table(before, id)?
            .filters()
            .iter()
            .find(|f| f.table_id.is_none())
            .ok_or(Error::Unrepresentable)?;
        let raw = node.attribute("ref").ok_or(Error::Unrepresentable)?;
        let (rows, columns) = super::area(&raw.replace('$', ""))?;
        if node.parent() != Some(sheet)
            || node.attributes().len() != 1
            || node
                .children()
                .filter(Node::is_element)
                .any(|n| !n.has_tag_name((book.class.sheet(), "filterColumn")))
            || current.rows != rows
            || current.columns != columns
            || current
                .criteria
                .iter()
                .any(|c| matches!(c.condition, eoc_model::FilterCondition::Preserved))
        {
            return Err(Error::Unrepresentable);
        }
        sections.push(node.range());
        sections.sort_unstable_by_key(|span| span.start);
    }
    let mut pending = sections.iter().peekable();
    let mut shared = false;
    for n in sheet.descendants().filter(Node::is_element) {
        let at = n.range().start;
        while pending.peek().is_some_and(|s| s.end <= at) {
            pending.next();
        }
        if pending.peek().is_some_and(|s| s.contains(&at)) {
            continue;
        }
        if n.parent() == Some(sheet)
            && n.has_tag_name((book.class.sheet(), "extLst"))
            && pending.peek().is_some_and(|s| n.range().contains(&s.start))
        {
            continue;
        }
        if fixed
            && n.has_tag_name((book.class.sheet(), "picture"))
            && !n.has_children()
            && n.attributes().len() == 1
            && n.has_attribute((book.class.rel(), "id"))
        {
            continue;
        }
        if fixed && n.has_tag_name((book.class.sheet(), "sheetProtection")) && !n.has_children() {
            continue;
        }
        if n.parent() == Some(sheet)
            && n.has_tag_name((book.class.sheet(), "legacyDrawing"))
            && !n.has_children()
            && n.attributes().len() == 1
            && n.attribute((book.class.rel(), "id"))
                .is_some_and(|id| notes.contains(id))
        {
            continue;
        }
        if n.has_tag_name((book.class.sheet(), "f")) && !portable(n) {
            return Err(Error::Unrepresentable);
        }
        let brk = n.has_tag_name((book.class.sheet(), "brk"));
        if brk
            && n.parent_element().is_none_or(|p| {
                p.parent() != Some(sheet)
                    || !matches!(p.tag_name().name(), "rowBreaks" | "colBreaks")
            })
        {
            return Err(Error::Unrepresentable);
        }
        if matches!(n.tag_name().name(), "pageSetup" | "rowBreaks" | "colBreaks")
            && n.parent() != Some(sheet)
        {
            return Err(Error::Unrepresentable);
        }
        if n.tag_name().namespace() != Some(book.class.sheet())
            || !matches!(
                n.tag_name().name(),
                "worksheet"
                    | "sheetPr"
                    | "outlinePr"
                    | "pageSetUpPr"
                    | "tabColor"
                    | "dimension"
                    | "sheetViews"
                    | "sheetView"
                    | "pane"
                    | "selection"
                    | "sheetFormatPr"
                    | "cols"
                    | "col"
                    | "sheetData"
                    | "row"
                    | "c"
                    | "f"
                    | "v"
                    | "mergeCells"
                    | "mergeCell"
                    | "is"
                    | "t"
                    | "pageMargins"
                    | "pageSetup"
                    | "rowBreaks"
                    | "colBreaks"
                    | "brk"
                    | "printOptions"
            )
            || n.attributes().any(|a| {
                if keep_printer
                    && Some(n) == page
                    && a.name() == "id"
                    && a.namespace() == Some(book.class.rel())
                {
                    return false;
                }
                !matches!(
                    a.namespace(),
                    None | Some("http://www.w3.org/XML/1998/namespace")
                ) || matches!(a.name(), "codeName" | "vm")
                    || a.name() == "cm" && !n.has_tag_name("c")
                    || a.name() == "id" && (!brk || a.namespace().is_some())
            })
        {
            return Err(Error::Unrepresentable);
        }
        shared |= n.has_tag_name("c") && n.attribute("t") == Some("s");
    }
    if body.is_split() {
        body.visit(path, sheet, |sheet, first, _| {
            let data = child(sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
            for n in data.descendants().filter(Node::is_element) {
                check_row_markup(book, n)?;
                shared |= n.has_tag_name("c") && n.attribute("t") == Some("s");
            }
            Ok(first)
        })?;
    }
    Ok(shared)
}

/// A formula that says all about itself: a plain one, or an array with its own range. The metadata that marks a dynamic
/// array belongs to the workbook, so it stays true on every worksheet.
fn portable(formula: Node<'_, '_>) -> bool {
    let array = formula.attribute("t") == Some("array");
    formula
        .attribute("t")
        .is_none_or(|kind| matches!(kind, "normal" | "array"))
        && formula.attributes().all(|a| {
            crate::xml::is_space(&a)
                || matches!(a.name(), "t" | "ca" | "bx")
                || array && matches!(a.name(), "ref" | "aca")
        })
        && formula.text().is_some_and(|text| !text.is_empty())
        && formula.children().all(|n| n.is_text())
}

fn check_row_markup(book: &Opc<'_>, n: Node<'_, '_>) -> Result<()> {
    let formula = n.has_tag_name((book.class.sheet(), "f")) && !portable(n);
    let known = n.tag_name().namespace() == Some(book.class.sheet())
        && matches!(
            n.tag_name().name(),
            "sheetData" | "row" | "c" | "f" | "v" | "is" | "t"
        );
    let foreign = n.attributes().any(|a| {
        !matches!(
            a.namespace(),
            None | Some("http://www.w3.org/XML/1998/namespace")
        ) || matches!(a.name(), "codeName" | "vm" | "id")
            || a.name() == "cm" && !n.has_tag_name("c")
    });
    if formula || !known || foreign {
        return Err(Error::Unrepresentable);
    }
    Ok(())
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
    if !tabs
        .iter()
        .any(|tab| tab.visibility == SheetVisibility::Visible)
        || tabs.iter().any(|tab| !valid_sheet_name(&tab.name))
    {
        return Err(Error::Unrepresentable);
    }
    Ok(tabs)
}

pub(crate) fn sequence(before: &Model, after: &Model, limit: usize) -> Result<Vec<Tab>> {
    let mut original = BTreeMap::new();
    let mut reserved = BTreeSet::new();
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

fn views(main: Node<'_, '_>, before: &Model, after: &Model, edits: &mut Edits) -> Result<()> {
    let positions: BTreeMap<_, _> = after
        .order()
        .iter()
        .enumerate()
        .filter(|&(_, &id)| {
            after
                .sheet(id)
                .is_some_and(|tab| tab.visibility == SheetVisibility::Visible)
        })
        .map(|(i, &id)| (id, i))
        .collect();
    let first = positions
        .values()
        .copied()
        .min()
        .ok_or(Error::Unrepresentable)?;
    let ns = main.tag_name().namespace().ok_or(Error::InvalidXml)?;
    let views = child(main, "bookViews")?;
    for node in main.children().filter(Node::is_element) {
        if node.tag_name().namespace() != Some(ns) {
            return Err(Error::Unrepresentable);
        }
        match node.tag_name().name() {
            "sheets" => {}
            "fileVersion" | "workbookPr" | "calcPr" | "workbookProtection"
                if !node.children().any(|n| n.is_element()) => {}
            "definedNames" => {
                for item in node.children().filter(Node::is_element) {
                    if !item.has_tag_name((ns, "definedName"))
                        || item.children().any(|n| !n.is_text())
                    {
                        return Err(Error::Unrepresentable);
                    }
                }
            }
            "bookViews" => {
                for view in node.children().filter(Node::is_element) {
                    if !view.has_tag_name((ns, "workbookView"))
                        || view.children().any(|n| n.is_element())
                    {
                        return Err(Error::Unrepresentable);
                    }
                    for key in ["activeTab", "firstSheet"] {
                        let attr = view.attribute_node(key);
                        let old =
                            attr.map(|a| number(a.value())).transpose()?.unwrap_or(0) as usize;
                        let id = before.order().get(old).ok_or(Error::InvalidPackage)?;
                        let target = positions.get(id).copied().unwrap_or(first);
                        if target != old {
                            if let Some(attr) = attr {
                                edits.replace(attr.range_value(), target.to_string());
                            } else {
                                update::insert_attr(edits, view, format!(r#" {key}="{target}""#))?;
                            }
                        }
                    }
                }
            }
            _ => return Err(Error::Unrepresentable),
        }
    }
    if first != 0 && views.is_none_or(|list| !list.children().any(|n| n.is_element())) {
        let view =
            format!(r#"<workbookView xmlns="{ns}" activeTab="{first}" firstSheet="{first}"/>"#);
        if let Some(list) = views {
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
    let sheets: Vec<_> = children(list, "sheet").collect();
    if sheets.len() != before.order().len()
        || sheets.len() != paths.len()
        || list.parent() != Some(main)
        || list.children().filter(Node::is_element).count() != sheets.len()
    {
        return Err(Error::Unrepresentable);
    }
    let existing: BTreeSet<_> = after.order().iter().copied().collect();
    let copied: BTreeSet<_> = after
        .order()
        .iter()
        .filter_map(|&id| after.copy_source(id))
        .collect();
    let unchanged = order::unchanged_positions(before, after)?;
    let input = out.clone();
    let rel_path = relationship::path(book.main);
    let links = parse(input.text(&rel_path)?)?;
    let types = parse(input.text(opc::TYPES)?)?;
    let mut rel_edits = Edits::default();
    let mut type_edits = Edits::default();
    let mut relations = BTreeMap::new();
    let mut used_links = BTreeSet::new();
    for link in links
        .root_element()
        .children()
        .filter(|n| n.has_tag_name((relationship::NS, "Relationship")))
    {
        let id = link.attribute("Id").ok_or(Error::InvalidPackage)?;
        if link.attribute("Type") == Some(super::notes::PERSON_REL)
            && before
                .comments()
                .any(|(id, _)| matches!(before.cell_note_visible(id), Ok(None)))
        {
            used_links.insert(id.to_owned());
            continue;
        }
        let kind = link
            .attribute("Type")
            .and_then(|s| s.strip_prefix(book.class.rel()))
            .ok_or(Error::Unrepresentable)?;
        if !matches!(
            kind,
            "/worksheet"
                | "/styles"
                | "/sharedStrings"
                | "/theme"
                | "/calcChain"
                | "/sheetMetadata"
        ) {
            return Err(Error::Unrepresentable);
        }
        if kind == "/worksheet" {
            relations.insert(id, link);
        }
        used_links.insert(id.to_owned());
    }
    let mut names = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut shared = Vec::new();
    for (index, &sheet) in sheets.iter().enumerate() {
        let original = before
            .sheet(before.order()[index])
            .ok_or(Error::Unrepresentable)?;
        if sheet.parent() != Some(list)
            || sheet.attribute("state").unwrap_or("visible") != state(original.visibility)
            || sheet.attributes().any(|attr| match attr.namespace() {
                Some(ns) => ns != book.class.rel() || attr.name() != "id",
                None => !matches!(attr.name(), "name" | "sheetId" | "state"),
            })
            || sheet
                .children()
                .any(|child| !child.is_text() || child.text().is_some_and(|s| !s.trim().is_empty()))
        {
            return Err(Error::Unrepresentable);
        }
        let name = strings::decode(sheet.attribute("name").ok_or(Error::InvalidXml)?)?;
        let number = number(sheet.attribute("sheetId").ok_or(Error::InvalidXml)?)?;
        if name != original.name
            || !valid_sheet_name(&name)
            || number > 65_534
            || !names.insert(name.to_uppercase())
        {
            return Err(Error::InvalidPackage);
        }
        ids.insert(number);
        let path = &paths[index];
        let declaration = opc::declaration(types.root_element(), path)?;
        if declaration.attribute("ContentType") != Some(WORKSHEET) {
            return Err(Error::InvalidPackage);
        }
        let rel = relations
            .remove(rel_id(sheet, book)?)
            .ok_or(Error::InvalidPackage)?;
        let has_strings = check_sheet(
            book,
            path,
            &input,
            unchanged.contains(&index),
            existing.contains(&before.order()[index]) && !copied.contains(&before.order()[index]),
            before,
            before.order()[index],
        )?;
        shared.push(has_strings);
        if !existing.contains(&before.order()[index]) {
            rel_edits.replace(rel.range(), String::new());
            if declaration.has_tag_name((opc::NS, "Override")) {
                type_edits.replace(declaration.range(), String::new());
            }
            out.remove(path)?;
            *counts_changed |= has_strings;
        }
    }
    if !relations.is_empty() {
        return Err(Error::Unrepresentable);
    }
    let mut files: BTreeSet<_> = input.names().map(str::to_ascii_lowercase).collect();
    let mut new_links = String::new();
    let mut new_types = String::new();
    let mut destinations = Vec::new();
    let mut numbers = (1..=65_534u32).filter(|n| !ids.contains(n));
    let mut link_number = 0u32;
    let mut file_number = 0u32;
    let replacements = tabs.into_iter().zip(after.order()).map(|(tab, &id)| {
        let index = tab.source.unwrap_or(usize::MAX);
        let sheet = tab.source.map(|i| sheets[i]);
        let path = tab.source.map_or(&paths[0], |i| &paths[i]);
        if before.order().get(index) == Some(&id) {
            destinations.push((index, path.clone()));
            return tab_xml(book, sheet, &tab, None);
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
        destinations.push((index, file));
        tab_xml(book, sheet, &tab, Some((number, link)))
    });
    order::rewrite(&sheets, replacements, &mut edits)?;
    out.set(book.main, edits.apply(main.document().input_text())?)?;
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
