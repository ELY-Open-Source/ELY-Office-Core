//! External workbook indices are one-based positions, independent of OPC relationship IDs.
use std::collections::{BTreeMap, BTreeSet};

use eoc_model::{LinkedCells, Model};
use roxmltree::Node;

use super::{child, children};
use crate::external::{WorkbookSource, reset_workbook_cache, workbook_sources};
use crate::opc::{self, Opc, relationship};
use crate::xml::blocks::{Blocks, List};
use crate::xml::{self, Edits, escape, parse};
use crate::{Error, MAX_EXPANDED_BYTES, Parts, Result};

mod cells;

const TYPE: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml";

pub(super) fn read(book: &Opc<'_>, model: &mut Model) -> Result<()> {
    for (index, entry) in workbook_sources(book)?.into_iter().enumerate() {
        if let Some(entry) = entry {
            let slot = (index + 1).to_string();
            model.set_workbook_link(&slot, &entry.target)?;
            match cells::read(book.xml(&entry.part)?, book.class) {
                Ok(Some(cells)) => model.set_linked_cells(&slot, cells)?,
                Ok(None) => {}
                Err(error) if error.interrupted() => return Err(error),
                // Another form of the copy stays in the file and only misses in later copies.
                Err(error) => eprintln!("stage=linked_cells slot={slot} error={error:?}"),
            }
        }
    }
    Ok(())
}

fn require(value: bool) -> Result<()> {
    value.then_some(()).ok_or(Error::Unrepresentable)
}

pub(crate) fn check_target(target: &str) -> Result<()> {
    require(
        !target.is_empty()
            && !target.starts_with(['#', '?'])
            && !target.contains(['\\', '"', '<', '>'])
            && !target.chars().any(|c| c.is_control() || c.is_whitespace()),
    )?;
    opc::clean::check_external(target).map_err(|_| Error::Unrepresentable)?;
    let mut bytes = Vec::new();
    xml::decode_uri(target, &mut bytes).map_err(|_| Error::Unrepresentable)?;
    let decoded = str::from_utf8(&bytes).map_err(|_| Error::Unrepresentable)?;
    require(!decoded.chars().any(char::is_control) && !decoded.contains('\\'))?;
    let head = decoded.split(['/', '?', '#']).next().unwrap_or_default();
    if let Some((scheme, _)) = head.split_once(':') {
        require(matches!(
            scheme.to_ascii_lowercase().as_str(),
            "file" | "http" | "https"
        ))?;
        let (raw, rest) = target.split_once(':').ok_or(Error::Unrepresentable)?;
        require(raw.eq_ignore_ascii_case(scheme) && rest.starts_with('/') && rest.len() > 1)?;
        if !scheme.eq_ignore_ascii_case("file") {
            let host = rest
                .strip_prefix("//")
                .and_then(|s| s.split(['/', '?', '#']).next())
                .ok_or(Error::Unrepresentable)?;
            require(!host.is_empty() && !host.contains('@'))?;
        }
    }
    Ok(())
}

fn slot(name: &str) -> Result<usize> {
    let n = name.parse::<usize>().map_err(|_| Error::Unrepresentable)?;
    require(n != 0 && name == n.to_string())?;
    Ok(n)
}

fn mapping(model: &Model) -> Result<BTreeMap<usize, &str>> {
    model
        .workbook_links()
        .map(|(key, target)| Ok((slot(key)?, target)))
        .collect()
}

fn current(sources: &[Option<WorkbookSource>]) -> BTreeMap<usize, &str> {
    sources
        .iter()
        .enumerate()
        .filter_map(|(i, source)| {
            source
                .as_ref()
                .map(|source| (i + 1, source.target.as_str()))
        })
        .collect()
}

fn relation<'a, 'i>(root: Node<'a, 'i>, id: &str) -> Result<Node<'a, 'i>> {
    root.children()
        .find(|n| {
            n.has_tag_name((relationship::NS, "Relationship")) && n.attribute("Id") == Some(id)
        })
        .ok_or(Error::Unrepresentable)
}

fn exclusive(book: &Opc<'_>, source: &WorkbookSource) -> Result<()> {
    require(!source.alternate)?;
    let types = parse(book.xml(opc::TYPES)?)?;
    require(
        opc::declaration(types.root_element(), &source.part)?.attribute("ContentType")
            == Some(TYPE),
    )?;
    let mut count = 0;
    for (owner, rels) in &book.links {
        for link in rels.values().filter(|r| !r.external) {
            let target = link.target.split('#').next().unwrap_or_default();
            if relationship::resolve(owner, target)
                .is_ok_and(|path| path.eq_ignore_ascii_case(&source.part))
            {
                count += 1;
            }
        }
    }
    require(count == 1)?;
    for (part, id) in [
        (book.main, &source.reference_id),
        (source.part.as_str(), &source.path_id),
    ] {
        let doc = parse(book.xml(part)?)?;
        require(
            doc.descendants()
                .flat_map(|node| node.attributes())
                .filter(|a| a.namespace() == Some(book.class.rel()) && a.value() == id.as_str())
                .count()
                == 1,
        )?;
    }
    Ok(())
}

