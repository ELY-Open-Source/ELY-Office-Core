use std::collections::{BTreeMap, BTreeSet};

use eoc_model::Model;
use roxmltree::Node;

use super::{WORKSHEET, child, children, number, order, root, strings, update};
use crate::opc::{self, Opc, relationship};
use crate::xml::{Edits, escape, parse};
use crate::{Error, Parts, Result};

pub(super) fn structure_locked(main: Node<'_, '_>) -> Result<bool> {
    let Some(node) = child(main, "workbookProtection")? else {
        return Ok(false);
    };
    Ok(super::constraints::flag(node, "lockStructure")?.unwrap_or(false))
}

fn check_sheet(book: &Opc<'_>, path: &str, parts: &Parts, fixed: bool) -> Result<bool> {
    let rels = relationship::path(path);
    if parts.contains(&rels) {
        let links = parse(parts.text(&rels)?)?;
        if !fixed
            || links
                .root_element()
                .children()
                .filter(Node::is_element)
                .any(|link| {
                    !link.has_tag_name((relationship::NS, "Relationship"))
                        || link
                            .attribute("Type")
                            .and_then(|s| s.strip_prefix(book.class.rel()))
                            != Some("/image")
                })
        {
            return Err(Error::Unrepresentable);
        }
    }
    let doc = parse(book.xml(path)?)?;
    let sheet = root(&doc, book.class.sheet(), "worksheet")?;
    let mut shared = false;
    for n in sheet.descendants().filter(Node::is_element) {
        if fixed
            && n.has_tag_name((book.class.sheet(), "picture"))
            && !n.has_children()
            && n.attributes().len() == 1
            && n.has_attribute((book.class.rel(), "id"))
        {
            continue;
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
                    | "v"
                    | "is"
                    | "t"
                    | "pageMargins"
                    | "printOptions"
            )
            || n.attributes().any(|a| {
                !matches!(
                    a.namespace(),
                    None | Some("http://www.w3.org/XML/1998/namespace")
                ) || matches!(a.name(), "id" | "codeName" | "cm" | "vm")
            })
        {
            return Err(Error::Unrepresentable);
        }
        shared |= n.has_tag_name("c") && n.attribute("t") == Some("s");
    }
    Ok(shared)
}

pub(super) fn clear_selection(source: String, ns: &str) -> Result<String> {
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

fn views(main: Node<'_, '_>, before: &Model, after: &Model, edits: &mut Edits) -> Result<()> {
    let positions: BTreeMap<_, _> = after
        .order()
        .iter()
        .enumerate()
        .map(|(i, &id)| (id, i))
        .collect();
    for node in main.children().filter(Node::is_element) {
        if node.tag_name().namespace() != main.tag_name().namespace() {
            return Err(Error::Unrepresentable);
        }
        match node.tag_name().name() {
            "fileVersion" | "workbookPr" | "sheets" | "calcPr" => {}
            "definedNames" | "workbookProtection" if !node.children().any(|n| n.is_element()) => {}
            "bookViews" => {
                for view in node.children().filter(Node::is_element) {
                    if !view.has_tag_name("workbookView")
                        || view.tag_name().namespace() != main.tag_name().namespace()
                    {
                        return Err(Error::Unrepresentable);
                    }
                    for key in ["activeTab", "firstSheet"] {
                        let attr = view.attribute_node(key);
                        let old =
                            attr.map(|a| number(a.value())).transpose()?.unwrap_or(0) as usize;
                        let id = before.order().get(old).ok_or(Error::InvalidPackage)?;
                        let Some(&target) = positions.get(id) else {
                            if attr.is_some() {
                                return Err(Error::Unrepresentable);
                            }
                            continue;
                        };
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
    Ok(())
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
    let sources = order::sources(before, after)?;
    let mut edits = Edits::default();
    views(main, before, after, &mut edits)?;
    let list = child(main, "sheets")?.ok_or(Error::InvalidXml)?;
    let sheets: Vec<_> = children(list, "sheet").collect();
    if list.parent() != Some(main)
        || list.children().filter(Node::is_element).count() != sheets.len()
    {
        return Err(Error::Unrepresentable);
    }
    let existing: BTreeSet<_> = after.order().iter().copied().collect();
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
        let kind = link
            .attribute("Type")
            .and_then(|s| s.strip_prefix(book.class.rel()))
            .ok_or(Error::Unrepresentable)?;
        if !matches!(kind, "/worksheet" | "/styles" | "/sharedStrings" | "/theme") {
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
        let visible = match sheet.attribute("state") {
            None | Some("visible") => true,
            Some("hidden" | "veryHidden") => false,
            _ => return Err(Error::InvalidXml),
        };
        if sheet.parent() != Some(list)
            || (!visible && !unchanged.contains(&index))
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
        if name.encode_utf16().count() > 31 || number > 65_534 || !names.insert(name.to_uppercase())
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
        let has_strings = check_sheet(book, path, &input, unchanged.contains(&index))?;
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
    let replacements = sources.into_iter().zip(after.order()).map(|(index, &id)| {
        let sheet = sheets[index];
        let path = &paths[index];
        if before.order()[index] == id {
            destinations.push((index, path.clone()));
            return Ok(main.document().input_text()[sheet.range()].to_owned());
        }
        *counts_changed |= shared[index];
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
        let original = sheet.attribute_node("name").ok_or(Error::InvalidXml)?;
        let name = order::copy_name(&strings::decode(original.value())?, &mut names, 31)?;
        let mut copy = Edits::default();
        copy.replace(original.range_value(), strings::encode(&name)?);
        copy.replace(
            sheet
                .attribute_node("sheetId")
                .ok_or(Error::InvalidXml)?
                .range_value(),
            number.to_string(),
        );
        copy.replace(
            sheet
                .attribute_node((book.class.rel(), "id"))
                .ok_or(Error::InvalidXml)?
                .range_value(),
            link,
        );
        copy.apply_node(sheet)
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