fn retarget(book: &Opc<'_>, source: &WorkbookSource, target: &str, out: &mut Parts) -> Result<()> {
    check_target(target)?;
    exclusive(book, source)?;
    let name = relationship::path(&source.part);
    let xml = out.text(&name)?;
    let doc = parse(xml)?;
    let rel = relation(doc.root_element(), &source.path_id)?;
    let old = rel.attribute_node("Target").ok_or(Error::Unrepresentable)?;
    require(old.value() == source.target)?;
    let mut edits = Edits::default();
    edits.replace(old.range_value(), escape(target)?);
    let value = edits.apply(xml)?;
    let old = out.text(&source.part)?;
    let new = reset_workbook_cache(old, book.class, &source.path_id)?;
    if old != new {
        out.set(&source.part, new)?;
    }
    out.set(&name, value)
}

fn references(value: &str, accept: impl Fn(usize) -> bool) -> Result<bool> {
    if !value.split('[').skip(1).any(|suffix| {
        suffix
            .split_once(']')
            .is_some_and(|(n, _)| n.parse::<usize>().is_ok_and(&accept))
    }) {
        return Ok(false);
    }
    let formula = eoc_table::formula::parse(value).map_err(|_| Error::Unrepresentable)?;
    Ok(formula
        .references()
        .iter()
        .filter_map(|r| r.workbook.as_deref())
        .any(|s| s.parse::<usize>().is_ok_and(&accept)))
}

fn invalidate(parts: &mut Parts, changed: &BTreeSet<usize>) -> Result<()> {
    if changed.is_empty() {
        return Ok(());
    }
    let (_, paths) = super::worksheets(&Opc::open(parts)?)?;
    for path in paths {
        let source = parts.text(&path)?;
        if !source.contains('[') && !source.contains("&#") {
            continue;
        }
        let body = Blocks::split(source, List::Rows)?;
        let frame = body.frame();
        let doc = body.parse(&frame)?;
        let mut edits = Edits::default();
        let mut modified = false;
        body.edit(
            doc.root_element(),
            &mut edits,
            |_| true,
            |block, edits| {
                let data = child(block.sheet, "sheetData")?.ok_or(Error::InvalidXml)?;
                for row in children(data, "row") {
                    for cell in children(row, "c") {
                        let Some(f) = child(cell, "f")? else { continue };
                        let formula = f
                            .descendants()
                            .filter(Node::is_text)
                            .filter_map(|n| n.text())
                            .collect::<String>();
                        if !references(&formula, |index| changed.contains(&index))? {
                            continue;
                        }
                        require(
                            super::cache::ordinary(cell)?
                                && row.parent() == Some(data)
                                && cell.parent() == Some(row),
                        )?;
                        if let Some(v) = child(cell, "v")? {
                            require(
                                v.parent() == Some(cell)
                                    && super::strings::plain_value(v)
                                    && v.range().start >= f.range().end,
                            )?;
                            edits.replace(v.range(), String::new());
                            modified = true;
                        }
                    }
                }
                Ok(block.first)
            },
        )?;
        if modified {
            parts.set(&path, edits.apply(source)?)?;
        }
    }
    Ok(())
}

fn unused(book: &Opc<'_>, parts: &Parts, first_removed: usize) -> Result<()> {
    let (_, worksheets) = super::worksheets(book)?;
    let sheets = worksheets.into_iter().collect::<BTreeSet<_>>();
    for path in parts
        .names()
        .filter(|&s| s.ends_with(".xml") || s == book.main || sheets.contains(s))
    {
        let source = parts.text(path)?;
        if !source.contains('[') && !source.contains("&#") {
            continue;
        }
        let body = Blocks::split(source, List::Rows)?;
        let frame = body.frame();
        let doc = body.parse(&frame)?;
        let check = |root: Node<'_, '_>| -> Result<()> {
            for n in root.descendants().filter(Node::is_element) {
                if matches!(
                    n.tag_name().name(),
                    "f" | "formula"
                        | "formula1"
                        | "formula2"
                        | "definedName"
                        | "calculatedColumnFormula"
                        | "totalsRowFormula"
                ) {
                    let value = n
                        .descendants()
                        .filter(Node::is_text)
                        .filter_map(|t| t.text())
                        .collect::<String>();
                    require(!references(&value, |n| n >= first_removed)?)?;
                }
                for a in n.attributes().filter(|a| {
                    matches!(a.name(), "refersTo" | "formula" | "location" | "sourceName")
                }) {
                    require(!references(a.value(), |n| n >= first_removed)?)?;
                }
            }
            Ok(())
        };
        check(doc.root_element())?;
        if body.is_split() {
            body.visit(path, doc.root_element(), |sheet, first, _| {
                check(sheet)?;
                Ok(first)
            })?;
        }
    }
    Ok(())
}

fn known(node: Node<'_, '_>, attrs: &[&str]) -> Result<()> {
    require(
        node.attributes()
            .all(|a| a.namespace().is_none() && attrs.contains(&a.name()))
            && node
                .children()
                .all(|n| n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())),
    )
}

fn removable(book: &Opc<'_>, source: &WorkbookSource) -> Result<()> {
    exclusive(book, source)?;
    let ns = book.class.sheet();
    let xml = reset_workbook_cache(book.xml(&source.part)?, book.class, &source.path_id)?;
    let doc = parse(&xml)?;
    let root = doc.root_element();
    require(root.attributes().len() == 0)?;
    for n in root.descendants().skip(1) {
        if n.is_text() && n.text().is_some_and(|s| s.trim().is_empty()) {
            continue;
        }
        require(n.is_element() && n.tag_name().namespace() == Some(ns))?;
        match n.tag_name().name() {
            "externalBook" => require(n.parent() == Some(root) && n.attributes().len() == 1)?,
            "sheetNames" => require(n.attributes().len() == 0)?,
            "sheetName" => known(n, &["val"])?,
            "definedNames" => require(n.attributes().len() == 0)?,
            "definedName" => known(n, &["name", "refersTo", "sheetId"])?,
            _ => return Err(Error::Unrepresentable),
        }
    }
    let rels = relationship::path(&source.part);
    let doc = parse(book.xml(&rels)?)?;
    let root = doc.root_element();
    let target = relation(root, &source.path_id)?;
    require(
        root.attributes().len() == 0
            && root.children().all(|n| {
                n == target || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
            }),
    )?;
    known(target, &["Id", "Type", "Target", "TargetMode"])
}

fn remove(
    book: &Opc<'_>,
    sources: &[Option<WorkbookSource>],
    keep: usize,
    out: &mut Parts,
) -> Result<()> {
    unused(book, out, keep + 1)?;
    let main = parse(book.xml(book.main)?)?;
    let list = child(main.root_element(), "externalReferences")?.ok_or(Error::Unrepresentable)?;
    require(list.parent() == Some(main.root_element()))?;
    let rels = relationship::path(book.main);
    let doc = parse(book.xml(&rels)?)?;
    let types = parse(book.xml(opc::TYPES)?)?;
    let mut declarations = Edits::default();
    let mut relationships = Edits::default();
    let mut references = Edits::default();
    let mut paths = Vec::new();
    for (node, source) in children(list, "externalReference").zip(sources).skip(keep) {
        let source = source.as_ref().ok_or(Error::Unrepresentable)?;
        removable(book, source)?;
        require(
            node.parent() == Some(list) && node.attributes().len() == 1 && !node.has_children(),
        )?;
        let entry = relation(doc.root_element(), &source.reference_id)?;
        known(entry, &["Id", "Target", "TargetMode", "Type"])?;
        relationships.replace(entry.range(), String::new());
        if keep > 0 {
            references.replace(node.range(), String::new());
        }
        for path in [source.part.clone(), relationship::path(&source.part)] {
            let declaration = opc::declaration(types.root_element(), &path)?;
            if path == source.part {
                require(declaration.attribute("ContentType") == Some(TYPE))?;
            }
            if declaration.has_tag_name((opc::NS, "Override")) {
                known(declaration, &["PartName", "ContentType"])?;
                declarations.replace(declaration.range(), String::new());
            }
            paths.push(path);
        }
    }
    if keep == 0 {
        require(
            list.attributes().len() == 0
                && list.children().all(|n| {
                    n.has_tag_name((book.class.sheet(), "externalReference"))
                        || n.is_text() && n.text().is_some_and(|s| s.trim().is_empty())
                }),
        )?;
        references.replace(list.range(), String::new());
    }
    for path in paths {
        out.remove(&path)?;
    }
    out.set(&rels, relationships.apply(doc.input_text())?)?;
    out.set(opc::TYPES, declarations.apply(types.input_text())?)?;
    out.set(book.main, references.apply(main.input_text())?)
}

fn append<'a>(
    book: &Opc<'_>,
    out: &mut Parts,
    targets: impl Iterator<Item = (&'a str, Option<&'a LinkedCells>)>,
) -> Result<()> {
    let ns = book.class.sheet();
    let rel = book.class.rel();
    let mut added = String::new();
    for (target, linked) in targets {
        check_target(target)?;
        let mut data = format!(
            r#"<externalLink xmlns="{ns}" xmlns:r="{rel}"><externalBook r:id="rId1"/></externalLink>"#
        );
        if let Some(linked) = linked {
            data = cells::write(&data, book.class, None, linked)?;
        }
        let id = opc::attach_part(
            book,
            out,
            book.main,
            "externalLink",
            "xml",
            TYPE,
            data.into_bytes(),
        )?;
        let part = Opc::open(out)?.related(book.main, &id, "externalLink")?;
        let path = relationship::path(&part);
        let relations = relationship::NS;
        out.add(&path,format!(r#"<Relationships xmlns="{relations}"><Relationship Id="rId1" Type="{rel}/externalLinkPath" Target="{}" TargetMode="External"/></Relationships>"#,escape(target)?))?;
        let item = format!(r#"<externalReference xmlns="{ns}" xmlns:r="{rel}" r:id="{id}"/>"#);
        if item.len() > MAX_EXPANDED_BYTES - added.len() {
            return Err(Error::Limit);
        }
        added.push_str(&item);
    }
    if added.is_empty() {
        return Ok(());
    }
    let text = out.text(book.main)?;
    let doc = parse(text)?;
    let root = doc.root_element();
    let mut edits = Edits::default();
    if let Some(list) = child(root, "externalReferences")? {
        require(list.parent() == Some(root))?;
        edits.append(list, added)?;
    } else {
        let anchor = child(root, "functionGroups")?
            .or(child(root, "sheets")?)
            .ok_or(Error::InvalidXml)?;
        require(anchor.parent() == Some(root))?;
        let end = anchor.range().end;
        edits.replace(
            end..end,
            format!(r#"<externalReferences xmlns="{ns}">{added}</externalReferences>"#),
        );
    }
    out.set(book.main, edits.apply(text)?)
}

pub(crate) fn write(
    original: &Opc<'_>,
    before: &Model,
    after: &Model,
    out: &mut Parts,
) -> Result<()> {
    let grown = |index: usize| {
        let slot = index.to_string();
        let (old, new) = (before.linked_cells(&slot), after.linked_cells(&slot)?);
        (old != Some(new)).then_some((old, new))
    };
    let mut slots = after
        .workbook_links()
        .filter_map(|(key, _)| key.parse().ok());
    if before.workbook_links().eq(after.workbook_links()) && !slots.any(|i| grown(i).is_some()) {
        return Ok(());
    }
    let base = out.clone();
    let book = Opc::open(&base)?;
    require(book.main == original.main && book.class == original.class)?;
    let sources = workbook_sources(&book)?;
    require(current(&sources) == mapping(before)?)?;
    let main = parse(book.xml(book.main)?)?;
    if let Some(list) = child(main.root_element(), "externalReferences")? {
        require(
            list.parent() == Some(main.root_element())
                && list
                    .children()
                    .filter(Node::is_element)
                    .all(|n| n.has_tag_name((book.class.sheet(), "externalReference"))),
        )?;
    }
    let expected = mapping(after)?;
    let mut keep = sources.len();
    while keep > 0 && sources[keep - 1].is_some() && !expected.contains_key(&keep) {
        keep -= 1;
    }
    let mut additional = Vec::new();
    for (&index, &target) in &expected {
        if index > sources.len() {
            require(keep == sources.len() && index == keep + additional.len() + 1)?;
            additional.push((target, after.linked_cells(&index.to_string())));
        } else {
            require(sources[index - 1].is_some())?;
        }
    }
    let mut staged = base.clone();
    let mut changed = BTreeSet::new();
    for (index, source) in sources.iter().take(keep).enumerate() {
        let Some(source) = source else { continue };
        let target = expected.get(&(index + 1)).ok_or(Error::Unrepresentable)?;
        if *target != source.target {
            retarget(&book, source, target, &mut staged)?;
            changed.insert(index + 1);
        }
        if let Some((old, new)) = grown(index + 1) {
            let old = old.filter(|_| *target == source.target);
            let text = cells::write(staged.text(&source.part)?, book.class, old, new)?;
            staged.set(&source.part, text)?;
        }
    }
    if keep != sources.len() {
        remove(&book, &sources, keep, &mut staged)?;
    }
    changed.extend(sources.len() + 1..sources.len() + 1 + additional.len());
    invalidate(&mut staged, &changed)?;
    if !additional.is_empty() {
        append(&book, &mut staged, additional.into_iter())?;
    }
    staged.check_size()?;
    let verified = workbook_sources(&Opc::open(&staged)?)?;
    require(current(&verified) == expected)?;
    *out = staged;
    Ok(())
}

#[cfg(test)]
mod tests;
